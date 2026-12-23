//! Project tasks: `cargo xtask bundle`, `cargo xtask check-deps`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail, ensure};
use clap::Parser;

#[derive(Parser)]
enum Task {
    /// Build and sign target/bundle/Seatmate.app
    Bundle,
    /// Fail if the recorder depends on network, database or model code
    CheckDeps,
}

/// The recorder must stay small. Matching is on whole crate names or a `name-` prefix.
const BANNED_IN_RECORDER: &[&str] = &[
    "tokio",
    "hyper",
    "reqwest",
    "ureq",
    "rustls",
    "native-tls",
    "curl",
    "rusqlite",
    "libsqlite3-sys",
    "sqlx",
    "ort",
    "parakeet-rs",
    "whisper-rs",
    "llama-cpp",
    "tauri",
];

fn main() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().context("no workspace root")?;
    match Task::parse() {
        Task::Bundle => {
            check_deps(root)?;
            bundle(root)
        }
        Task::CheckDeps => check_deps(root),
    }
}

fn check_deps(root: &Path) -> anyhow::Result<()> {
    let args = ["tree", "-p", "seatmate-recorder", "--edges", "normal", "--prefix", "none"];
    let tree = output(Command::new("cargo").args(args).current_dir(root))?;
    let found: Vec<_> = tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| {
            BANNED_IN_RECORDER.iter().any(|ban| {
                name.strip_prefix(ban).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            })
        })
        .collect();
    ensure!(found.is_empty(), "the recorder must not depend on: {}", found.join(", "));
    println!("recorder dependencies are clean");
    Ok(())
}

fn bundle(root: &Path) -> anyhow::Result<()> {
    run(Command::new("cargo")
        .args(["build", "--release", "-p", "seatmate-recorder", "-p", "seatmate-devhost"])
        .args(["-p", "seatmate-cli"])
        .current_dir(root))?;

    let release = root.join("target/release");
    let packaging = root.join("packaging");
    let app = root.join("target/bundle/Seatmate.app");
    if app.exists() {
        fs::remove_dir_all(&app)?;
    }
    let contents = app.join("Contents");
    let recorder = contents.join("Helpers/SeatmateRecorder.app");

    let files: [(PathBuf, PathBuf); 5] = [
        (packaging.join("app.Info.plist"), contents.join("Info.plist")),
        (release.join("seatmate-devhost"), contents.join("MacOS/seatmate-devhost")),
        (
            packaging.join("app.seatmate.recorder.plist"),
            contents.join("Library/LaunchAgents/app.seatmate.recorder.plist"),
        ),
        (packaging.join("recorder.Info.plist"), recorder.join("Contents/Info.plist")),
        (release.join("seatmate-recorder"), recorder.join("Contents/MacOS/seatmate-recorder")),
    ];
    for (from, to) in &files {
        fs::create_dir_all(to.parent().context("no parent folder")?)?;
        fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
    }

    let identity = signing_identity()?;
    // Both need the microphone entitlement: macOS checks the main app's, because the launchd job
    // is associated with it, and silently records zeros if it is missing.
    let entitlements = packaging.join("audio.entitlements");
    // Inner code first: the outer signature covers it.
    sign(&identity, &recorder, &entitlements)?;
    sign(&identity, &app, &entitlements)?;
    run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(&app))?;
    println!("{}", app.display());
    Ok(())
}

/// A stable identity matters: macOS ties audio permissions to it, so ad-hoc signing would ask
/// for permission again after every build.
fn signing_identity() -> anyhow::Result<String> {
    if let Ok(identity) = std::env::var("SEATMATE_SIGN_IDENTITY") {
        return Ok(identity);
    }
    let list = output(Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]))?;
    list.lines()
        .find(|line| {
            line.contains("Developer ID Application") || line.contains("Apple Development")
        })
        .and_then(|line| line.split_whitespace().nth(1))
        .map(str::to_owned)
        .context("no signing certificate found; add one in Xcode > Settings > Accounts")
}

fn sign(identity: &str, target: &Path, entitlements: &Path) -> anyhow::Result<()> {
    let mut command = Command::new("codesign");
    command.args(["--force", "--options", "runtime", "--timestamp=none", "--sign", identity]);
    run(command.arg("--entitlements").arg(entitlements).arg(target))
}

fn run(command: &mut Command) -> anyhow::Result<()> {
    let status = command.status().with_context(|| format!("running {command:?}"))?;
    if !status.success() {
        bail!("{:?} failed: {status}", command.get_program());
    }
    Ok(())
}

fn output(command: &mut Command) -> anyhow::Result<String> {
    let result = command.output().with_context(|| format!("running {command:?}"))?;
    if !result.status.success() {
        bail!("{:?} failed: {}", command.get_program(), String::from_utf8_lossy(&result.stderr));
    }
    Ok(String::from_utf8(result.stdout)?)
}
