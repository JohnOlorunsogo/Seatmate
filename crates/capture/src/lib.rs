//! Audio capture. Every block carries the host clock time of its first frame, so tracks
//! recorded from different devices can be placed on one timeline.

#[cfg(feature = "fake")]
pub mod fake;
pub mod ring;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Capture, KeepAwake, host_now_ns, start_mic, start_system};

/// A running audio source. Dropping it stops the source.
pub trait AudioSource {
    fn sample_rate(&self) -> u32;

    /// Appends the next block to `out` and returns its start on the host clock in nanoseconds.
    /// Returns `None` when nothing is waiting.
    fn read(&mut self, out: &mut Vec<f32>) -> Option<u64>;

    /// The device this source reads from has changed or gone, so it should be reopened.
    fn is_stale(&self) -> bool {
        false
    }

    /// Whether complete digital silence would be suspicious right now.
    fn sound_expected(&self) -> bool {
        true
    }
}

pub type BoxedSource = Box<dyn AudioSource + Send>;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("{step} failed (Core Audio status {status})")]
    CoreAudio { step: &'static str, status: i32 },
    #[error("no input device is available")]
    NoInputDevice,
    #[error("unsupported audio format: {0}")]
    Format(String),
}
