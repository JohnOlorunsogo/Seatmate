//! Everything that has to be in place before the first meeting: the speech model, permissions,
//! and proof that both sides can be heard.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use seatmate_models::Source;
use seatmate_proto::{TrackState, TrackStatus};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{App, Reply, explain};

/// How long to listen once both sources are open.
const LISTEN_FOR: Duration = Duration::from_secs(8);
const PLAY_EVERY: Duration = Duration::from_millis(2500);

/// This file exists once both sides have been heard.
const SOUND_CHECKED: &str = "sound-checked";

#[derive(Default)]
pub struct Download {
    running: AtomicBool,
    done_bytes: AtomicU64,
    error: Mutex<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SetupView {
    /// Both sides have been heard at least once.
    sound_checked: bool,
    model_name: &'static str,
    model_licence: &'static str,
    model_bytes: u64,
    model_installed: bool,
    downloading: bool,
    downloaded_bytes: u64,
    download_error: Option<String>,
    /// Why finished meetings are not being transcribed.
    engine_problem: Option<String>,
}

pub fn view(app: &App) -> SetupView {
    let error = app.download.error.lock().unwrap_or_else(PoisonError::into_inner);
    SetupView {
        sound_checked: app.data_dir.join(SOUND_CHECKED).exists(),
        model_name: app.model.name,
        model_licence: app.model.licence,
        model_bytes: app.model.bytes(),
        model_installed: app.model_installed(),
        downloading: app.download.running.load(Ordering::SeqCst),
        downloaded_bytes: app.download.done_bytes.load(Ordering::SeqCst),
        download_error: error.clone(),
        engine_problem: app.engine.problem(),
    }
}

#[tauri::command(async)]
pub fn setup(app: State<'_, App>) -> SetupView {
    view(&app)
}

/// Returns at once. Progress arrives with the `setup` event, and an interrupted download
/// continues where it stopped.
#[tauri::command]
pub fn install_model(handle: AppHandle) {
    let download = &handle.state::<App>().download;
    if download.running.swap(true, Ordering::SeqCst) {
        return;
    }
    *download.error.lock().unwrap_or_else(PoisonError::into_inner) = None;
    let handle = handle.clone();
    std::thread::spawn(move || {
        let app = handle.state::<App>();
        let progress = |done| app.download.done_bytes.store(done, Ordering::SeqCst);
        let result = app.model.install(&app.data_dir.join("models"), &Source::Internet, progress);
        if let Err(error) = result {
            let mut shown = app.download.error.lock().unwrap_or_else(PoisonError::into_inner);
            *shown = Some(error.to_string());
        }
        app.download.running.store(false, Ordering::SeqCst);
    });
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Heard {
    mic: bool,
    system: bool,
    /// What went wrong, by source.
    problems: Vec<String>,
}

/// Listens to both sources, and plays a short sound to have something to hear. A refused
/// permission looks just like silence, so only real sound counts.
#[tauri::command(async)]
pub fn check_sound(handle: AppHandle) -> Reply<Heard> {
    let mut heard = Heard::default();
    let (mut opened, mut played) = (None::<Instant>, None::<Instant>);
    for update in seatmate_proto::check().map_err(explain)? {
        let tracks = update.map_err(explain)?;
        let _ = handle.emit("check", &tracks);
        let find = |name| tracks.iter().find(|track: &&TrackStatus| track.name == name);
        let (Some(mic), Some(system)) = (find("mic"), find("system")) else { continue };
        heard.mic |= mic.level > 0.0;
        heard.system |= system.level > 0.0;
        heard.problems = tracks.iter().filter_map(|track| track.warning.clone()).collect();
        if heard.mic && heard.system {
            break;
        }
        // macOS may still be asking for permission.
        if tracks.iter().any(|track| track.state == TrackState::Opening) {
            continue;
        }
        let since = *opened.get_or_insert_with(Instant::now);
        if since.elapsed() >= LISTEN_FOR {
            break;
        }
        if !heard.system && played.is_none_or(|at| at.elapsed() >= PLAY_EVERY) {
            played = Some(Instant::now());
            play_sound();
        }
    }
    if heard.mic && heard.system {
        let checked = handle.state::<App>().data_dir.join(SOUND_CHECKED);
        std::fs::write(checked, "").map_err(explain)?;
    }
    Ok(heard)
}

fn play_sound() {
    std::thread::spawn(|| {
        Command::new("/usr/bin/afplay").arg("/System/Library/Sounds/Glass.aiff").status()
    });
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pane {
    Microphone,
    SystemAudio,
    LoginItems,
}

#[tauri::command(async)]
pub fn open_settings(pane: Pane) -> Reply<()> {
    let address = match pane {
        Pane::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        Pane::SystemAudio => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
        }
        Pane::LoginItems => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
    };
    Command::new("/usr/bin/open").arg(address).status().map(drop).map_err(explain)
}
