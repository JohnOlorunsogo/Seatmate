//! Runs the engine as a real process and breaks it.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use seatmate_session::{Event, Info, Recording, SAMPLE_RATE, TrackId};
use seatmate_store::{Job, JobState, Speaker, Store, Utterance};

const RATE: f64 = SAMPLE_RATE as f64;

/// A voice that changes between vowels, saying something for `seconds`. It has some breath
/// noise, because an echo canceller cannot learn a room from a perfectly regular sound.
fn voice(pitch: f64, seconds: f64) -> Vec<f32> {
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
fn record(data_dir: &Path, id: &str, turns: usize) {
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

fn record_tracks(data_dir: &Path, id: &str, mic: &[f32], system: &[f32]) {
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
fn program() -> &'static Path {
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

fn engine(data_dir: &Path, settings: &[(&str, &str)]) -> Child {
    Command::new(program())
        .env("SEATMATE_DATA_DIR", data_dir)
        .envs(settings.iter().copied())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn finish(data_dir: &Path, settings: &[(&str, &str)]) {
    assert!(engine(data_dir, settings).wait().unwrap().success());
}

fn open(data_dir: &Path) -> Store {
    Store::open(&data_dir.join("seatmate.db")).unwrap()
}

fn said(data_dir: &Path, id: &str) -> Vec<Utterance> {
    open(data_dir).transcript(id).unwrap().expect("no transcript").utterances
}

fn job(data_dir: &Path, id: &str) -> Job {
    open(data_dir).jobs().unwrap().into_iter().find(|job| job.meeting_id == id).unwrap()
}

#[test]
fn both_sides_are_transcribed_in_turn() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 6);
    finish(folder.path(), &[]);
    let said = said(folder.path(), "a");
    let speakers: Vec<_> = said.iter().map(|one| one.speaker).collect();
    assert_eq!(speakers, [Speaker::Me, Speaker::Others].repeat(3));
    for (turn, one) in said.iter().enumerate() {
        let expected = turn as i64 * 4000;
        assert!((expected - 400..expected + 700).contains(&one.start_ms), "{turn}: {one:?}");
    }
    assert_eq!(job(folder.path(), "a").state, JobState::Done);
}

#[test]
fn what_the_loudspeakers_play_is_not_credited_to_the_user() {
    // The others talk nearly all the time. The user hears them through loudspeakers, 50 ms late
    // and with a reflection off the wall, and speaks twice: in a pause and at the same time.
    let others: Vec<f32> = [voice(200.0, 9.0), vec![0.0; 144_000], voice(190.0, 9.0)].concat();
    let mut mic = vec![0.0; others.len()];
    for (at, sample) in mic.iter_mut().enumerate() {
        let played = |late: usize| at.checked_sub(late).map_or(0.0, |at| others[at]);
        *sample = 0.4 * played(2400) + 0.15 * played(3700);
    }
    for start in [9.5, 17.0] {
        let start = (start * RATE) as usize;
        for (to, from) in mic[start..].iter_mut().zip(voice(115.0, 1.5)) {
            *to += from;
        }
    }
    let folder = tempfile::tempdir().unwrap();
    record_tracks(folder.path(), "a", &mic, &others);
    finish(folder.path(), &[]);
    let said = said(folder.path(), "a");
    let me: Vec<_> = said.iter().filter(|one| one.speaker == Speaker::Me).collect();
    let starts: Vec<_> = me.iter().map(|one| one.start_ms / 1000).collect();
    assert_eq!(me.len(), 2, "{starts:?}");
    assert!((9..=10).contains(&starts[0]) && (16..=18).contains(&starts[1]), "{starts:?}");
}

#[test]
fn killing_the_engine_at_any_moment_changes_nothing() {
    let slow = [("FAKE_PIECE_MS", "40")];
    let clean = tempfile::tempdir().unwrap();
    record(clean.path(), "a", 8);
    // Building it must not count as running time.
    program();
    let begun = Instant::now();
    finish(clean.path(), &slow);
    let usual = begun.elapsed();

    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 8);
    let mut kills = 0;
    for round in 0.. {
        assert!(round < 60, "it never finishes");
        let mut engine = engine(folder.path(), &slow);
        // Spread over the whole run, to hit loading, listening, transcribing and saving.
        std::thread::sleep(usual * (5 + round * 37 % 100) / 100);
        if engine.try_wait().unwrap().is_none() {
            engine.kill().unwrap();
            kills += 1;
        }
        engine.wait().unwrap();
        let store = open(folder.path());
        if let Some(job) = store.jobs().unwrap().first() {
            match job.state {
                JobState::Done if kills >= 10 => break,
                // Go again, until there were enough kills. Three without any progress count as
                // a job that crashes the engine.
                JobState::Done | JobState::Failed => store.enqueue("a", "fake", true).unwrap(),
                _ => {}
            }
        }
    }
    assert_eq!(said(folder.path(), "a"), said(clean.path(), "a"));
}

#[test]
fn deleting_a_meeting_during_its_transcription_harms_no_other() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 8);
    // The next meeting, waiting outside until the first is deleted.
    let later = tempfile::tempdir().unwrap();
    record(later.path(), "b", 4);
    finish(later.path(), &[]);

    let mut engine = engine(folder.path(), &[("FAKE_PIECE_MS", "300")]);
    let store = open(folder.path());
    while store.jobs().unwrap().first().is_none_or(|job| job.pieces_done < 2) {
        assert!(engine.try_wait().unwrap().is_none(), "too fast to delete anything");
        std::thread::sleep(Duration::from_millis(10));
    }
    let recordings = folder.path().join("recordings");
    std::fs::rename(recordings.join("a"), later.path().join("trash")).unwrap();
    store.delete("a").unwrap();
    std::fs::rename(later.path().join("recordings/b"), recordings.join("b")).unwrap();

    assert!(engine.wait().unwrap().success(), "the engine must carry on");
    let left: Vec<_> = store.meetings().unwrap().into_iter().map(|meeting| meeting.id).collect();
    assert_eq!(left, ["b"]);
    assert_eq!(store.jobs().unwrap().len(), 1);
    assert_eq!(said(folder.path(), "b"), said(later.path(), "b"));
}

