//! The window and the menu bar item. The recorder and the transcription engine are separate
//! programs, so closing or crashing this one never costs any audio.

mod engine;
mod keys;
mod library;
mod playback;
mod recorder;
mod service;
mod settings;
mod setup;
mod trash;
mod tray;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context;
use seatmate_models::Model;
use seatmate_store::Store;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};

use engine::Engine;
pub use keys::Keys;
use playback::Player;
use recorder::RecorderView;
use setup::Download;
pub use tray::on_menu;

const WATCH_EVERY: Duration = Duration::from_millis(500);

/// Puts a folder away where the user can still find it.
pub type Trash = fn(&Path) -> anyhow::Result<()>;

/// What the whole app shares.
struct App {
    data_dir: PathBuf,
    store: Mutex<Store>,
    model: &'static Model,
    engine: Engine,
    download: Download,
    recorder: Mutex<RecorderView>,
    player: Player,
    trash: Trash,
    keys: Box<dyn Keys>,
    /// macOS runs the recorder. During development and tests somebody else does.
    managed_recorder: bool,
}

impl App {
    fn open(
        data_dir: PathBuf,
        engine: PathBuf,
        trash: Trash,
        keys: Box<dyn Keys>,
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&data_dir)?;
        let store = Store::open(&data_dir.join("seatmate.db"))?;
        Ok(Self {
            engine: Engine::new(engine, data_dir.clone()),
            data_dir,
            store: Mutex::new(store),
            model: seatmate_models::find(seatmate_models::DEFAULT).context("no default model")?,
            download: Download::default(),
            recorder: Mutex::default(),
            player: Player::default(),
            trash,
            keys,
            managed_recorder: std::env::var_os("SEATMATE_DATA_DIR").is_none(),
        })
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn recordings(&self) -> PathBuf {
        self.data_dir.join("recordings")
    }

    fn model_installed(&self) -> bool {
        self.model.installed(&self.data_dir.join("models")).is_some()
    }

    fn is_recording(&self) -> bool {
        self.recorder.lock().unwrap_or_else(PoisonError::into_inner).recording.is_some()
    }
}

pub fn unregister_recorder() -> anyhow::Result<()> {
    service::unregister()
}

/// Runs until the user quits.
pub fn run() -> anyhow::Result<()> {
    let engine = std::env::current_exe()?.with_file_name("seatmate-engine");
    build(engine, trash::move_to_trash, Box::new(keys::Keychain), |_| {})?.run(handle_event);
    Ok(())
}

/// Builds the app. `started` is called once the window exists. Tests use this to replace the
/// engine, the Trash and the Keychain, and to control the window.
pub fn build(
    engine: PathBuf,
    trash: Trash,
    keys: Box<dyn Keys>,
    started: impl FnOnce(&AppHandle) + Send + 'static,
) -> anyhow::Result<tauri::App> {
    let app = App::open(seatmate_proto::data_dir()?, engine, trash, keys)?;
    let built = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app)
        .menu(tray::app_menu)
        .on_menu_event(|handle, event| tray::on_menu(handle, event.id().as_ref()))
        .register_asynchronous_uri_scheme_protocol(playback::SCHEME, |context, request, reply| {
            let handle = context.app_handle().clone();
            // Decoding takes a few milliseconds, which is too long for the window's own thread.
            std::thread::spawn(move || {
                reply.respond(playback::respond(&handle.state::<App>(), &request));
            });
        })
        .invoke_handler(tauri::generate_handler![
            library::meetings,
            library::transcript,
            library::rename,
            library::correct,
            library::search,
            library::retry,
            library::export,
            library::delete,
            library::notes,
            library::write_notes,
            library::set_attendees,
            library::minutes_text,
            settings::settings,
            settings::usual_settings,
            settings::save_settings,
            settings::describe,
            settings::models,
            settings::try_writer,
            recorder::recorder,
            recorder::start,
            recorder::stop,
            setup::setup,
            setup::install_model,
            setup::check_sound,
            setup::open_settings,
            quit,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            tray::create(&handle)?;
            if handle.state::<App>().managed_recorder
                && let Err(error) = service::register()
            {
                // The window explains what to do if the recorder cannot be reached.
                eprintln!("cannot register the recorder: {error:#}");
            }
            for work in [recorder::follow, watch, supervise_engine] {
                let handle = handle.clone();
                std::thread::spawn(move || work(&handle));
            }
            started(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Seatmate stays in the menu bar.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())?;
    Ok(built)
}

pub fn handle_event(handle: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::Reopen { .. } => tray::show_window(handle),
        RunEvent::Exit => {
            let app = handle.state::<App>();
            app.engine.stop();
            // Also reached when macOS shuts down or the user quits from the Dock. Nobody should
            // be recorded by an app that looks closed. Only a crash leaves the recorder running.
            if app.is_recording()
                && let Err(error) = seatmate_proto::send(seatmate_proto::Command::Stop)
            {
                eprintln!("cannot stop the recording: {error}");
            }
        }
        _ => {}
    }
}

/// Quits at once. The window asks first if a recording is running.
#[tauri::command]
fn quit(handle: AppHandle) {
    handle.exit(0);
}

fn supervise_engine(handle: &AppHandle) {
    let app = handle.state::<App>();
    // May wait for the user to unlock the Keychain.
    settings::hand_over_key(&app);
    app.engine.supervise(|| app.model_installed());
}

/// Picks up finished recordings, and tells the window about changes made by the engine.
fn watch(handle: &AppHandle) {
    let app = handle.state::<App>();
    // A connection only notices changes made by others, so this one is separate.
    let store = match Store::open(&app.data_dir.join("seatmate.db")) {
        Ok(store) => store,
        Err(error) => return eprintln!("cannot watch the database: {error}"),
    };
    let (mut version, mut setup) = (None, None);
    loop {
        let imported = store.import(&app.recordings(), app.model.id);
        let added = imported.is_ok_and(|imported| imported.added > 0);
        let now = store.version().ok();
        if added || now != version {
            version = now;
            let _ = handle.emit("library", ());
        }
        let now = Some(setup::view(&app));
        if now != setup {
            setup = now;
            let _ = handle.emit("setup", &setup);
        }
        std::thread::sleep(WATCH_EVERY);
    }
}

type Reply<T> = Result<T, String>;

fn explain(error: impl Into<anyhow::Error>) -> String {
    format!("{:#}", error.into())
}
