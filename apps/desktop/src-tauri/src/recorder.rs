//! Follows the recorder, which is a separate program and keeps recording without the app.

use std::sync::PoisonError;
use std::time::{Duration, Instant};

use seatmate_proto::{Command, Recording, Status, send};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{App, Reply, explain, service, tray};

const RETRY_EVERY: Duration = Duration::from_millis(500);
/// Shorter interruptions are normal, for example while macOS restarts the recorder.
const REPORT_AFTER: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecorderView {
    pub connected: bool,
    /// The recorder is off in System Settings.
    pub needs_approval: bool,
    /// Why there is no connection.
    pub problem: Option<String>,
    pub recording: Option<Recording>,
    /// Why the last recording ended, if the user did not end it.
    pub notice: Option<String>,
}

pub fn follow(handle: &AppHandle) {
    let mut last_seen = Instant::now();
    loop {
        let problem = match seatmate_proto::subscribe() {
            Ok(updates) => {
                let mut problem = "the recorder stopped".to_owned();
                for update in updates {
                    match update {
                        Ok(Status { recording, notice, .. }) => {
                            last_seen = Instant::now();
                            let view = RecorderView { recording, notice, ..Default::default() };
                            publish(handle, RecorderView { connected: true, ..view });
                        }
                        Err(error) => {
                            problem = error.to_string();
                            break;
                        }
                    }
                }
                problem
            }
            Err(error) => error.to_string(),
        };
        if last_seen.elapsed() >= REPORT_AFTER {
            let needs_approval =
                handle.state::<App>().managed_recorder && service::needs_approval();
            let problem = Some(problem);
            publish(handle, RecorderView { needs_approval, problem, ..Default::default() });
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

fn publish(handle: &AppHandle, view: RecorderView) {
    let app = handle.state::<App>();
    let mut current = app.recorder.lock().unwrap_or_else(PoisonError::into_inner);
    if *current == view {
        return;
    }
    *current = view.clone();
    drop(current);
    tray::show(handle, &view);
    // The window may be closing. There is nobody to tell then.
    let _ = handle.emit("recorder", view);
}

#[tauri::command(async)]
pub fn recorder(app: State<'_, App>) -> RecorderView {
    app.recorder.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// `consent` is the user's answer to the consent prompt. There is no recording without one.
#[tauri::command(async)]
pub fn start(consent: String) -> Reply<()> {
    send(Command::Start { consent: Some(consent) }).map(drop).map_err(explain)
}

#[tauri::command(async)]
pub fn stop() -> Reply<Option<String>> {
    let ended = send(Command::Stop).map_err(explain)?;
    Ok(ended.recording.map(|recording| recording.id))
}
