//! Kills the real recorder process, and fills a real (small) disk, while it records.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use common::{Folder, RATE, decode, events, logged_gaps, only_recording, worst_offset};
use seatmate_capture::host_now_ns;
use seatmate_proto::{Command as Ask, Request, Response, Status, VERSION};
use seatmate_session::{Event, Recording, TrackId, repair};

struct Recorder {
    process: Child,
    data: PathBuf,
}

impl Recorder {
    fn launch(data: &Path) -> Self {
        Self::launch_with(data, 0, 0)
    }

    fn launch_with(data: &Path, warn_below: u64, stop_below: u64) -> Self {
        let _ = std::fs::remove_file(data.join("run/recorder.sock"));
        let process = Command::new(program())
            .env("SEATMATE_DATA_DIR", data)
            .env("WARN_BELOW", warn_below.to_string())
            .env("STOP_BELOW", stop_below.to_string())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let recorder = Self { process, data: data.into() };
        wait_for("the socket", || recorder.connect(Ask::Status).is_ok());
        recorder
    }

    fn connect(&self, command: Ask) -> std::io::Result<BufReader<UnixStream>> {
        let mut stream = UnixStream::connect(self.data.join("run/recorder.sock"))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        let request = serde_json::to_string(&Request { version: VERSION, command })?;
        writeln!(stream, "{request}")?;
        Ok(BufReader::new(stream))
    }

    fn ask(&self, command: Ask) -> Result<Status, String> {
        let mut line = String::new();
        self.connect(command).unwrap().read_line(&mut line).unwrap();
        match serde_json::from_str(&line).unwrap() {
            Response::Ok { status } => Ok(status),
            Response::Error { message } => Err(message),
        }
    }

    fn start(&self) {
        self.ask(Ask::Start { consent: Some("everyone".into()) }).unwrap();
    }

    fn status(&self) -> Status {
        self.ask(Ask::Status).unwrap()
    }

    fn signal(&mut self, signal: i32) {
        // SAFETY: the process is our own child and has not been waited for.
        unsafe { libc::kill(self.process.id() as i32, signal) };
        self.process.wait().unwrap();
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Builds the recorder once. Cargo does not do it when only this test file is run.
fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let built = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "-p", "seatmate-recorder", "--example", "fake_recorder"])
            .status()
            .unwrap();
        assert!(built.success());
        let test = std::env::current_exe().unwrap();
        test.parent().unwrap().with_file_name("examples/fake_recorder")
    })
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(20), "waited too long for {what}");
        sleep(0.05);
    }
}

fn sleep(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds));
}

/// Checks that every segment of every track is in its true place.
fn check_placement(recording: &Recording) {
    let origin = recording.info.started_host_ns;
    for track in TrackId::ALL {
        let gaps = logged_gaps(recording, track);
        for segment in decode(recording, track) {
            if segment.audio.len() as u64 > 3 * RATE {
                assert!(worst_offset(&segment, origin, &gaps, &[], 1) < 1.0);
            }
        }
    }
}

fn stop_reason(recording: &Recording) -> Option<String> {
    events(recording).into_iter().find_map(|event| match event {
        Event::Stopped { reason, .. } => Some(reason),
        _ => None,
    })
}

#[test]
fn a_killed_recorder_loses_at_most_two_seconds_and_carries_on() {
    let folder = Folder::new();
    let mut recorder = Recorder::launch(&folder.0);
    recorder.start();
    let mut kills = Vec::new();
    for seconds in [5.3, 6.1, 4.77] {
        sleep(seconds);
        recorder.signal(libc::SIGKILL);
        kills.push(host_now_ns());
        sleep(0.3);
        recorder = Recorder::launch(&folder.0);
        assert!(recorder.status().recording.is_some(), "the recording did not continue");
    }
    sleep(5.0);
    recorder.ask(Ask::Stop).unwrap();

    let recording = only_recording(&folder.0);
    check_placement(&recording);
    for track in TrackId::ALL {
        let segments = decode(&recording, track);
        assert_eq!(segments.len(), 4);
        let gaps = logged_gaps(&recording, track);
        assert_eq!(gaps.len(), 3, "every restart is on record");
        for (segment, killed_ns) in segments.iter().zip(&kills) {
            let killed = (killed_ns - recording.info.started_host_ns) * 48 / 1_000_000;
            let lost = (killed - segment.end()) as f64 / RATE as f64;
            println!("{} lost {lost:.2} s", track.name());
            assert!((0.0..=2.0).contains(&lost), "lost {lost} s");
        }
    }
    assert_eq!(stop_reason(&recording).as_deref(), Some("user"));
}

