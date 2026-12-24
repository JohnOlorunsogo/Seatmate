//! Makes a finished recording from raw audio, for trying out transcription.
//!
//! `make_recording <new folder> <mic> <system>`, both 48 kHz mono 32-bit float without a header.

use std::path::Path;

use seatmate_session::{Event, Info, Recording, TrackId};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [folder, mic, system] = args.as_slice() else {
        return Err("usage: make_recording <new folder> <mic> <system>".into());
    };
    let folder = Path::new(folder);
    let id = folder.file_name().ok_or("no folder name")?.to_string_lossy().into_owned();
    let started_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let info = Info {
        format: 1,
        id,
        started_unix_ms,
        started_host_ns: 0,
        boot_id: String::new(),
        consent: None,
    };
    let recording = Recording::create(folder, info)?;
    let mut log = recording.event_log()?;
    let mut end = 0;
    for (track, file) in [(TrackId::Mic, mic), (TrackId::System, system)] {
        let bytes = std::fs::read(file)?;
        let (samples, _) = bytes.as_chunks::<4>();
        let samples: Vec<f32> = samples.iter().map(|four| f32::from_le_bytes(*four)).collect();
        let mut writer = recording.start_segment(&mut log, track, 0, 0, started_unix_ms)?;
        writer.push(&samples)?;
        writer.finish()?;
        end = end.max(samples.len() as u64);
    }
    log.append(&Event::Stopped { at: end, reason: "user".into() })?;
    Ok(())
}
