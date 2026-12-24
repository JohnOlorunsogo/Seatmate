//! Places audio from one device on the recording's shared timeline.
//!
//! Every device has its own clock, a few parts per million off the computer's. Over a long
//! meeting that would pull the two tracks apart, so the audio is resampled very slightly to
//! follow the timestamps. Larger jumps mean audio is missing and are left as gaps.

use std::ops::ControlFlow;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use seatmate_session::SAMPLE_RATE;

const RATE: f64 = SAMPLE_RATE as f64;
/// Input frames resampled at a time.
const CHUNK: usize = 480;
/// A jump beyond this is missing audio, not drift. One skipped macOS audio cycle is 10.7 ms.
const JUMP: f64 = RATE * 0.005;
/// Drift is corrected over about this long, which keeps the pitch change inaudible.
const SETTLE_SECONDS: f64 = 2.0;
const MAX_CORRECTION: f64 = 0.002;

#[derive(Debug, PartialEq)]
pub struct Chunk {
    /// Position of the first sample on the timeline.
    pub at: u64,
    pub samples: Vec<f32>,
}

pub struct Aligner {
    resampler: Async<f32>,
    base_ratio: f64,
    /// Input waiting for a full chunk.
    input: Vec<f32>,
    stream: Option<Stream>,
}

/// A stretch of input without jumps.
struct Stream {
    start: u64,
    /// Where the input resampled so far ends on the timeline.
    consumed_to: f64,
    /// How much shorter the resampler's first output is than its input, in output samples.
    held_back: Option<f64>,
    /// Resampler output so far, counting the filter delay at the beginning.
    produced: u64,
    /// The filter delay in output samples. The resampler's own figure moves with the ratio.
    delay: u64,
    /// Smoothed distance between the timestamps and our own count, in output samples.
    error: f64,
}

impl Aligner {
    pub fn new(sample_rate: u32) -> anyhow::Result<Self> {
        let base_ratio = RATE / f64::from(sample_rate);
        let parameters = SincInterpolationParameters {
            sinc_len: 64,
            f_cutoff: None,
            oversampling_factor: 128,
            interpolation: SincInterpolationType::Linear,
            window: WindowFunction::BlackmanHarris2,
        };
        let resampler = Async::new_sinc(
            base_ratio,
            1.0 + 2.0 * MAX_CORRECTION,
            &parameters,
            CHUNK,
            1,
            FixedAsync::Input,
        )?;
        Ok(Self { resampler, base_ratio, input: Vec::with_capacity(CHUNK * 4), stream: None })
    }

    /// Adds a block whose first frame was heard at `position` on the timeline.
    pub fn push(
        &mut self,
        position: f64,
        block: &[f32],
        out: &mut Vec<Chunk>,
    ) -> anyhow::Result<()> {
        let error = self.stream.as_ref().map(|stream| position - self.input_end(stream));
        match (&mut self.stream, error) {
            (Some(stream), Some(error)) if error.abs() < JUMP => {
                stream.error += (error - stream.error) * 0.02;
            }
            _ => {
                self.flush(out)?;
                let start = position.round().max(0.0) as u64;
                // The reported delay is one sample more than the measured one.
                let delay = self.resampler.output_delay().saturating_sub(1) as u64;
                let consumed_to = start as f64;
                self.stream = Some(Stream {
                    start,
                    consumed_to,
                    held_back: None,
                    produced: 0,
                    delay,
                    error: 0.0,
                });
            }
        }
        self.input.extend_from_slice(block);
        while self.input.len() >= CHUNK {
            let _ = self.resample(CHUNK, u64::MAX, out)?;
        }
        Ok(())
    }

    /// Emits everything held back. The next block starts a new stretch.
    pub fn flush(&mut self, out: &mut Vec<Chunk>) -> anyhow::Result<()> {
        if let Some(stream) = &self.stream {
            let end = self.input_end(stream).round() as u64;
            while self.resample(self.input.len().min(CHUNK), end, out)?.is_continue() {}
        }
        self.stream = None;
        self.input.clear();
        self.resampler.reset();
        Ok(())
    }

    /// Timeline position just after the last input frame received.
    fn input_end(&self, stream: &Stream) -> f64 {
        stream.consumed_to + self.input.len() as f64 * self.base_ratio
    }

