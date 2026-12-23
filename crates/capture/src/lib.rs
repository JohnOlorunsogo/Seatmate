//! Audio capture. Every block carries the host clock time of its first frame, so tracks
//! recorded from different devices can be placed on one timeline.

pub mod ring;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Capture, start_mic, start_system};

/// A running audio source. Dropping it stops the source.
pub trait AudioSource {
    fn sample_rate(&self) -> u32;

    /// Appends the next block to `out` and returns its start on the host clock in nanoseconds.
    /// Returns `None` when nothing is waiting.
    fn read(&mut self, out: &mut Vec<f32>) -> Option<u64>;

    /// Frames lost because the reader fell behind.
    fn dropped_frames(&self) -> u64;
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("{step} failed (Core Audio status {status})")]
    CoreAudio { step: &'static str, status: i32 },
    #[error("no input device is available")]
    NoInputDevice,
    #[error("unsupported audio format: {0}")]
    Format(String),
}