#[test]
fn finished_pieces_are_not_done_twice() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 10);
    let log = folder.path().join("log");
    let slow = [("FAKE_PIECE_MS", "200"), ("FAKE_LOG", log.to_str().unwrap())];
    let mut first = engine(folder.path(), &slow);
    let store = open(folder.path());
    while store.jobs().unwrap().first().is_none_or(|job| job.pieces_done < 4) {
        std::thread::sleep(Duration::from_millis(10));
    }
    first.kill().unwrap();
    first.wait().unwrap();
    finish(folder.path(), &slow);
    // Only the piece that was being saved may appear twice.
    let worked_on = std::fs::read_to_string(log).unwrap().lines().count();
    assert!((10..=11).contains(&worked_on), "{worked_on} pieces instead of 10");
}

#[test]
fn a_recording_that_crashes_the_engine_does_not_block_the_others() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "good", 4);
    record(folder.path(), "bad", 4);
    // One turn that is longer than all others.
    let long = Recording::open(&folder.path().join("recordings/bad")).unwrap();
    let mut log = long.event_log().unwrap();
    let mut writer =
        long.start_segment(&mut log, TrackId::Mic, 22 * u64::from(SAMPLE_RATE), 0, 1).unwrap();
    writer.push(&voice(130.0, 6.0)).unwrap();
    writer.finish().unwrap();
    log.append(&Event::Stopped { at: 0, reason: "user".into() }).unwrap();

    let crash = [("FAKE_CRASH_LONGER_THAN", "64000")];
    let mut crashes = 0;
    while !engine(folder.path(), &crash).wait().unwrap().success() {
        crashes += 1;
        assert!(crashes < 10, "it never gives up");
    }
    assert_eq!(crashes, 3);
    assert_eq!(job(folder.path(), "good").state, JobState::Done);
    let bad = job(folder.path(), "bad");
    assert_eq!(bad.state, JobState::Failed);
    assert!(bad.error.unwrap().contains("crashed"));

    // After an update that fixes the crash, the user can try again.
    open(folder.path()).enqueue("bad", "fake", true).unwrap();
    finish(folder.path(), &[]);
    assert_eq!(said(folder.path(), "bad").len(), 5);
}

#[test]
fn a_recording_in_progress_is_left_alone_and_a_second_engine_refuses() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 6);
    let live = folder.path().join("recordings/live");
    let info = Info {
        format: 1,
        id: "live".into(),
        started_unix_ms: 2,
        started_host_ns: 0,
        boot_id: String::new(),
        consent: None,
    };
    let recording = Recording::create(&live, info).unwrap();
    let mut log = recording.event_log().unwrap();
    let mut writer = recording.start_segment(&mut log, TrackId::Mic, 0, 0, 1).unwrap();
    writer.push(&voice(120.0, 2.0)).unwrap();

    let mut first = engine(folder.path(), &[("FAKE_PIECE_MS", "300")]);
    let store = open(folder.path());
    while store.jobs().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!engine(folder.path(), &[]).wait().unwrap().success(), "two engines at once");
    assert!(first.wait().unwrap().success());
    let meetings = open(folder.path()).meetings().unwrap();
    assert_eq!(meetings.iter().map(|one| one.id.as_str()).collect::<Vec<_>>(), ["a"]);

    writer.finish().unwrap();
    log.append(&Event::Stopped { at: 0, reason: "user".into() }).unwrap();
    finish(folder.path(), &[]);
    assert_eq!(said(folder.path(), "live").len(), 1);
}

#[test]
fn an_engine_whose_app_died_finishes_its_work_and_quits() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "a", 6);
    let mut app = Command::new("/bin/sh")
        .args(["-c", "FAKE_PARENT=$$ \"$0\" & wait"])
        .arg(program())
        .env("SEATMATE_DATA_DIR", folder.path())
        .env("FAKE_PIECE_MS", "200")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let store = open(folder.path());
    while !store.jobs().unwrap().iter().any(|job| job.pieces_done > 0) {
        std::thread::sleep(Duration::from_millis(10));
    }
    app.kill().unwrap();
    app.wait().unwrap();
    let begun = Instant::now();
    // It succeeds only once the first engine has quit and let go of the lock.
    while !engine(folder.path(), &[]).wait().unwrap().success() {
        assert!(begun.elapsed() < Duration::from_secs(20), "it never quits");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(said(folder.path(), "a").len(), 6);
    assert_eq!(job(folder.path(), "a").state, JobState::Done);
}

#[test]
fn a_damaged_recording_is_skipped_and_the_audio_stays() {
    let folder = tempfile::tempdir().unwrap();
    record(folder.path(), "good", 4);
    record(folder.path(), "bad", 4);
    let details = folder.path().join("recordings/bad/session.json");
    std::fs::write(&details, "{").unwrap();
    finish(folder.path(), &[]);
    assert_eq!(said(folder.path(), "good").len(), 4);
    assert!(folder.path().join("recordings/bad/mic-0001.opus").exists());
}
