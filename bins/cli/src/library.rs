//! Meetings, transcripts and speech models.

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use seatmate_models::{CATALOG, Source, find};
use seatmate_proto::data_dir;
use seatmate_store::{JobState, Meeting, Speaker, Store};

fn open() -> anyhow::Result<Store> {
    let folder = data_dir()?;
    std::fs::create_dir_all(&folder)?;
    Ok(Store::open(&folder.join("seatmate.db"))?)
}

/// Finds a meeting by the beginning or the end of its id.
fn meeting(store: &Store, id: &str) -> anyhow::Result<Meeting> {
    let all = store.meetings()?.into_iter();
    let mut found: Vec<_> =
        all.filter(|meeting| meeting.id.starts_with(id) || meeting.id.ends_with(id)).collect();
    ensure!(found.len() < 2, "{id} fits several meetings");
    found.pop().with_context(|| format!("no meeting {id}"))
}

/// Runs the engine until everything is transcribed, starting it again if it crashes.
pub fn transcribe(id: Option<&str>, model: &str) -> anyhow::Result<()> {
    let store = open()?;
    if let Some(id) = id {
        store.enqueue(&meeting(&store, id)?.id, model, true)?;
    }
    let engine = std::env::current_exe()?.with_file_name("seatmate-engine");
    let started = Command::new(&engine).args(["--until-idle", "--model", model]).spawn();
    let mut process = started.with_context(|| format!("starting {}", engine.display()))?;
    let mut shown = String::new();
    loop {
        let ended = process.try_wait()?;
        let jobs = store.jobs()?;
        let running = jobs.iter().find(|job| job.state == JobState::Running);
        let line = running.map_or(String::new(), |job| {
            format!("{}: {} of {} pieces", job.meeting_id, job.pieces_done, job.pieces_total)
        });
        if line != shown && !line.is_empty() {
            println!("{line}");
        }
        shown = line;
        match ended {
            Some(status) if status.success() => break,
            // Killed by a signal: a crash. The store gives up on a job that does this repeatedly.
            Some(status) if status.code().is_none() && running.is_some() => {
                eprintln!("the engine crashed, starting it again");
                process = Command::new(&engine).args(["--until-idle", "--model", model]).spawn()?;
            }
            Some(status) => bail!("the engine failed: {status}"),
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    let mut failed = false;
    for job in store.jobs()? {
        if let Some(error) = job.error {
            eprintln!("{}: {error}", job.meeting_id);
            failed = true;
        }
    }
    ensure!(!failed, "not everything was transcribed");
    Ok(())
}

pub fn meetings() -> anyhow::Result<()> {
    let store = open()?;
    let jobs = store.jobs()?;
    for meeting in store.meetings()? {
        let job = jobs.iter().filter(|job| job.meeting_id == meeting.id).max_by_key(|job| job.id);
        let state = job.map_or("not transcribed", |job| match job.state {
            JobState::Queued => "waiting",
            JobState::Running => "transcribing",
            JobState::Done => "transcribed",
            JobState::Failed => "failed",
        });
        println!("{}  {}  {state}", meeting.id, clock(meeting.duration_ms));
    }
    Ok(())
}

pub fn show(id: &str) -> anyhow::Result<()> {
    let store = open()?;
    let meeting = meeting(&store, id)?;
    let transcript = store.transcript(&meeting.id)?.context("not transcribed yet")?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "# Meeting {}\n", meeting.id)?;
    for said in transcript.utterances {
        writeln!(out, "**{}** ({}): {}\n", name(said.speaker), clock(said.start_ms), said.text)?;
    }
    Ok(())
}

pub fn search(words: &str) -> anyhow::Result<()> {
    for hit in open()?.search(words, 50)? {
        let (who, at) = (name(hit.speaker), clock(hit.start_ms));
        println!("{}  {at}  {who}: {}", hit.meeting_id, hit.excerpt);
    }
    Ok(())
}

pub fn models() -> anyhow::Result<()> {
    let folder = data_dir()?.join("models");
    for model in CATALOG {
        let state = if model.installed(&folder).is_some() { "installed" } else { "" };
        let megabytes = model.bytes() / 1_000_000;
        println!("{:<36} {megabytes:>5} MB  {:<26} {state}", model.id, model.licence);
    }
    Ok(())
}

pub fn install(id: &str, from: Option<&Path>) -> anyhow::Result<()> {
    let model = find(id).with_context(|| format!("unknown model {id}"))?;
    let source = from.map_or(Source::Internet, Source::Folder);
    let mut shown = 0;
    let path = model.install(&data_dir()?.join("models"), &source, |done| {
        let percent = done * 100 / model.bytes();
        if percent >= shown + 5 {
            shown = percent;
            println!("{percent}%");
        }
    })?;
    println!("installed in {}", path.display());
    Ok(())
}

fn name(speaker: Speaker) -> &'static str {
    match speaker {
        Speaker::Me => "Me",
        Speaker::Others => "Others",
    }
}

fn clock(ms: i64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}
