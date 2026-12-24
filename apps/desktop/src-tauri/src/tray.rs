//! The menu bar item and the app menu.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{AboutMetadata, Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::recorder::RecorderView;
use crate::{App, explain};

const TRAY: &str = "seatmate";

/// The standard menu, except that Quit first asks about a running recording.
pub fn app_menu(handle: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let quit =
        MenuItemBuilder::with_id("quit", "Quit Seatmate").accelerator("Cmd+Q").build(handle)?;
    let app = SubmenuBuilder::new(handle, "Seatmate")
        .about(Some(AboutMetadata::default()))
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&quit)
        .build()?;
    // Without this menu, the usual shortcuts do not work in text fields.
    let edit = SubmenuBuilder::new(handle, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(handle, "Window").minimize().close_window().build()?;
    MenuBuilder::new(handle).items(&[&app, &edit, &window]).build()
}

pub fn create(handle: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(TRAY)
        .icon(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .icon_as_template(true)
        .tooltip("Seatmate")
        .menu(&tray_menu(handle, false, false)?)
        .build(handle)?;
    Ok(())
}

fn tray_menu(handle: &AppHandle, connected: bool, recording: bool) -> tauri::Result<Menu<Wry>> {
    let record = if recording {
        MenuItemBuilder::with_id("stop", "Stop Recording")
    } else {
        MenuItemBuilder::with_id("record", "Record a Meeting…").enabled(connected)
    };
    MenuBuilder::new(handle)
        .item(&record.build(handle)?)
        .separator()
        .text("open", "Open Seatmate")
        .text("quit", "Quit Seatmate")
        .build()
}

/// What the menu bar shows now. Changing it needlessly would close a menu the user has open.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    title: Option<String>,
    connected: bool,
    recording: bool,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown { title: None, connected: false, recording: false });

/// Shows the recorder's state. Called several times a second while recording.
pub fn show(handle: &AppHandle, view: &RecorderView) {
    let Some(tray) = handle.tray_by_id(TRAY) else { return };
    let title = view.recording.as_ref().map(|recording| {
        let seconds = recording.elapsed_ms / 1000;
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes}:{seconds:02}")
        }
    });
    let (connected, recording) = (view.connected, view.recording.is_some());
    let next = Shown { title, connected, recording };
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if next.title != shown.title {
        let _ = tray.set_title(next.title.as_ref());
    }
    if (connected, recording) != (shown.connected, shown.recording)
        && let Ok(menu) = tray_menu(handle, connected, recording)
    {
        let _ = tray.set_menu(Some(menu));
    }
    *shown = next;
}

pub fn show_window(handle: &AppHandle) {
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn on_menu(handle: &AppHandle, id: &str) {
    match id {
        "open" => show_window(handle),
        // The window asks about consent.
        "record" => {
            show_window(handle);
            let _ = handle.emit("ask_to_record", ());
        }
        "stop" => {
            let handle = handle.clone();
            // Can take a few seconds, and this is the window's own thread.
            std::thread::spawn(move || {
                if let Err(error) = seatmate_proto::send(seatmate_proto::Command::Stop) {
                    show_window(&handle);
                    let _ = handle.emit("problem", explain(error));
                }
            });
        }
        "quit" if handle.state::<App>().is_recording() => {
            show_window(handle);
            let _ = handle.emit("ask_to_quit", ());
        }
        "quit" => handle.exit(0),
        _ => {}
    }
}