#[test]
fn clients_that_die_do_not_disturb_the_recording() {
    let folder = Folder::new();
    let recorder = Recorder::launch(&folder.0);
    recorder.start();
    for _ in 0..20 {
        // Like an app that is force-quit while it shows the live level.
        let mut client = recorder.connect(Ask::Subscribe).unwrap();
        client.read_line(&mut String::new()).unwrap();
        drop(client);
        sleep(0.2);
    }
    let stopped = recorder.ask(Ask::Stop).unwrap().recording.unwrap();
    assert!(stopped.tracks.iter().all(|track| track.gaps == 0 && track.seconds > 3.5));
    check_placement(&only_recording(&folder.0));
}

#[test]
fn a_sound_check_hears_both_sources_and_saves_nothing() {
    let folder = Folder::new();
    let recorder = Recorder::launch(&folder.0);
    let heard = |line: std::io::Result<String>| {
        let reply = serde_json::from_str(&line.unwrap()).unwrap();
        let Response::Ok { status } = reply else { panic!("refused") };
        let tracks = status.check.unwrap();
        assert_eq!(tracks.len(), 2);
        tracks.iter().all(|track| track.level > 0.1 && track.seconds > 0.1)
    };
    let mut check = recorder.connect(Ask::Check).unwrap().lines();
    assert!(check.by_ref().take(20).any(heard));
    assert!(!folder.0.join("recordings").exists());

    // Pressing Record during a check works, but a check during a recording is refused.
    recorder.start();
    assert!(check.take(3).any(heard));
    assert!(recorder.ask(Ask::Check).unwrap_err().contains("stop the recording"));
    recorder.ask(Ask::Stop).unwrap();
}

#[test]
fn being_asked_to_quit_closes_the_recording() {
    let folder = Folder::new();
    let mut recorder = Recorder::launch(&folder.0);
    recorder.start();
    sleep(4.0);
    recorder.signal(libc::SIGTERM);
    let recording = only_recording(&folder.0);
    assert!(stop_reason(&recording).unwrap().contains("quit"));
    assert!(!repair(recording.dir(), 0).unwrap().was_interrupted);
    // Logging in again must not start a recording nobody asked for.
    assert!(Recorder::launch(&folder.0).status().recording.is_none());
}

#[test]
fn after_a_restart_of_the_computer_it_repairs_but_does_not_record() {
    let folder = Folder::new();
    let mut recorder = Recorder::launch(&folder.0);
    recorder.start();
    sleep(4.0);
    recorder.signal(libc::SIGKILL);
    let recording = only_recording(&folder.0);
    let file = recording.dir().join("session.json");
    let info = std::fs::read_to_string(&file).unwrap();
    let changed = info.replace(&recording.info.boot_id, "an earlier boot");
    assert_ne!(info, changed);
    std::fs::write(&file, changed).unwrap();

    assert!(Recorder::launch(&folder.0).status().recording.is_none());
    let recording = only_recording(&folder.0);
    assert!(events(&recording).iter().any(|event| matches!(event, Event::Recovered { .. })));
    check_placement(&recording);
}

#[test]
fn a_recording_that_keeps_crashing_the_recorder_is_given_up() {
    let folder = Folder::new();
    let mut recorder = Recorder::launch(&folder.0);
    recorder.start();
    let mut restarts = 0;
    while recorder.status().recording.is_some() {
        assert!(restarts < 12, "it never gave up");
        sleep(1.3);
        recorder.signal(libc::SIGKILL);
        recorder = Recorder::launch(&folder.0);
        restarts += 1;
    }
    assert!(restarts >= 3, "it gave up after only {restarts} restarts");
    // It can still record something new.
    recorder.start();
    assert!(recorder.status().recording.is_some());
}

/// A small disk of its own, so that filling it cannot hurt anything.
struct SmallDisk {
    mount: PathBuf,
    _folder: Folder,
}

