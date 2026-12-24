use anyhow::Context;
use clap::Parser;
use seatmate_asr::load_model;
use seatmate_engine::{AlreadyRunning, Config, follow_key, run};

#[derive(Parser)]
#[command(about = "Transcribes finished recordings")]
struct Args {
    /// Model for new meetings
    #[arg(long, default_value = seatmate_models::DEFAULT)]
    model: String,
    /// Quit once everything is transcribed
    #[arg(long)]
    until_idle: bool,
    /// Quit when the process with this id, which started the engine, is gone
    #[arg(long)]
    parent: Option<u32>,
    /// Also write summaries and minutes. Reads the key for the language model from the standard
    /// input, one JSON value per line, because others could see it among the arguments
    #[arg(long)]
    notes: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let data_dir = seatmate_proto::data_dir()?;
    let models = data_dir.join("models");
    // Without this check, new meetings would all be marked as failed.
    let model = seatmate_models::find(&args.model).context("unknown speech model")?;
    if model.installed(&models).is_none() {
        anyhow::bail!("install the speech model first: seatmate install {}", model.id);
    }
    // Leaves some cores for the call and the rest of the computer.
    let threads = std::thread::available_parallelism()?.get().saturating_sub(4).clamp(2, 6);
    let result = run(&Config {
        data_dir,
        model: args.model,
        load_model: Box::new(move |runtime, id| {
            let model = seatmate_models::find(id).with_context(|| format!("unknown model {id}"))?;
            let folder = model
                .installed(&models)
                .with_context(|| format!("the speech model {} is not installed", model.name))?;
            load_model(runtime, id, &folder, threads)
        }),
        until_idle: args.until_idle,
        parent: args.parent,
        notes: if args.notes { Some(follow_key(std::io::stdin())?) } else { None },
    });
    if result.as_ref().is_err_and(|error| error.is::<AlreadyRunning>()) {
        std::process::exit(seatmate_proto::ENGINE_ALREADY_RUNNING);
    }
    result
}
