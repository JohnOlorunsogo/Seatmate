//! Turns recorded audio into timed words. Works entirely on this computer.

mod echo;
mod split;
mod tracks;
mod transcriber;
mod vad;

pub use echo::remove_echo;
pub use split::{MAX_PIECE_SECONDS, Piece, split};
pub use tracks::{Tracks, load, to_16k};
pub use transcriber::{Transcriber, Word, load_model};
pub use vad::SpeechDetector;

/// Sample rate of everything after decoding. All speech models here expect it.
pub const RATE: usize = 16_000;

/// ONNX Runtime allows one environment per process, shared by all models.
pub struct Runtime(pub(crate) parakeet_rs::ort::environment::Environment);

impl Runtime {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self(parakeet_rs::ort::init().with_name("seatmate").build()?))
    }
}