impl SmallDisk {
    fn new() -> Self {
        let folder = Folder::new();
        let (image, mount) = (folder.0.join("disk.dmg"), folder.0.join("m"));
        let hdiutil = |args: &[&str]| {
            let done = Command::new("hdiutil").args(args).stdout(Stdio::null()).status().unwrap();
            assert!(done.success(), "hdiutil {args:?}");
        };
        let (image, target) = (image.to_str().unwrap(), mount.to_str().unwrap());
        hdiutil(&["create", "-size", "20m", "-fs", "HFS+", "-volname", "SeatmateTest", image]);
        hdiutil(&["attach", image, "-nobrowse", "-mountpoint", target]);
        Self { mount, _folder: folder }
    }

    fn free(&self) -> u64 {
        let output = Command::new("df").arg("-k").arg(&self.mount).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        text.lines().nth(1).unwrap().split_whitespace().nth(3).unwrap().parse::<u64>().unwrap()
            * 1024
    }

    /// Fills the disk until about `leave` bytes are free.
    fn fill(&self, leave: u64) {
        let size = self.free().saturating_sub(leave) as usize;
        // The disk may run out a little early. That is the point.
        let _ = std::fs::write(self.mount.join("filler"), vec![1u8; size]);
        if leave == 0
            && let Ok(mut file) = std::fs::File::create(self.mount.join("filler2"))
        {
            while file.write_all(&[1; 512]).is_ok() {}
        }
    }

    fn empty(&self) {
        std::fs::remove_file(self.mount.join("filler")).unwrap();
        // Missing if the disk was too full to create it.
        let _ = std::fs::remove_file(self.mount.join("filler2"));
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force"])
            .arg(&self.mount)
            .stdout(Stdio::null())
            .status();
    }
}

const MB: u64 = 1 << 20;

#[test]
fn a_disk_that_fills_up_warns_then_stops_with_a_playable_file() {
    let disk = SmallDisk::new();
    let recorder = Recorder::launch_with(&disk.mount, 8 * MB, 4 * MB);
    recorder.start();
    sleep(3.0);
    disk.fill(6 * MB);
    wait_for("the warning", || !recorder.status().recording.unwrap().warnings.is_empty());
    sleep(2.0);
    disk.empty();
    disk.fill(2 * MB);
    wait_for("the stop", || recorder.status().recording.is_none());
    assert!(recorder.status().notice.unwrap().contains("disk is almost full"));
    wait_for("the files", || stop_reason(&only_recording(&disk.mount)).is_some());

    let recording = only_recording(&disk.mount);
    assert!(!repair(recording.dir(), 0).unwrap().was_interrupted);
    check_placement(&recording);
    for track in TrackId::ALL {
        assert!(decode(&recording, track)[0].audio.len() as u64 > 4 * RATE);
    }
    assert!(recorder.ask(Ask::Start { consent: None }).unwrap_err().contains("disk space"));
}

#[test]
fn a_completely_full_disk_loses_only_the_time_it_was_full() {
    let disk = SmallDisk::new();
    let recorder = Recorder::launch(&disk.mount);
    recorder.start();
    sleep(4.0);
    disk.fill(0);
    let warned = || {
        let tracks = recorder.status().recording.unwrap().tracks;
        tracks.iter().all(|track| track.warning.is_some())
    };
    wait_for("the warnings", warned);
    sleep(2.0);
    disk.empty();
    wait_for("the warnings to clear", || {
        let tracks = recorder.status().recording.unwrap().tracks;
        tracks.iter().all(|track| track.warning.is_none())
    });
    sleep(5.0);
    recorder.ask(Ask::Stop).unwrap();

    let recording = only_recording(&disk.mount);
    let report = repair(recording.dir(), 0).unwrap();
    assert!(report.unreadable.is_empty(), "{report:?}");
    check_placement(&recording);
    for track in TrackId::ALL {
        let segments = decode(&recording, track);
        assert!(segments[0].end() > 2 * RATE, "audio from before is kept");
        assert!(segments.last().unwrap().audio.len() as u64 > 4 * RATE, "recording went on");
        assert!(!logged_gaps(&recording, track).is_empty(), "the hole is on record");
    }
}