    /// Resamples one chunk, the first `frames` of it real input and the rest silence, and emits
    /// the result up to `end`. Breaks once `end` is reached.
    fn resample(
        &mut self,
        frames: usize,
        end: u64,
        out: &mut Vec<Chunk>,
    ) -> anyhow::Result<ControlFlow<()>> {
        let Some(stream) = &mut self.stream else { return Ok(ControlFlow::Break(())) };
        let correction =
            (stream.error / (RATE * SETTLE_SECONDS)).clamp(-MAX_CORRECTION, MAX_CORRECTION);
        self.resampler.set_resample_ratio_relative(1.0 + correction, false)?;

        let mut chunk = [0.0; CHUNK];
        chunk[..frames].copy_from_slice(&self.input[..frames]);
        self.input.drain(..frames);
        let output = self.resampler.process(&InterleavedSlice::new(&chunk, 1, CHUNK)?, None)?;
        let output = output.take_data();

        stream.consumed_to += frames as f64 * self.base_ratio * (1.0 + correction);
        let delay = stream.delay;
        // The first `delay` samples only fill the filter and hold no audio.
        let skip = delay.saturating_sub(stream.produced).min(output.len() as u64);
        let at = stream.start + (stream.produced + skip).saturating_sub(delay);
        stream.produced += output.len() as u64;
        // The resampler rounds the ratio, which adds up to milliseconds over an hour. Go by what
        // it really produced, so that the drift correction covers that too.
        let produced_to = (stream.start + stream.produced) as f64;
        let held_back = *stream.held_back.get_or_insert(stream.consumed_to - produced_to);
        stream.consumed_to = produced_to + held_back;
        let take = (output.len() as u64 - skip).min(end.saturating_sub(at));
        if take > 0 {
            let samples = output[skip as usize..(skip + take) as usize].to_vec();
            out.push(Chunk { at, samples });
        }
        Ok(if at + take >= end { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
    }
}

#[cfg(test)]
mod tests {
    use seatmate_capture::fake::signal;

    use super::*;

    /// Records `seconds` from a device, then returns the joined output and its start.
    fn run(rate: u32, ppm: f64, seconds: f64) -> (u64, Vec<f32>) {
        let mut aligner = Aligner::new(rate).unwrap();
        let true_rate = f64::from(rate) * (1.0 + ppm / 1e6);
        let offset = 0.5; // the device starts half a second into the recording
        let time = |frame: usize| offset + frame as f64 / true_rate;
        let (mut out, block) = (Vec::new(), 512);
        for first in (0..(seconds * true_rate) as usize).step_by(block) {
            let samples: Vec<_> =
                (first..first + block).map(|i| signal((time(i) * 1e9) as u64)).collect();
            aligner.push(time(first) * RATE, &samples, &mut out).unwrap();
        }
        aligner.flush(&mut out).unwrap();
        let start = out[0].at;
        let mut joined = Vec::new();
        for chunk in out {
            assert_eq!(chunk.at, start + joined.len() as u64, "steady audio must not have gaps");
            joined.extend(chunk.samples);
        }
        (start, joined)
    }

    /// Largest difference from the ideal signal, away from the jumps in pitch and the very end.
    fn worst_error(start: u64, audio: &[f32], from: f64) -> f32 {
        audio[..audio.len() - 480]
            .iter()
            .enumerate()
            .map(|(i, sample)| ((start + i as u64) as f64 / RATE, sample))
            .filter(|(time, _)| *time > from && (0.05..0.95).contains(&time.fract()))
            .map(|(time, sample)| (sample - signal((time * 1e9) as u64)).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn exact_devices_come_through_in_place() {
        for rate in [16_000, 24_000, 44_100, 48_000, 96_000] {
            let (start, audio) = run(rate, 0.0, 6.0);
            assert_eq!(start, 24_000);
            assert!((audio.len() as f64 - 6.0 * RATE).abs() < 1600.0, "{rate}: {}", audio.len());
            let error = worst_error(start, &audio, 0.6);
            // The steepest sweep moves by 0.1 per sample, so this is within one sample.
            assert!(error < 0.1, "{rate} Hz: off by {error}");
        }
    }

    #[test]
    fn drifting_devices_stay_on_the_timeline() {
        for ppm in [-200.0, -50.0, 50.0, 200.0] {
            let (_, audio) = run(48_000, ppm, 120.0);
            let expected = 120.0 * RATE;
            let off_ms = (audio.len() as f64 - expected).abs() / 48.0;
            assert!(off_ms < 12.0, "{ppm} ppm: {off_ms} ms off");
        }
    }

    #[test]
    fn a_jump_becomes_a_gap_and_later_audio_is_in_place() {
        let mut aligner = Aligner::new(48_000).unwrap();
        let mut out = Vec::new();
        let block = |second: f64| -> Vec<f32> {
            (0..480).map(|i| signal(((second + f64::from(i) / RATE) * 1e9) as u64)).collect()
        };
        for i in 0..100 {
            aligner.push(f64::from(i) * 480.0, &block(f64::from(i) / 100.0), &mut out).unwrap();
        }
        for i in 103..200 {
            aligner.push(f64::from(i) * 480.0, &block(f64::from(i) / 100.0), &mut out).unwrap();
        }
        aligner.flush(&mut out).unwrap();
        let before: u64 =
            out.iter().filter(|c| c.at < 48_000).map(|c| c.samples.len() as u64).sum();
        assert_eq!(before, 48_000, "audio up to the jump is complete");
        assert!(out.iter().any(|chunk| chunk.at == 103 * 480));
        assert_eq!(out.last().map(|c| c.at + c.samples.len() as u64), Some(200 * 480));
    }
}
