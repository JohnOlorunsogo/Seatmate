//! Records audio and nothing else. Runs under launchd so that no other Seatmate process can
//! take a recording down with it.
//!
//! Milestone 1 writes plain WAV. The crash-safe format replaces `track.rs` in milestone 2.

mod server;
mod session;
mod track;

fn main() -> anyhow::Result<()> {
    server::run()
}
