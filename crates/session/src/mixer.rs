use crate::{Error, Recording, SegmentReader};

/// Both tracks of a finished recording as one, for playback. Reads from any position.
pub struct Mixer {
    parts: Vec<Part>,
}

struct Part {
    /// Place on the timeline.
    at: u64,
    end: u64,
    reader: SegmentReader,
}

impl Mixer {
    /// Leaves out segments that cannot be read.
    pub fn open(recording: &Recording) -> Result<Self, Error> {
        let segments = recording.segments()?;
        let mut parts = Vec::new();
        for (i, segment) in segments.iter().enumerate() {
            let Ok(reader) = segment.reader() else { continue };
            // A track continues in its next segment, even if this one runs longer.
            let next = segments[i + 1..].iter().find(|next| next.track == segment.track);
            let end = segment.at + reader.samples();
            let end = next.map_or(end, |next| end.min(next.at));
            parts.push(Part { at: segment.at, end, reader });
        }
        Ok(Self { parts })
    }

    /// Length in samples.
    pub fn samples(&self) -> u64 {
        self.parts.iter().map(|part| part.end).max().unwrap_or(0)
    }

    /// Fills `out` with the audio from `start` on, and silence where there is none.
    pub fn read(&mut self, start: u64, out: &mut [f32]) -> Result<(), Error> {
        out.fill(0.0);
        for part in &mut self.parts {
            let from = start.max(part.at);
            let to = (start + out.len() as u64).min(part.end);
            if from >= to {
                continue;
            }
            let begin = part.at + part.reader.seek(from - part.at)?;
            let mut audio = Vec::new();
            while begin + (audio.len() as u64) < to && part.reader.read(&mut audio)? {}
            let heard = audio.iter().skip((from - begin) as usize);
            let place = &mut out[(from - start) as usize..(to - start) as usize];
            for (mixed, sample) in place.iter_mut().zip(heard) {
                *mixed += sample;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Info, TrackId};

    const SECOND: usize = 48_000;

    fn tone(hz: f32, count: usize) -> Vec<f32> {
        let step = std::f32::consts::TAU * hz / SECOND as f32;
        (0..count).map(|i| 0.3 * (step * i as f32).sin()).collect()
    }

    #[test]
    fn any_part_of_a_recording_sounds_as_it_does_in_sequence() {
        let folder = tempfile::tempdir().unwrap();
        let info = Info {
            format: 1,
            id: "a".into(),
            started_unix_ms: 0,
            started_host_ns: 0,
            boot_id: String::new(),
            consent: None,
        };
        let recording = Recording::create(&folder.path().join("a"), info).unwrap();
        let mut log = recording.event_log().unwrap();
        // The second microphone segment takes over while the first is still going.
        let parts = [
            (TrackId::Mic, 0, tone(300.0, 7 * SECOND + 777)),
            (TrackId::Mic, 5 * SECOND, tone(500.0, 4 * SECOND)),
            (TrackId::System, 3 * SECOND + 11, tone(800.0, 3 * SECOND)),
        ];
        let mut expected = vec![0.0; 9 * SECOND];
        for (i, (track, at, audio)) in parts.iter().enumerate() {
            let mut writer = recording.start_segment(&mut log, *track, *at as u64, 0, 0).unwrap();
            writer.push(audio).unwrap();
            writer.finish().unwrap();

            let segment =
                recording.segments().unwrap().into_iter().find(|s| s.at == *at as u64).unwrap();
            let (mut reader, mut decoded) = (segment.reader().unwrap(), Vec::new());
            while reader.read(&mut decoded).unwrap() {}
            let end = if i == 0 { 5 * SECOND } else { at + decoded.len() };
            for (sum, sample) in expected[*at..end].iter_mut().zip(decoded) {
                *sum += sample;
            }
        }

        let mut mixer = Mixer::open(&recording).unwrap();
        assert_eq!(mixer.samples(), 9 * SECOND as u64);
        for (start, count) in [
            (0, 9 * SECOND),
            (0, 100),
            (SECOND - 1, 3),
            (3 * SECOND, 2 * SECOND + 5),
            (5 * SECOND - 700, 1400),
            (6 * SECOND + 1, 12_345),
            (9 * SECOND - 10, 10),
        ] {
            let mut got = vec![9.0; count];
            mixer.read(start as u64, &mut got).unwrap();
            for (i, (a, b)) in got.iter().zip(&expected[start..]).enumerate() {
                assert!((a - b).abs() < 0.003, "from {start}, sample {i}: {a} instead of {b}");
            }
        }
        let mut past_the_end = [1.0; 4];
        mixer.read(9 * SECOND as u64 + 5, &mut past_the_end).unwrap();
        assert_eq!(past_the_end, [0.0; 4]);
    }
}
