//! Messages between the recorder and its clients: one JSON object per line over a Unix socket.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const APP_ID: &str = "app.seatmate.desktop";
pub const RECORDER_LABEL: &str = "app.seatmate.recorder";
/// Longest accepted request line, so a bad client cannot grow the recorder's memory.
pub const MAX_REQUEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Safe to repeat: returns the current recording if one is running.
    Start,
    Stop,
    Status,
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub directory: PathBuf,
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
    pub sample_rate: u32,
    pub frames_written: u64,
    pub frames_dropped: u64,
    /// Loudest sample since the recording began, 0.0 to 1.0. Zero means only silence so far.
    pub peak: f32,
    pub error: Option<String>,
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

pub fn data_dir() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/Seatmate"))
}

pub fn socket_path() -> io::Result<PathBuf> {
    Ok(data_dir()?.join("run/recorder.sock"))
}

pub fn send(command: Command) -> Result<Status, ClientError> {
    let mut stream = UnixStream::connect(socket_path()?).map_err(ClientError::Unreachable)?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let request = Request { version: VERSION, command };
    stream.write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())?;

    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    match serde_json::from_str(&line)? {
        Response::Ok { status } => Ok(status),
        Response::Error { message } => Err(ClientError::Refused(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        let request = Request { version: 1, command: Command::Start };
        assert_eq!(serde_json::to_string(&request).unwrap(), r#"{"version":1,"command":"start"}"#);

        let reply = Response::Ok { status: Status { pid: 7, recording: None } };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"result":"ok","status":{"pid":7,"recording":null}}"#);
        assert_eq!(serde_json::from_str::<Response>(&json).unwrap(), reply);
    }
}
