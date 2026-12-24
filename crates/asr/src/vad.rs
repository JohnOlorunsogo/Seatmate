//! Finds speech with the Silero model, which is small enough to ship inside the program.

use parakeet_rs::ort;
use parakeet_rs::ort::session::Session;
use parakeet_rs::ort::value::Tensor;

use crate::{RATE, Runtime};

static MODEL: &[u8] = include_bytes!("../assets/silero_vad.onnx");

/// Samples per decision: 32 ms.
pub(crate) const WINDOW: usize = 512;
/// The model also wants the end of the previous window.
const CONTEXT: usize = 64;

pub struct SpeechDetector {
    session: Session,
}

impl SpeechDetector {
    pub fn new(runtime: &Runtime) -> anyhow::Result<Self> {
        let open = || -> ort::Result<Session> {
            Session::builder(&runtime.0)?
                .with_intra_threads(1)?
                .with_inter_threads(1)?
                .commit_from_memory(MODEL)
        };
        let session = open()?;
        Ok(Self { session })
    }

    /// How likely each 32 ms window holds speech, from 0 to 1.
    pub fn listen(&mut self, audio: &[i16]) -> anyhow::Result<Vec<f32>> {
        let mut state = vec![0.0f32; 256];
        let mut input = vec![0.0f32; CONTEXT + WINDOW];
        let mut likely = Vec::with_capacity(audio.len() / WINDOW + 1);
        for window in audio.chunks(WINDOW) {
            input.copy_within(WINDOW.., 0);
            input[CONTEXT..].fill(0.0);
            for (to, from) in input[CONTEXT..].iter_mut().zip(window) {
                *to = f32::from(*from) / 32_768.0;
            }
            // Digital silence needs no model, and long recordings have a lot of it.
            if window.iter().all(|sample| *sample == 0) {
                state.fill(0.0);
                likely.push(0.0);
                continue;
            }
            let outputs = self.session.run(ort::inputs![
                "input" => Tensor::from_array(([1, input.len()], input.clone()))?,
                "state" => Tensor::from_array(([2, 1, 128], std::mem::take(&mut state)))?,
                "sr" => Tensor::from_array(((), vec![RATE as i64]))?,
            ])?;
            likely.push(outputs["output"].try_extract_tensor::<f32>()?.1[0]);
            state = outputs["stateN"].try_extract_tensor::<f32>()?.1.to_vec();
        }
        Ok(likely)
    }
}
