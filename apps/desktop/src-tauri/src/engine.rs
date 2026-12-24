//! Keeps the transcription engine running. It is a separate program, so its crashes stay there.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_millis(200);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// After running this long, a crash is treated as the first one.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);

pub struct Engine {
    program: PathBuf,
    data_dir: PathBuf,
    child: Mutex<Option<Child>>,
    quit: AtomicBool,
    problem: Mutex<Option<String>>,
}

impl Engine {
    pub fn new(program: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            program,
            data_dir,
            child: Mutex::new(None),
            quit: AtomicBool::new(false),
            problem: Mutex::new(None),
        }
    }

    /// Why the engine is not running, if it should be.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_problem(&self, problem: Option<String>) {
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = problem;
    }

    /// Runs until `stop`. Does nothing while `ready` says no.
    pub fn supervise(&self, ready: impl Fn() -> bool) {
        let mut failures = 0;
        while !self.quit.load(Ordering::SeqCst) {
            if !ready() {
                std::thread::sleep(CHECK_EVERY);
                continue;
            }
            let begun = Instant::now();
            let ended = self.run_once();
            if self.quit.load(Ordering::SeqCst) {
                return;
            }
            if begun.elapsed() >= HEALTHY_AFTER {
                failures = 0;
            }
            match ended {
                // An app that was killed leaves its engine to finish its work and quit.
                Ok(Some(seatmate_proto::ENGINE_ALREADY_RUNNING)) => self.set_problem(None),
                Ok(_) => self.set_problem(Some(self.last_words())),
                Err(error) => self.set_problem(Some(format!("cannot start it: {error}"))),
            }
            let wait = Duration::from_secs(1 << failures.min(6)).min(LONGEST_WAIT);
            failures += 1;
            let until = Instant::now() + wait;
            while Instant::now() < until && !self.quit.load(Ordering::SeqCst) {
                std::thread::sleep(CHECK_EVERY);
            }
        }
    }

    /// Returns the exit code, or `None` after a crash.
    fn run_once(&self) -> std::io::Result<Option<i32>> {
        let log = log_path(&self.data_dir);
        if let Some(folder) = log.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        // Checked with the lock held, so that `stop` cannot miss a new process.
        if self.quit.load(Ordering::SeqCst) {
            return Ok(Some(0));
        }
        *child = Some(
            Command::new(&self.program)
                .args(["--parent", &std::process::id().to_string()])
                .env("SEATMATE_DATA_DIR", &self.data_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                // A new log each time keeps it small.
                .stderr(File::create(log)?)
                .spawn()?,
        );
        drop(child);
        let begun = Instant::now();
        loop {
            let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(running) = child.as_mut() else { return Ok(Some(0)) };
            if let Some(status) = running.try_wait()? {
                *child = None;
                return Ok(status.code());
            }
            drop(child);
            if begun.elapsed() > Duration::from_secs(5) {
                self.set_problem(None);
            }
            std::thread::sleep(CHECK_EVERY);
        }
    }

    /// Saved work is kept, so the engine can be stopped at any moment.
    pub fn stop(&self) {
        self.quit.store(true, Ordering::SeqCst);
        let child = self.child.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn last_words(&self) -> String {
        let log = fs::read_to_string(log_path(&self.data_dir)).unwrap_or_default();
        let last = log.lines().rfind(|line| !line.trim().is_empty());
        last.map_or("it stopped without saying why".into(), str::to_owned)
    }
}

fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run/engine.log")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn engine(folder: &Path, script: &str) -> Engine {
        let program = folder.join("engine");
        fs::write(&program, format!("#!/bin/sh\necho run >> {}/runs\n{script}", folder.display()))
            .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Engine::new(program, folder.into())
    }

    fn runs(folder: &Path) -> usize {
        fs::read_to_string(folder.join("runs")).map_or(0, |runs| runs.lines().count())
    }

    fn wait_for(what: &str, done: impl Fn() -> bool) {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed() < Duration::from_secs(15), "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn it_restarts_a_crashed_engine_and_reports_why_it_failed() {
        let folder = tempfile::tempdir().unwrap();
        let engine = engine(folder.path(), "echo 'the model is broken' >&2\nkill -9 $$");
        std::thread::scope(|scope| {
            scope.spawn(|| engine.supervise(|| true));
            wait_for("a second run", || runs(folder.path()) >= 2);
            wait_for("the reason", || engine.problem().is_some());
            assert_eq!(engine.problem().as_deref(), Some("the model is broken"));
            engine.stop();
        });
        let runs_before = runs(folder.path());
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(runs(folder.path()), runs_before, "it came back after being stopped");
    }

    #[test]
    fn it_waits_for_the_model_and_stops_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let engine = engine(folder.path(), "exec sleep 60");
        let ready = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| engine.supervise(|| ready.load(Ordering::SeqCst)));
            std::thread::sleep(Duration::from_millis(600));
            assert_eq!(runs(folder.path()), 0);
            ready.store(true, Ordering::SeqCst);
            wait_for("the engine", || runs(folder.path()) == 1);
            let begun = Instant::now();
            engine.stop();
            assert!(begun.elapsed() < Duration::from_secs(2));
        });
        assert_eq!(engine.problem(), None);
    }

    #[test]
    fn an_engine_left_by_a_killed_app_is_not_a_problem() {
        let folder = tempfile::tempdir().unwrap();
        let engine = engine(folder.path(), "echo 'already running' >&2\nexit 75");
        std::thread::scope(|scope| {
            scope.spawn(|| engine.supervise(|| true));
            wait_for("a second try", || runs(folder.path()) >= 2);
            assert_eq!(engine.problem(), None);
            engine.stop();
        });
    }
}
