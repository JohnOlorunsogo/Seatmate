//! Plays recordings in the window as `seatmate-audio://localhost/<meeting>`: both tracks mixed, as a WAV
//! file made while it is read. Nothing is converted beforehand and no copy is kept.

use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, ensure};
use seatmate_session::{Mixer, Recording, SAMPLE_RATE};
use tauri::http::{Request, Response, StatusCode, header};

use crate::App;

pub const SCHEME: &str = "seatmate-audio";
const HEADER_BYTES: u64 = 44;
/// About ten seconds of sound. The player asks for the next part itself.
const LONGEST_REPLY: u64 = 1 << 20;

/// The recording being played. Kept open, because the player asks for it in many parts.
#[derive(Default)]
pub struct Player(Mutex<Option<(String, Mixer)>>);

impl Player {
    /// Closes the files of a meeting.
    pub fn forget(&self, id: &str) {
        let mut player = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        player.take_if(|(open, _)| open == id);
    }
}

pub fn respond(app: &App, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let id = request.uri().path().trim_start_matches('/');
    let range = request.headers().get(header::RANGE).and_then(|range| range.to_str().ok());
    let reply = Response::builder()
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store");
    let reply = match serve(app, id, range) {
        Ok(Served::Part { range, total, body }) => reply
            .status(StatusCode::PARTIAL_CONTENT)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{total}", range.start, range.end - 1),
            )
            .header(header::CONTENT_LENGTH, body.len())
            .body(body),
        Ok(Served::OutOfRange { total }) => reply
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .body(Vec::new()),
        Err(error) => {
            eprintln!("cannot play {id}: {error:#}");
            reply.status(StatusCode::NOT_FOUND).body(Vec::new())
        }
    };
    // Only fails for invalid headers, and these are all plain numbers.
    reply.unwrap_or_default()
}

enum Served {
    Part { range: Range<u64>, total: u64, body: Vec<u8> },
    OutOfRange { total: u64 },
}

fn serve(app: &App, id: &str, range: Option<&str>) -> anyhow::Result<Served> {
    let mut player = app.player.0.lock().unwrap_or_else(PoisonError::into_inner);
    if player.as_ref().is_none_or(|(open, _)| open != id) {
        // The id only ever selects a known meeting. It is never used as a path.
        let meeting = app.store().meeting(id)?.context("no such meeting")?;
        let recording = Recording::open(&app.recordings().join(meeting.directory))?;
        *player = Some((id.to_owned(), Mixer::open(&recording)?));
    }
    let (_, mixer) = player.as_mut().context("no recording is open")?;
    // A WAV file cannot describe more than 4 GB, which is 12 hours.
    let data_bytes = (mixer.samples() * 2).min(u64::from(u32::MAX) - HEADER_BYTES) & !1;
    ensure!(data_bytes > 0, "the recording is empty");
    let total = HEADER_BYTES + data_bytes;
    let Some(range) = parse_range(range, total) else { return Ok(Served::OutOfRange { total }) };
    let range = range.start..range.end.min(range.start + LONGEST_REPLY);

    let mut body = Vec::with_capacity((range.end - range.start) as usize);
    let header = wav_header(data_bytes as u32);
    if range.start < HEADER_BYTES {
        body.extend(&header[range.start as usize..range.end.min(HEADER_BYTES) as usize]);
    }
    if range.end > HEADER_BYTES {
        let first = range.start.max(HEADER_BYTES) - HEADER_BYTES;
        let last = range.end - HEADER_BYTES;
        // A range may begin or end in the middle of a sample.
        let samples = first / 2..last.div_ceil(2);
        let mut audio = vec![0.0; (samples.end - samples.start) as usize];
        mixer.read(samples.start, &mut audio)?;
        let bytes: Vec<u8> = audio
            .iter()
            .flat_map(|sample| {
                ((sample * 32_767.0).clamp(-32_768.0, 32_767.0) as i16).to_le_bytes()
            })
            .collect();
        let skip = (first % 2) as usize;
        body.extend(&bytes[skip..skip + (last - first) as usize]);
    }
    Ok(Served::Part { range, total, body })
}

/// Understands the one-part forms `bytes=1-2`, `bytes=1-` and `bytes=-2`. Anything else gets the
/// file from the start, which the standard allows.
fn parse_range(range: Option<&str>, total: u64) -> Option<Range<u64>> {
    let all = 0..total;
    let Some((first, last)) = range
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.split_once('-'))
    else {
        return Some(all);
    };
    let range = match (first.trim().parse::<u64>(), last.trim().parse::<u64>()) {
        (Ok(first), Ok(last)) => first..last.saturating_add(1).min(total),
        (Ok(first), Err(_)) if last.trim().is_empty() => first..total,
        (Err(_), Ok(count)) if first.trim().is_empty() => total.saturating_sub(count)..total,
        _ => all,
    };
    (range.start < range.end).then_some(range)
}

