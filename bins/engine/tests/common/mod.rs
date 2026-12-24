//! Recordings with pretend voices, and an engine with a pretend speech model.
#![allow(dead_code)]

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use seatmate_session::{Event, Info, Recording, SAMPLE_RATE, TrackId};
use seatmate_store::Store;

pub const RATE: f64 = SAMPLE_RATE as f64;

/// A voice that changes between vowels, saying something for `seconds`. It has some breath
/// noise, because an echo canceller cannot learn a room from a perfectly regular sound.
pub fn voice(pitch: f64, seconds: f64) -> Vec<f32> {
    const VOWELS: [[f64; 3]; 4] = [
        [730.0, 1090.0, 2440.0],
        [270.0, 2290.0, 3010.0],
        [570.0, 840.0, 2410.0],
        [530.0, 1840.0, 2480.0],
    ];
    let mut phase = 0.0;
    let mut seed = pitch as u32;
    (0..(seconds * RATE) as usize)
        .map(|i| {
            let time = i as f64 / RATE;
            let hz =
                pitch * (1.0 + 0.15 * (TAU * 0.7 * time).sin() + 0.05 * (TAU * 2.3 * time).sin());
            phase += TAU * hz / RATE;
            let syllable = time * 4.0;
            let [from, to] = [0, 1].map(|next| VOWELS[(syllable as usize * 3 + next) % 4]);
            let blend = (syllable.fract() * 3.0 - 2.0).max(0.0);
            let sum: f64 = (1..(4000.0 / hz) as usize)
                .map(|harmonic| {
                    let f = harmonic as f64 * hz;
                    let gain: f64 = (0..3)
                        .map(|k| {
                            let centre = from[k] + (to[k] - from[k]) * blend;
                            (-((f - centre) / 110.0).powi(2)).exp() / (k + 1) as f64
                        })
                        .sum();
                    (gain + 0.02) * (phase * harmonic as f64).sin()
                })
                .sum();
            let loudness = (syllable.fract() * std::f64::consts::PI).sin().max(0.0).sqrt();
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let breath = f64::from(seed >> 16) / 65_536.0 - 0.5;
            (0.12 * (sum + 0.5 * breath) * loudness) as f32
        })
        .collect()
}

/// A finished recording in which the two sides take turns: 2 s of talk, then 2 s of silence.
pub fn record(data_dir: &Path, id: &str, turns: usize) {
    let side = |first: usize, pitch: f64| -> Vec<f32> {
        (0..turns)
            .flat_map(|turn| {
                let mut talk = voice(pitch + turn as f64, 2.0);
                if turn % 2 != first {
                    talk.fill(0.0);
                }
                talk.resize(2 * talk.len(), 0.0);
                talk
            })
            .collect()
    };
    record_tracks(data_dir, id, &side(0, 120.0), &side(1, 200.0));
}

pub fn record_tracks(data_dir: &Path, id: &str, mic: &[f32], system: &[f32]) {
    let folder = data_dir.join("recordings").join(id);
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    let info = Info {
        format: 1,
        id: id.into(),
        started_unix_ms: 1,
        started_host_ns: 0,
        boot_id: String::new(),
        consent: Some("everyone".into()),
    };
    let recording = Recording::create(&folder, info).unwrap();
    let mut log = recording.event_log().unwrap();
    for (track, audio) in [(TrackId::Mic, mic), (TrackId::System, system)] {
        let mut writer = recording.start_segment(&mut log, track, 0, 0, 1).unwrap();
        writer.push(audio).unwrap();
        writer.finish().unwrap();
    }
    log.append(&Event::Stopped { at: 0, reason: "user".into() }).unwrap();
}

/// Builds the engine first, because Cargo does not when only these tests are run.
pub fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let built = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "-p", "seatmate-engine", "--example", "fake_engine"])
            .status()
            .unwrap();
        assert!(built.success());
        let test = std::env::current_exe().unwrap();
        test.parent().unwrap().with_file_name("examples/fake_engine")
    })
}

pub fn engine(data_dir: &Path, settings: &[(&str, &str)]) -> Child {
    Command::new(program())
        .env("SEATMATE_DATA_DIR", data_dir)
        .envs(settings.iter().copied())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

pub fn finish(data_dir: &Path, settings: &[(&str, &str)]) {
    assert!(engine(data_dir, settings).wait().unwrap().success());
}

pub fn open(data_dir: &Path) -> Store {
    Store::open(&data_dir.join("seatmate.db")).unwrap()
}
