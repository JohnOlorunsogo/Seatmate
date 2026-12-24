mod library;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use seatmate_proto::{Command, Status, send, subscribe};

#[derive(Parser)]
#[command(name = "seatmate", about = "Control the Seatmate recorder")]
struct Args {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Start recording, or show the recording already running
    Start {
        /// What the participants agreed to; stored with the recording
        #[arg(long)]
        consent: Option<String>,
    },
    /// Stop recording and save the files
    Stop,
    /// Show what the recorder is doing
    Status,
    /// Follow the recording live
    Watch,
    /// Repair an interrupted recording. Do not use on one still being recorded
    Repair { directory: PathBuf },
    /// Transcribe all new recordings, or one meeting again
    Transcribe {
        meeting: Option<String>,
        #[arg(long, default_value = seatmate_models::DEFAULT)]
        model: String,
    },
    /// List meetings
    Meetings,
    /// Print a transcript as Markdown
    Show { meeting: String },
    /// Search all transcripts
    Search { words: Vec<String> },
    /// List speech models
    Models,
    /// Download and install a speech model
    Install {
        #[arg(default_value = seatmate_models::DEFAULT)]
        model: String,
        /// Copy the files from this folder instead of downloading them
        #[arg(long)]
        from: Option<PathBuf>,
    },
}

fn main() -> anyhow::Result<()> {
    match Args::parse().action {
        Action::Start { consent } => print(&send(Command::Start { consent })?),
        Action::Stop => print(&send(Command::Stop)?),
        Action::Status => print(&send(Command::Status)?),
        Action::Watch => {
            for status in subscribe()? {
                println!("{}", summary(&status?));
            }
            Ok(())
        }
        Action::Repair { directory } => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
            println!("{:#?}", seatmate_session::repair(&directory, now.try_into()?)?);
            Ok(())
        }
        Action::Transcribe { meeting, model } => library::transcribe(meeting.as_deref(), &model),
        Action::Meetings => library::meetings(),
        Action::Show { meeting } => library::show(&meeting),
        Action::Search { words } => library::search(&words.join(" ")),
        Action::Models => library::models(),
        Action::Install { model, from } => library::install(&model, from.as_deref()),
    }
}

fn print(status: &Status) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(status)?);
    Ok(())
}

fn summary(status: &Status) -> String {
    let Some(recording) = &status.recording else {
        return status.notice.clone().unwrap_or_else(|| "not recording".into());
    };
    let mut line = format!("{:>7.1}s", recording.elapsed_ms as f64 / 1000.0);
    for track in &recording.tracks {
        let bars = "#".repeat((track.level * 20.0).round() as usize);
        line += &format!("  {} [{bars:<20}]", track.name);
        if track.gaps > 0 {
            line += &format!(" {} ms missing", track.missing_ms);
        }
        if let Some(warning) = &track.warning {
            line += &format!(" ! {warning}");
        }
    }
    for warning in &recording.warnings {
        line += &format!("  ! {warning}");
    }
    line
}
