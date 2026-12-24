use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use seatmate_proto::{CHECK_LIMIT, Command, MAX_REQUEST_BYTES, Request, Response, Status, VERSION};

use crate::Config;
use crate::check::SoundCheck;
use crate::session::Session;

const CHECK_EVERY: Duration = Duration::from_millis(500);
const STATUS_EVERY: Duration = Duration::from_millis(250);

struct Recorder {
    config: Config,
    current: Mutex<Current>,
}

#[derive(Default)]
struct Current {
    session: Option<Session>,
    notice: Option<String>,
}

/// Runs until the process is told to quit.
pub fn run(config: Config) -> anyhow::Result<()> {
    // Block these before any thread starts, so that only `wait_for_quit` receives them.
    let quit = block_quit_signals();

    let run_dir = config.data_dir.join("run");
    DirBuilder::new().recursive(true).mode(0o700).create(&run_dir)?;
    let lock = File::create(run_dir.join("recorder.lock"))?;
    // SAFETY: `lock` is an open file descriptor for the whole call.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("another recorder is already running");
    }

    // Continue an interrupted recording before anything else: every moment counts.
    let session = Session::resume(&config).unwrap_or_else(|error| {
        eprintln!("cannot resume: {error:#}");
        None
    });
    let current = Mutex::new(Current { session, notice: None });
    let recorder = Arc::new(Recorder { config, current });

    // Holding the lock means any socket still here was left by a recorder that died.
    let socket = run_dir.join("recorder.sock");
    match fs::remove_file(&socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&socket).context("opening the control socket")?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;

    let watcher = recorder.clone();
    std::thread::spawn(move || watcher.watch());
    let server = recorder.clone();
    std::thread::spawn(move || server.accept(&listener));

    wait_for_quit(&quit);
    // Logging out or updating the app: close the recording properly.
    let session = recorder.lock().session.take();
    if let Some(session) = session {
        session.stop("the recorder was asked to quit");
    }
    Ok(())
}

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn watch(&self) {
        loop {
            std::thread::sleep(CHECK_EVERY);
            let mut current = self.lock();
            let reason = current.session.as_mut().and_then(|session| session.check(&self.config));
            if let Some(reason) = reason {
                let ending = current.session.take();
                current.notice = Some(format!("recording stopped: {reason}"));
                drop(current);
                ending.map(|session| session.stop(&reason));
            }
        }
    }

    fn accept(self: Arc<Self>, listener: &UnixListener) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Out of file handles, for example. Do not spin.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let recorder = self.clone();
            // One thread per client, so a stuck client cannot block a stop request.
            let spawned = std::thread::Builder::new().spawn(move || {
                if let Err(error) = recorder.serve(stream) {
                    eprintln!("client error: {error:#}");
                }
            });
            if let Err(error) = spawned {
                eprintln!("cannot serve a client: {error}");
            }
        }
    }

    fn serve(&self, mut stream: UnixStream) -> anyhow::Result<()> {
        if !same_user(&stream) {
            bail!("rejected a client from another user");
        }
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;

        let mut line = String::new();
        BufReader::new(stream.try_clone()?.take(MAX_REQUEST_BYTES)).read_line(&mut line)?;
        let command = match parse(&line) {
            Ok(Command::Subscribe) => {
                // Ends when the client disconnects and the write fails.
                while reply(&mut stream, Ok(self.status())).is_ok() {
                    std::thread::sleep(STATUS_EVERY);
                }
                return Ok(());
            }
            Ok(Command::Check) => {
                if self.lock().session.is_some() {
                    let busy = anyhow::anyhow!("stop the recording before checking the sound");
                    return reply(&mut stream, Err(busy));
                }
                let check = SoundCheck::start(&self.config);
                let begun = Instant::now();
                while begun.elapsed() < CHECK_LIMIT {
                    let status = Status { check: Some(check.status()), ..self.status() };
                    if reply(&mut stream, Ok(status)).is_err() {
                        break;
                    }
                    std::thread::sleep(STATUS_EVERY);
                }
                return Ok(());
            }
            Ok(command) => command,
            Err(error) => return reply(&mut stream, Err(error)),
        };
        let result = self.handle(command);
        reply(&mut stream, result)
    }

    fn handle(&self, command: Command) -> anyhow::Result<Status> {
        match command {
            Command::Start { consent } => {
                let mut current = self.lock();
                if current.session.is_none() {
                    current.session = Some(Session::start(&self.config, consent)?);
                    current.notice = None;
                }
                Ok(current.status())
            }
            Command::Stop => {
                // Release the lock before waiting, so status requests still get an answer.
                let ending = self.lock().session.take();
                let recording = ending.map(|session| session.stop("user"));
                Ok(Status { recording, ..self.lock().status() })
            }
            Command::Status | Command::Subscribe | Command::Check => Ok(self.status()),
        }
    }

    fn status(&self) -> Status {
        self.lock().status()
    }
}

impl Current {
    fn status(&self) -> Status {
        Status {
            pid: std::process::id(),
            recording: self.session.as_ref().map(Session::status),
            notice: self.notice.clone(),
            check: None,
        }
    }
}

fn parse(line: &str) -> anyhow::Result<Command> {
    // Check the version first: a newer client may send commands we cannot read.
    let raw: serde_json::Value = serde_json::from_str(line).context("unreadable request")?;
    if raw["version"] != VERSION {
        bail!("recorder speaks version {VERSION}, client sent {}", raw["version"]);
    }
    let request: Request = serde_json::from_value(raw).context("unknown request")?;
    Ok(request.command)
}

fn reply(stream: &mut UnixStream, result: anyhow::Result<Status>) -> anyhow::Result<()> {
    let response = match result {
        Ok(status) => Response::Ok { status },
        Err(error) => Response::Error { message: format!("{error:#}") },
    };
    stream.write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())?;
    Ok(())
}

fn same_user(stream: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: the descriptor is open and both pointers are valid for writes.
    unsafe {
        libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == libc::geteuid()
    }
}

fn block_quit_signals() -> libc::sigset_t {
    // SAFETY: `set` is initialised by `sigemptyset` before use; the signal numbers are valid.
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

fn wait_for_quit(signals: &libc::sigset_t) {
    let mut signal = 0;
    // SAFETY: `signals` is an initialised set and `signal` is valid for writes.
    while unsafe { libc::sigwait(signals, &mut signal) } != 0 {
        std::thread::sleep(Duration::from_secs(1));
    }
}
