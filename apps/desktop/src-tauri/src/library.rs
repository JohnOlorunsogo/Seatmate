//! What the window asks about meetings and transcripts. Commands marked `async` run on their own
//! thread and keep the window responsive.

use std::path::Path;

use anyhow::{Context, ensure};
use seatmate_notes::{About, minutes};
use seatmate_store::{Job, JobState, Meeting, Speaker, markdown};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::{App, Reply, explain};

#[derive(Debug, PartialEq, Serialize)]
pub struct MeetingView {
    id: String,
    title: Option<String>,
    started_unix_ms: i64,
    duration_ms: i64,
    interrupted: bool,
    consent: Option<String>,
    attendees: Option<String>,
    state: Progress,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum Progress {
    Waiting,
    /// `total` is 0 while the audio is being prepared.
    Transcribing {
        done: u32,
        total: u32,
    },
    Ready,
    Failed {
        error: String,
    },
}

#[derive(Serialize)]
pub struct TranscriptView {
    model: String,
    lines: Vec<Line>,
}

#[derive(Serialize)]
pub struct Line {
    speaker: &'static str,
    start_ms: i64,
    end_ms: i64,
    text: String,
}

#[derive(Serialize)]
pub struct HitView {
    meeting_id: String,
    speaker: &'static str,
    start_ms: i64,
    /// Matches are in `[brackets]`.
    excerpt: String,
}

fn view(meeting: Meeting, jobs: &[Job]) -> MeetingView {
    let job = jobs.iter().filter(|job| job.meeting_id == meeting.id).max_by_key(|job| job.id);
    let state = match job {
        None => Progress::Waiting,
        Some(job) => match job.state {
            JobState::Queued => Progress::Waiting,
            JobState::Running => {
                Progress::Transcribing { done: job.pieces_done, total: job.pieces_total }
            }
            JobState::Done => Progress::Ready,
            JobState::Failed => Progress::Failed { error: job.error.clone().unwrap_or_default() },
        },
    };
    MeetingView {
        id: meeting.id,
        title: meeting.title,
        started_unix_ms: meeting.started_unix_ms,
        duration_ms: meeting.duration_ms,
        interrupted: meeting.interrupted,
        consent: meeting.consent,
        attendees: meeting.attendees,
        state,
    }
}

#[tauri::command(async)]
pub fn meetings(app: State<'_, App>) -> Reply<Vec<MeetingView>> {
    let store = app.store();
    let jobs = store.jobs().map_err(explain)?;
    let meetings = store.meetings().map_err(explain)?;
    Ok(meetings.into_iter().map(|meeting| view(meeting, &jobs)).collect())
}

#[tauri::command(async)]
pub fn transcript(app: State<'_, App>, id: &str) -> Reply<Option<TranscriptView>> {
    let transcript = app.store().transcript(id).map_err(explain)?;
    Ok(transcript.map(|transcript| {
        let lines = transcript.utterances.into_iter().map(|said| Line {
            speaker: said.speaker.name(),
            start_ms: said.start_ms,
            end_ms: said.end_ms,
            text: said.text,
        });
        TranscriptView { model: transcript.model, lines: lines.collect() }
    }))
}

#[tauri::command(async)]
pub fn rename(app: State<'_, App>, id: &str, title: &str) -> Reply<()> {
    let title = Some(title.trim()).filter(|title| !title.is_empty());
    app.store().rename(id, title).map_err(explain)
}

#[tauri::command(async)]
pub fn correct(
    app: State<'_, App>,
    id: &str,
    position: u32,
    before: &str,
    after: &str,
) -> Reply<()> {
    match app.store().correct(id, position, before, after) {
        Ok(true) => Ok(()),
        Ok(false) => Err("this line has changed meanwhile, so nothing was saved".into()),
        Err(error) => Err(explain(error)),
    }
}

#[tauri::command(async)]
pub fn search(app: State<'_, App>, words: &str) -> Reply<Vec<HitView>> {
    let hits = app.store().search(words, 100).map_err(explain)?;
    let view = |hit: seatmate_store::Hit| HitView {
        meeting_id: hit.meeting_id,
        speaker: Speaker::name(hit.speaker),
        start_ms: hit.start_ms,
        excerpt: hit.excerpt,
    };
    Ok(hits.into_iter().map(view).collect())
}

#[tauri::command(async)]
pub fn retry(app: State<'_, App>, id: &str) -> Reply<()> {
    app.store().enqueue(id, app.model.id, true).map_err(explain)
}

#[derive(Serialize)]
pub struct NotesView {
    state: Writing,
    /// From the last time it worked.
    notes: Option<seatmate_notes::Notes>,
    model: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum Writing {
    /// Nobody asked for them.
    No,
    Waiting {
        reason: Option<String>,
    },
    Running {
        done: u32,
        total: u32,
    },
    Ready,
    Failed {
        error: String,
    },
}

#[tauri::command(async)]
pub fn notes(app: State<'_, App>, id: &str) -> Reply<NotesView> {
    let Some(found) = app.store().notes(id).map_err(explain)? else {
        return Ok(NotesView { state: Writing::No, notes: None, model: None });
    };
    let state = match found.state {
        JobState::Queued => Writing::Waiting { reason: found.error },
        JobState::Running => Writing::Running { done: found.parts_done, total: found.parts_total },
        JobState::Done => Writing::Ready,
        JobState::Failed => Writing::Failed { error: found.error.unwrap_or_default() },
    };
    let notes = found.content.map(|content| serde_json::from_str(&content)).transpose();
    Ok(NotesView { state, notes: notes.map_err(explain)?, model: found.model })
}

#[tauri::command(async)]
pub fn write_notes(app: State<'_, App>, id: &str) -> Reply<()> {
    app.store().enqueue_notes(id).map_err(explain)
}

#[tauri::command(async)]
pub fn set_attendees(app: State<'_, App>, id: &str, names: &str) -> Reply<()> {
    let names = Some(names.trim()).filter(|names| !names.is_empty());
    app.store().set_attendees(id, names).map_err(explain)
}

/// The parts of the minutes that depend on the user's language and time zone.
#[derive(Deserialize)]
pub struct Details {
    title: String,
    when: String,
    duration: String,
}

fn minutes_of(app: &App, id: &str, details: &Details) -> anyhow::Result<String> {
    let store = app.store();
    let meeting = store.meeting(id)?.context("this meeting is gone")?;
    let content = store.notes(id)?.and_then(|notes| notes.content);
    let notes = serde_json::from_str(&content.context("this meeting has no minutes yet")?)?;
    let about = About {
        title: &details.title,
        when: &details.when,
        duration: &details.duration,
        attendees: meeting.attendees.as_deref(),
    };
    Ok(minutes(&about, &notes))
}

#[tauri::command(async)]
pub fn minutes_text(app: State<'_, App>, id: &str, details: Details) -> Reply<String> {
    minutes_of(&app, id, &details).map_err(explain)
}

/// Asks where to save the minutes, or the transcript if there are no `details`. Returns false
/// if the user changed their mind.
#[tauri::command(async)]
pub fn export(handle: AppHandle, id: &str, heading: &str, details: Option<Details>) -> Reply<bool> {
    let app = handle.state::<App>();
    let text = match details {
        Some(details) => minutes_of(&app, id, &details).map_err(explain)?,
        None => {
            let found = app.store().transcript(id).map_err(explain)?;
            let found = found.context("this meeting has no transcript yet").map_err(explain)?;
            markdown(heading, &found)
        }
    };
    let chosen = handle
        .dialog()
        .file()
        .set_file_name(file_name(heading))
        .add_filter("Markdown", &["md"])
        .blocking_save_file();
    let Some(path) = chosen else { return Ok(false) };
    let path = path.into_path().map_err(explain)?;
    std::fs::write(&path, text)
        .with_context(|| format!("saving {}", path.display()))
        .map_err(explain)?;
    Ok(true)
}

#[tauri::command(async)]
pub fn delete(app: State<'_, App>, id: &str) -> Reply<()> {
    remove(&app, id).map_err(explain)
}

/// The recording goes first. After a crash in between, the meeting is still listed and can be
/// deleted again. The other way round, it would be found and transcribed anew.
fn remove(app: &App, id: &str) -> anyhow::Result<()> {
    let Some(meeting) = app.store().meeting(id)? else { return Ok(()) };
    // Anything but a plain name could reach the other recordings.
    let name = Path::new(&meeting.directory);
    ensure!(name.file_name() == Some(name.as_os_str()), "its folder has an unexpected name");
    let folder = app.recordings().join(name);
    if folder.try_exists()? {
        (app.trash)(&folder).context("moving the recording to the Trash")?;
    }
    app.store().delete(id)?;
    app.player.forget(id);
    Ok(())
}

fn file_name(heading: &str) -> String {
    let allowed = |c: char| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c };
    let name: String = heading.chars().map(allowed).take(100).collect();
    format!("{}.md", name.trim().trim_start_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::tests::app;

    fn listed(app: &App) -> usize {
        app.store().meetings().unwrap().len()
    }

    #[test]
    fn a_meeting_is_kept_if_its_recording_cannot_be_moved() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| anyhow::bail!("the Trash is full"));
        let error = format!("{:#}", remove(&app, "a").unwrap_err());
        assert!(error.contains("the Trash is full"), "{error}");
        assert_eq!(listed(&app), 1);
        assert!(app.recordings().join("a").exists());
    }

    #[test]
    fn deleting_can_be_finished_after_a_crash() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| anyhow::bail!("there is nothing to move"));
        std::fs::remove_dir_all(app.recordings().join("a")).unwrap();
        remove(&app, "a").unwrap();
        assert_eq!(listed(&app), 0);
        remove(&app, "a").unwrap();
    }

    #[test]
    fn only_the_folder_of_the_meeting_itself_can_be_moved() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |path| panic!("tried to move {}", path.display()));
        for directory in ["", ".", "..", "a/..", "/", "../run", "a/b"] {
            let meeting = app.store().meeting("a").unwrap().unwrap();
            app.store().save_meeting(&Meeting { directory: directory.into(), ..meeting }).unwrap();
            assert!(remove(&app, "a").is_err(), "{directory}");
        }
        assert_eq!(listed(&app), 1);
    }

    #[test]
    fn export_names_are_safe() {
        assert_eq!(file_name("Budget 3/4: \"final\"?"), "Budget 3-4- -final--.md");
        assert_eq!(file_name("../../etc"), "-..-etc.md");
        assert_eq!(file_name(&"é".repeat(300)).chars().count(), 103);
    }
}
