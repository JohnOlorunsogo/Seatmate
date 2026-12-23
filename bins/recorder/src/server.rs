use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, bail};
use seatmate_proto::{Command, MAX_REQUEST_BYTES, Request, Response, Status, VERSION};

use crate::session::Session;

type Shared = Arc<Mutex<Option<Session>>>;

pub fn run() -> anyhow::Result<()> {
    let socket = seatmate_proto::socket_path()?;
    let run_dir = socket.parent().context("socket path has no folder")?;
    DirBuilder::new().recursive(true).mode(0o700).create(run_dir)?;

    let lock = File::create(run_dir.join("recorder.lock"))?;
    // SAFETY: `lock` is an open file descriptor for the whole call.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("another recorder is already running");
    }

    // Holding the lock means any socket still here was left by a recorder that died.
    match fs::remove_file(&socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&socket).context("opening the control socket")?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;

    let session = Shared::default();
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let session = session.clone();
        // One thread per client, so a stuck client cannot block a stop request.
        std::thread::spawn(move || {
            if let Err(error) = serve(stream, &session) {
                eprintln!("client error: {error:#}");
            }
        });
    }
    Ok(())
}

fn serve(mut stream: UnixStream, session: &Shared) -> anyhow::Result<()> {
    if !same_user(&stream) {
        bail!("rejected a client from another user");
    }
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut line = String::new();
    BufReader::new(stream.try_clone()?.take(MAX_REQUEST_BYTES)).read_line(&mut line)?;
    let response = match handle(&line, session) {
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

fn handle(line: &str, session: &Shared) -> anyhow::Result<Status> {
    let request: Request = serde_json::from_str(line).context("unreadable request")?;
    if request.version != VERSION {
        bail!("recorder speaks version {VERSION}, client sent {}", request.version);
    }
    if request.command == Command::Stop {
        // Release the lock before waiting, so status requests still get an answer.
        let ending = session.lock().unwrap_or_else(PoisonError::into_inner).take();
        return Ok(Status { pid: std::process::id(), recording: ending.map(Session::stop) });
    }
    let mut current = session.lock().unwrap_or_else(PoisonError::into_inner);
    if request.command == Command::Start && current.is_none() {
        *current = Some(Session::start()?);
    }
    Ok(Status { pid: std::process::id(), recording: current.as_ref().map(Session::status) })
}
