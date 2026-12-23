use clap::{Parser, Subcommand};
use seatmate_proto::Command;

#[derive(Parser)]
#[command(name = "seatmate", about = "Control the Seatmate recorder")]
struct Args {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Start recording, or show the recording already running
    Start,
    /// Stop recording and save the files
    Stop,
    /// Show what the recorder is doing
    Status,
}

fn main() -> anyhow::Result<()> {
    let command = match Args::parse().action {
        Action::Start => Command::Start,
        Action::Stop => Command::Stop,
        Action::Status => Command::Status,
    };
    println!("{}", serde_json::to_string_pretty(&seatmate_proto::send(command)?)?);
    Ok(())
}