fn wav_header(data_bytes: u32) -> [u8; HEADER_BYTES as usize] {
    let mut header = [0; HEADER_BYTES as usize];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&(data_bytes + 36).to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // uncompressed
    header[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    header[32..34].copy_from_slice(&2u16.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    header
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use seatmate_session::{Event, Info, TrackId};
    use seatmate_store::Meeting;

    use super::*;

    const TOTAL: usize = 44 + 2 * 30 * SAMPLE_RATE as usize;

    /// Stands in for the Keychain.
    #[derive(Default)]
    pub struct Memory(Mutex<HashMap<String, String>>);

    impl crate::Keys for Memory {
        fn get(&self, origin: &str) -> anyhow::Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(origin).cloned())
        }

        fn set(&self, origin: &str, secret: Option<&str>) -> anyhow::Result<()> {
            let mut keys = self.0.lock().unwrap();
            match secret {
                Some(secret) => keys.insert(origin.into(), secret.into()),
                None => keys.remove(origin),
            };
            Ok(())
        }
    }

    /// A meeting of 30 seconds with a tone on each side.
    pub fn app(folder: &std::path::Path, trash: crate::Trash) -> App {
        let app = App::open(folder.into(), "none".into(), trash, Box::<Memory>::default()).unwrap();
        let info = Info {
            format: 1,
            id: "a".into(),
            started_unix_ms: 0,
            started_host_ns: 0,
            boot_id: String::new(),
            consent: None,
        };
        let recording = Recording::create(&app.recordings().join("a"), info).unwrap();
        let mut log = recording.event_log().unwrap();
        for (track, hz) in [(TrackId::Mic, 300.0), (TrackId::System, 700.0)] {
            let step = std::f32::consts::TAU * hz / SAMPLE_RATE as f32;
            let tone: Vec<f32> =
                (0..30 * SAMPLE_RATE).map(|i| 0.3 * (step * i as f32).sin()).collect();
            let mut writer = recording.start_segment(&mut log, track, 0, 0, 0).unwrap();
            writer.push(&tone).unwrap();
            writer.finish().unwrap();
        }
        log.append(&Event::Stopped { at: 0, reason: "user".into() }).unwrap();
        app.store()
            .save_meeting(&Meeting {
                id: "a".into(),
                directory: "a".into(),
                title: None,
                attendees: None,
                started_unix_ms: 0,
                duration_ms: 30_000,
                interrupted: false,
                consent: None,
            })
            .unwrap();
        app
    }

    fn ask(app: &App, id: &str, range: &str) -> (u16, String, Vec<u8>) {
        let request = Request::builder()
            .uri(format!("{SCHEME}://localhost/{id}"))
            .header("range", range)
            .body(Vec::new())
            .unwrap();
        let reply = respond(app, &request);
        let range = reply.headers().get("content-range");
        let range = range.map_or("", |range| range.to_str().unwrap()).to_owned();
        (reply.status().as_u16(), range, reply.into_body())
    }

    #[test]
    fn any_byte_range_is_the_same_as_the_whole_file() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| Ok(()));
        let mut whole = Vec::new();
        while whole.len() < TOTAL {
            let (status, range, part) = ask(&app, "a", &format!("bytes={}-", whole.len()));
            let last = whole.len() + part.len() - 1;
            assert_eq!((status, range), (206, format!("bytes {}-{last}/{TOTAL}", whole.len())));
            whole.extend(part);
        }
        assert_eq!(whole.len(), TOTAL);
        assert_eq!(&whole[..4], b"RIFF");
        let samples: Vec<i32> = whole[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|two| i32::from(i16::from_le_bytes(*two)))
            .collect();
        let loudest = samples.iter().map(|sample| sample.abs()).max().unwrap();
        assert!((17_000..22_000).contains(&loudest), "both sides at once: {loudest}");

        for (first, last) in
            [(0, 1), (0, 43), (40, 49), (45, 45), (1001, 5000), (2_000_001, 2_000_004)]
        {
            let (_, _, part) = ask(&app, "a", &format!("bytes={first}-{last}"));
            assert_eq!(part.len(), last - first + 1);
            // Decoding from another place may differ by a hair, so compare the loudness.
            let from = (first + 1).max(44).next_multiple_of(2);
            for at in (from..last).step_by(2) {
                let got = i16::from_le_bytes([part[at - first], part[at - first + 1]]);
                let expected = samples[(at - 44) / 2];
                assert!((i32::from(got) - expected).abs() < 100, "byte {at}");
            }
        }
        let (_, range, _) = ask(&app, "a", "bytes=-10");
        assert_eq!(range, format!("bytes {}-{}/{TOTAL}", TOTAL - 10, TOTAL - 1));
    }

    #[test]
    fn wrong_requests_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let app = app(folder.path(), |_| Ok(()));
        assert_eq!(ask(&app, "a", &format!("bytes={TOTAL}-")).0, 416);
        assert_eq!(ask(&app, "a", "bytes=9-3").0, 416);
        assert_eq!(ask(&app, "a", "nonsense").0, 206);
        for id in ["b", "", "../recordings/a", "%2e%2e/a"] {
            assert_eq!(ask(&app, id, "bytes=0-1").0, 404, "{id}");
        }
    }
}
