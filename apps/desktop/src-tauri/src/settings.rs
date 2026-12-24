//! What the user can choose, above all which language model writes the summaries.

use std::time::Instant;

use anyhow::ensure;
use seatmate_notes::{Address, Ask, Client, Key, Place};
use seatmate_store::{Settings, Writer};
use serde::Serialize;
use tauri::State;

use crate::{App, Reply, explain};

/// What a choice of model means.
#[derive(Debug, PartialEq, Serialize)]
pub struct WriterView {
    model: String,
    /// Who gets to read the transcripts, if that is not this Mac.
    reader: Option<String>,
    /// That computer is in the user's own network.
    nearby: bool,
    has_key: bool,
}

#[tauri::command(async)]
pub fn settings(app: State<'_, App>) -> Reply<Settings> {
    app.store().settings().map_err(explain)
}

/// What Seatmate comes with.
#[tauri::command]
pub fn usual_settings() -> Settings {
    Settings::default()
}

#[tauri::command(async)]
pub fn describe(app: State<'_, App>, writer: Writer) -> Reply<WriterView> {
    let address = Address::of(&writer).map_err(explain)?;
    let has_key = app.keys.get(&address.origin).map_err(explain)?.is_some();
    let reader = (address.place != Place::ThisMac).then_some(address.host);
    let model = writer.model;
    Ok(WriterView { model, reader, nearby: address.place == Place::Network, has_key })
}

/// `key` is what the user typed: `None` keeps the one there is, and an empty one removes it.
#[tauri::command(async)]
pub fn save_settings(app: State<'_, App>, mut settings: Settings, key: Option<&str>) -> Reply<()> {
    settings.tidy();
    save(&app, &settings, key).map_err(explain)
}

fn save(app: &App, settings: &Settings, key: Option<&str>) -> anyhow::Result<()> {
    if let Some(writer) = &settings.writer {
        ensure!(!writer.model.trim().is_empty(), "choose a model first");
        let address = Address::of(writer)?;
        if let Some(key) = key.map(str::trim) {
            app.keys.set(&address.origin, Some(key).filter(|key| !key.is_empty()))?;
        }
        app.engine.set_key(find_key(app, writer, None)?);
    } else {
        app.engine.set_key(None);
    }
    // Last, because the engine starts to work with the new settings at once.
    app.store().save_settings(settings)?;
    Ok(())
}

/// The typed key, or else the one kept for this server.
fn find_key(app: &App, writer: &Writer, typed: Option<&str>) -> anyhow::Result<Option<Key>> {
    let origin = Address::of(writer)?.origin;
    let secret = match typed.map(str::trim) {
        Some(typed) => Some(typed.to_owned()).filter(|typed| !typed.is_empty()),
        None => app.keys.get(&origin)?,
    };
    Ok(secret.map(|secret| Key { origin, secret }))
}

/// Gives the engine its key when the app starts.
pub fn hand_over_key(app: &App) {
    let Ok(Settings { writer: Some(writer), .. }) = app.store().settings() else { return };
    match find_key(app, &writer, None) {
        Ok(key) => app.engine.set_key(key),
        Err(error) => eprintln!("cannot get the key for the language model: {error:#}"),
    }
}

/// The models a server offers.
#[tauri::command(async)]
pub fn models(app: State<'_, App>, writer: Writer, key: Option<&str>) -> Reply<Vec<String>> {
    let key = find_key(&app, &writer, key).map_err(explain)?;
    Client::new(&writer, key.as_ref()).and_then(|client| client.models()).map_err(explain)
}

/// Has the chosen model answer one made-up question. Returns how many seconds that took.
#[tauri::command(async)]
pub fn try_writer(app: State<'_, App>) -> Reply<f64> {
    let try_it = || {
        let settings = app.store().settings()?;
        let writer = settings.writer.ok_or_else(|| anyhow::anyhow!("no model is chosen"))?;
        let key = find_key(&app, &writer, None)?;
        let begun = Instant::now();
        let mut client = Client::new(&writer, key.as_ref())?;
        client.prepare()?;
        client.ask(&seatmate_notes::sample())?;
        anyhow::Ok(begun.elapsed().as_secs_f64())
    };
    try_it().map_err(explain)
}

#[cfg(test)]
mod tests {
    use seatmate_store::Service;

    use super::*;
    use crate::playback::tests::app;

    fn settings(address: &str) -> Settings {
        let (address, model) = (address.into(), "m".into());
        let writer = Writer { service: Service::Other, address, model, automatic: true };
        Settings { writer: Some(writer), ..Settings::default() }
    }

    #[test]
    fn a_key_stays_with_its_server_and_out_of_the_files() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| Ok(()));
        let (one, two) =
            (settings("https://one.example.com/v1"), settings("https://two.example.com"));
        let key = |settings: &Settings| {
            find_key(&app, settings.writer.as_ref().unwrap(), None).unwrap().map(|key| key.secret)
        };
        save(&app, &one, Some(" test-key-one ")).unwrap();
        assert_eq!(key(&one).as_deref(), Some("test-key-one"));
        // Another server does not get it, and going back finds it again.
        save(&app, &two, None).unwrap();
        assert_eq!(key(&two), None);
        save(&app, &one, None).unwrap();
        assert_eq!(key(&one).as_deref(), Some("test-key-one"));
        for file in std::fs::read_dir(folder.path()).unwrap().map(Result::unwrap) {
            if file.path().is_file() {
                let content = std::fs::read(file.path()).unwrap();
                let found = content.windows(12).any(|part| part == b"test-key-one");
                assert!(!found, "{}", file.path().display());
            }
        }
        save(&app, &one, Some("")).unwrap();
        assert_eq!(key(&one), None);
    }

    #[test]
    fn unusable_settings_are_not_saved() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| Ok(()));
        let mut nameless = settings("https://example.com");
        nameless.writer.as_mut().unwrap().model = " ".into();
        for wrong in [settings("http://example.com"), nameless] {
            assert!(save(&app, &wrong, Some("test-key")).is_err());
            assert_eq!(app.store().settings().unwrap(), Settings::default());
        }
    }
}
