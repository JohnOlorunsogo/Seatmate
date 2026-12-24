//! Reads a recording as two aligned 16 kHz tracks. Samples are kept as 16-bit integers: two
//! tracks take 230 MB per hour of meeting instead of 460 MB.

use seatmate_session::{Error, Recording, SAMPLE_RATE, TrackId};

use crate::RATE;

const FACTOR: usize = SAMPLE_RATE as usize / RATE;
/// Taps of the low-pass filter. Odd, so that its delay is a whole number of samples.
const TAPS: usize = 97;

/// Both tracks begin at position 0 of the recording's timeline.
#[derive(Default)]
pub struct Tracks {
    pub mic: Vec<i16>,
    pub system: Vec<i16>,
}

/// Unreadable segments are left out and returned as warnings. The rest is still worth having.
pub fn load(recording: &Recording) -> Result<(Tracks, Vec<String>), Error> {
    let mut tracks = Tracks::default();
    let mut warnings = Vec::new();
    for segment in recording.segments()? {
        let mut reader = match segment.reader() {
            Ok(reader) => reader,
            Err(error) => {
                warnings.push(format!("{}: {error}", segment.path.display()));
                continue;
            }
        };
        let track = match segment.track {
            TrackId::Mic => &mut tracks.mic,
            TrackId::System => &mut tracks.system,
        };
        let start = segment.at as usize / FACTOR;
        track.resize(start.max(track.len()), 0);
        track.truncate(start);

        let mut converter = Converter::new();
        let mut audio = Vec::new();
        while reader.read(&mut audio)? {
            converter.push(&audio, track);
            audio.clear();
        }
        converter.finish(track);
    }
    Ok((tracks, warnings))
}

/// Converts 48 kHz audio to 16 kHz.
pub fn to_16k(audio: &[f32]) -> Vec<i16> {
    let (mut converter, mut out) = (Converter::new(), Vec::new());
    converter.push(audio, &mut out);
    converter.finish(&mut out);
    out
}

struct Converter {
    filter: [f32; TAPS],
    /// Input not yet used up, starting `TAPS / 2` samples before the next output sample.
    input: Vec<f32>,
}

impl Converter {
    fn new() -> Self {
        // Windowed sinc. Passes speech up to about 7 kHz and removes what 16 kHz cannot hold.
        let cutoff = 7_300.0 / f64::from(SAMPLE_RATE);
        let mut filter = [0.0f32; TAPS];
        for (i, tap) in filter.iter_mut().enumerate() {
            let x = i as f64 - (TAPS / 2) as f64;
            let angle = std::f64::consts::TAU * cutoff * x;
            let sinc = if x == 0.0 { 1.0 } else { angle.sin() / angle };
            let turn = std::f64::consts::TAU * i as f64 / (TAPS - 1) as f64;
            let window = 0.42 - 0.5 * turn.cos() + 0.08 * (2.0 * turn).cos();
            *tap = (2.0 * cutoff * sinc * window) as f32;
        }
        Self { filter, input: vec![0.0; TAPS / 2] }
    }

    fn push(&mut self, audio: &[f32], out: &mut Vec<i16>) {
        self.input.extend_from_slice(audio);
        let mut from = 0;
        while let Some(window) = self.input.get(from..from + TAPS) {
            let sum: f32 = window.iter().zip(&self.filter).map(|(a, b)| a * b).sum();
            out.push((sum * 32_767.0).clamp(-32_768.0, 32_767.0) as i16);
            from += FACTOR;
        }
        self.input.drain(..from);
    }

    fn finish(&mut self, out: &mut Vec<i16>) {
        self.push(&[0.0; TAPS / 2], out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: usize, hz: f64, count: usize) -> Vec<f32> {
        let step = std::f64::consts::TAU * hz / rate as f64;
        (0..count).map(|i| (0.5 * (step * i as f64).sin()) as f32).collect()
    }

    #[test]
    fn speech_stays_in_place_and_higher_sound_is_removed() {
        for hz in [150.0, 1000.0, 6000.0] {
            let got = to_16k(&tone(48_000, hz, 48_000));
            assert_eq!(got.len(), 16_000);
            for (a, b) in got.iter().zip(tone(16_000, hz, 16_000)).skip(50).take(15_900) {
                assert!((f32::from(*a) / 32_767.0 - b).abs() < 0.01, "{hz} Hz");
            }
        }
        let loudest =
            to_16k(&tone(48_000, 10_000.0, 48_000))[50..15_950].iter().map(|s| s.abs()).max();
        assert!(loudest < Some(33), "10 kHz would come back as a false 6 kHz tone: {loudest:?}");
    }

    #[test]
    fn working_in_pieces_changes_nothing() {
        let audio = tone(48_000, 700.0, 30_000);
        let (mut converter, mut pieces) = (Converter::new(), Vec::new());
        for part in audio.chunks(777) {
            converter.push(part, &mut pieces);
        }
        converter.finish(&mut pieces);
        assert_eq!(pieces, to_16k(&audio));
    }
}
