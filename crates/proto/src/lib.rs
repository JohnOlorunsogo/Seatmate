//! Messages between the recorder and its clients: one JSON object per line over a Unix socket.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const APP_ID: &str = "app.seatmate.desktop";
pub const RECORDER_LABEL: &str = "app.seatmate.recorder";
/// Exit code of a second transcription engine.
pub const ENGINE_ALREADY_RUNNING: i32 = 75;
/// Long enough to answer the permission prompts.
pub const CHECK_LIMIT: Duration = Duration::from_secs(180);
/// Longest accepted request line, so a bad client cannot grow the recorder's memory.
pub const MAX_REQUEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Safe to repeat: returns the current recording if one is running.
    Start {
        /// How the user answered the consent prompt. Stored with the recording.
        consent: Option<String>,
    },
    Stop,
    Status,
    /// Sends a status several times a second until the client disconnects.
    Subscribe,
    /// Listens to both sources without saving anything, and sends what it hears several times a
    /// second in `Status::check`. Ends when the client disconnects, or after `CHECK_LIMIT`.
    Check,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub version: u32,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Ok { status: Status },
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Status {
    pub pid: u32,
    pub recording: Option<Recording>,
    /// Why the last recording ended, if the user did not end it.
    pub notice: Option<String>,
    /// Only in replies to `Check`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Vec<TrackStatus>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub id: String,
    pub directory: PathBuf,
    pub started_unix_ms: u64,
    /// Time since the start, not counting sleep.
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
    pub tracks: Vec<TrackStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackState {
    /// Waiting for macOS to start the device. A permission prompt may be open.
    Opening,
    Recording,
    Finished,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackStatus {
    pub name: String,
    pub state: TrackState,
    /// Current loudness for a level meter, 0.0 to 1.0.
    pub level: f32,
    /// Audio saved since the recorder last started.
    pub seconds: f64,
    /// Audio the computer never delivered, filled with silence.
    pub missing_ms: u64,
    pub gaps: u32,
    pub warning: Option<String>,
    /// Complete silence for this long, after there was sound. Usually just a pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_ms: Option<u64>,
}

impl TrackStatus {
    pub fn opening(name: &str) -> Self {
        Self {
            name: name.into(),
            state: TrackState::Opening,
            level: 0.0,
            seconds: 0.0,
            missing_ms: 0,
            gaps: 0,
            warning: None,
            pause_ms: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("recorder is not reachable: {0}")]
    Unreachable(#[source] io::Error),
    #[error("lost the recorder during a request: {0}")]
    Io(#[from] io::Error),
    #[error("recorder sent an unreadable reply: {0}")]
    BadReply(#[from] serde_json::Error),
    #[error("{0}")]
    Refused(String),
}

/// Where recordings live. `SEATMATE_DATA_DIR` overrides it, for development and tests.
pub fn data_dir() -> io::Result<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(directory) = set("SEATMATE_DATA_DIR") {
        return Ok(directory);
    }
    set("HOME")
        .map(|home| home.join("Library/Application Support/Seatmate"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))
}

pub fn socket_path() -> io::Result<PathBuf> {
    Ok(data_dir()?.join("run/recorder.sock"))
}

pub fn send(command: Command) -> Result<Status, ClientError> {
    subscribe_with(command)?
        .next()
        .unwrap_or_else(|| Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no reply").into()))
}

/// Live status, until the recorder goes away.
pub fn subscribe() -> Result<impl Iterator<Item = Result<Status, ClientError>>, ClientError> {
    subscribe_with(Command::Subscribe)
}

/// What both sources hear, until dropped.
pub fn check() -> Result<impl Iterator<Item = Result<Vec<TrackStatus>, ClientError>>, ClientError> {
    Ok(subscribe_with(Command::Check)?.map(|status| Ok(status?.check.unwrap_or_default())))
}

fn subscribe_with(
    command: Command,
) -> Result<impl Iterator<Item = Result<Status, ClientError>>, ClientError> {
    let mut stream = UnixStream::connect(socket_path()?).map_err(ClientError::Unreachable)?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let request = Request { version: VERSION, command };
    stream.write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())?;
    Ok(BufReader::new(stream).lines().map(|line| match serde_json::from_str(&line?)? {
        Response::Ok { status } => Ok(status),
        Response::Error { message } => Err(ClientError::Refused(message)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        let json = |command| serde_json::to_string(&Request { version: 1, command }).unwrap();
        assert_eq!(json(Command::Stop), r#"{"version":1,"command":"stop"}"#);
        assert_eq!(
            json(Command::Start { consent: Some("asked".into()) }),
            r#"{"version":1,"command":{"start":{"consent":"asked"}}}"#
        );

        let reply = Response::Ok { status: Status { pid: 7, ..Status::default() } };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"result":"ok","status":{"pid":7,"recording":null,"notice":null}}"#);
        assert_eq!(serde_json::from_str::<Response>(&json).unwrap(), reply);
    }
}
