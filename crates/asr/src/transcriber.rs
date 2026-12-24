//! One interface for all speech models.

use std::path::Path;

use anyhow::{Context, bail};
use parakeet_rs::{
    ExecutionConfig, Nemotron, ParakeetTDT, ParakeetUnified, TimedToken, TimestampMode,
    Transcriber as _,
};

use crate::{RATE, Runtime};

/// Times are in seconds from the start of the piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

pub trait Transcriber {
    /// Transcribes one piece of 16 kHz audio.
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>>;
}

/// Loads the model that `folder` holds. `id` is its name in the model catalogue.
pub fn load_model(
    runtime: &Runtime,
    id: &str,
    folder: &Path,
    threads: usize,
) -> anyhow::Result<Box<dyn Transcriber>> {
    let config = || {
        let config = ExecutionConfig::new().with_environment(runtime.0.clone());
        Some(config.with_intra_threads(threads))
    };
    let model: Box<dyn Transcriber> = if id.starts_with("parakeet-tdt") {
        Box::new(Tdt(ParakeetTDT::from_pretrained(folder, config())?))
    } else if id.starts_with("parakeet-unified") {
        Box::new(Unified(ParakeetUnified::from_pretrained(folder, config())?))
    } else if id.starts_with("nemotron") {
        Box::new(Streaming(Nemotron::from_pretrained(folder, config())?))
    } else if id.starts_with("whisper") {
        load_whisper(folder, threads).context("loading Whisper")?
    } else {
        bail!("unknown model {id}")
    };
    Ok(model)
}

struct Tdt(ParakeetTDT);
struct Unified(ParakeetUnified);
struct Streaming(Nemotron);

impl Transcriber for Tdt {
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>> {
        let words = Some(TimestampMode::Words);
        Ok(join(self.0.transcribe_samples(audio.to_vec(), RATE as u32, 1, words)?.tokens))
    }
}

impl Transcriber for Unified {
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>> {
        let words = Some(TimestampMode::Words);
        Ok(join(self.0.transcribe_samples(audio.to_vec(), RATE as u32, 1, words)?.tokens))
    }
}

impl Transcriber for Streaming {
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>> {
        self.0.reset();
        let words = Some(TimestampMode::Words);
        Ok(join(self.0.transcribe_audio_with_timestamps(audio, words)?.tokens))
    }
}

/// The library returns punctuation as words of its own.
fn join(tokens: Vec<TimedToken>) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::with_capacity(tokens.len());
    for token in tokens {
        let text = token.text.trim();
        let mark = !text.is_empty()
            && text.chars().all(|c| matches!(c, '.' | ',' | '?' | '!' | ':' | ';'));
        match words.last_mut() {
            Some(last) if mark => last.text.push_str(text),
            _ if text.is_empty() => {}
            _ => words.push(Word { text: text.into(), start: token.start, end: token.end }),
        }
    }
    words
}

#[cfg(not(feature = "whisper"))]
fn load_whisper(_: &Path, _: usize) -> anyhow::Result<Box<dyn Transcriber>> {
    bail!("this build does not include Whisper")
}

#[cfg(feature = "whisper")]
fn load_whisper(folder: &Path, threads: usize) -> anyhow::Result<Box<dyn Transcriber>> {
    use whisper_rs::{WhisperContext, WhisperContextParameters};
    whisper_rs::install_logging_hooks();
    let file = std::fs::read_dir(folder)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|end| end == "bin"))
        .context("no model file")?;
    let context = WhisperContext::new_with_params(&file, WhisperContextParameters::default())?;
    Ok(Box::new(Whisper { state: context.create_state()?, threads }))
}

#[cfg(feature = "whisper")]
struct Whisper {
    state: whisper_rs::WhisperState,
    threads: usize,
}

#[cfg(feature = "whisper")]
impl Transcriber for Whisper {
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>> {
        use whisper_rs::{FullParams, SamplingStrategy};
        let search = SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 };
        let mut params = FullParams::new(search);
        params.set_language(Some("en"));
        params.set_n_threads(self.threads as i32);
        params.set_no_context(true);
        params.set_suppress_nst(true);
        params.set_token_timestamps(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        // Whisper refuses less than a second.
        let mut audio = audio.to_vec();
        audio.resize(audio.len().max(RATE * 11 / 10), 0.0);
        self.state.full(params, &audio)?;

        let mut words: Vec<Word> = Vec::new();
        for segment in self.state.as_iter() {
            for i in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(i) else { continue };
                let text = token.to_str_lossy()?;
                if text.starts_with("[_") || text.starts_with("<|") {
                    continue;
                }
                let data = token.token_data();
                let (start, end) = (data.t0 as f32 / 100.0, data.t1 as f32 / 100.0);
                match words.last_mut() {
                    Some(last) if !text.starts_with(' ') => {
                        last.text.push_str(&text);
                        last.end = end;
                    }
                    _ => words.push(Word { text: text.trim().into(), start, end }),
                }
            }
        }
        words.retain(|word| !word.text.is_empty());
        Ok(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_joins_its_word() {
        let token = |text: &str| TimedToken { text: text.into(), start: 1.0, end: 2.0 };
        let words = join([",", "Well", ",", "$3.5", "?", " ", "!"].map(token).to_vec());
        let texts: Vec<_> = words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(texts, [",", "Well,", "$3.5?!"]);
    }
}
