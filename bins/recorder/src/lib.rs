//! Records audio and nothing else. Runs under launchd so that no other Seatmate process can
//! take a recording down with it.
//!
//! This is a library so that tests can run the real recorder with simulated devices.

mod align;
mod check;
pub mod engine;
pub mod output;
mod server;
mod session;
mod system;
mod track;

use std::path::PathBuf;
use std::sync::Arc;

use seatmate_capture::{BoxedSource, CaptureError};

pub use server::run;

pub type OpenSource = Arc<dyn Fn() -> Result<BoxedSource, CaptureError> + Send + Sync>;

pub struct Config {
    pub data_dir: PathBuf,
    pub mic: OpenSource,
    pub system: OpenSource,
    pub disk: DiskLimits,
}

/// Free space, in bytes.
#[derive(Debug, Clone, Copy)]
pub struct DiskLimits {
    /// Refuse to start, or warn during a recording, below this.
    pub warn_below: u64,
    /// Stop cleanly below this, while there is still room to finish the files.
    pub stop_below: u64,
}

impl Default for DiskLimits {
    fn default() -> Self {
        Self { warn_below: 1 << 30, stop_below: 256 << 20 }
    }
}
