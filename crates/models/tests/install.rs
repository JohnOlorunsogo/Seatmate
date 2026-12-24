//! Installs from a server that misbehaves in every way a real one might.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seatmate_models::{Error, Model, ModelFile, Source};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Drops the connection after this many bytes of the body.
    CutAfter(usize),
    /// Goes quiet after this many bytes, without closing the connection.
    StallAfter(usize),
    IgnoreRange,
    WrongBytes,
    ServerError,
}

struct Server {
    address: String,
    /// The `Range` header of each request.
    asked: Arc<Mutex<Vec<Option<usize>>>>,
}

/// Serves `content`, applying `faults` to the first requests and none after that.
fn serve(content: Vec<u8>, faults: Vec<Fault>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/file", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let count = AtomicUsize::new(0);
    std::thread::spawn(move || {
        let mut quiet = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut range = None;
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let line = line.unwrap().to_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(from) = line.strip_prefix("range: bytes=") {
                    range = Some(from.trim_end_matches('-').parse::<usize>().unwrap());
                }
            }
            log.lock().unwrap().push(range);
            let fault = faults.get(count.fetch_add(1, Ordering::Relaxed)).copied();
            let fault = fault.unwrap_or(Fault::None);
            if fault == Fault::ServerError {
                let _ = write!(
                    stream,
                    "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            let from = if fault == Fault::IgnoreRange { 0 } else { range.unwrap_or(0) };
            let mut body = content[from..].to_vec();
            if fault == Fault::WrongBytes {
                body[0] ^= 1;
            }
            let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let sent = match fault {
                Fault::CutAfter(bytes) | Fault::StallAfter(bytes) => bytes,
                _ => body.len(),
            };
            let _ = stream.write_all(&body[..sent]);
            if let Fault::StallAfter(_) = fault {
                // Keeps the connection open while others are served.
                quiet.push(stream);
            }
        }
    });
    Server { address, asked }
}

fn content() -> Vec<u8> {
    (0..1_000_000u32).map(|i| ((i * 31) >> 3) as u8).collect()
}

fn model(address: &str, content: &[u8], version: &'static str) -> Model {
    let hash: String = Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect();
    let file = ModelFile {
        name: "file",
        url: Box::leak(address.to_owned().into_boxed_str()),
        bytes: content.len() as u64,
        sha256: Box::leak(hash.into_boxed_str()),
    };
    let files = Box::leak(Box::new([file]));
    Model { id: "test", name: "Test", licence: "none", version, files }
}

fn install(model: &Model, folder: &Path) -> Result<std::path::PathBuf, Error> {
    model.install(folder, &Source::Internet, |_| {})
}

#[test]
fn it_downloads_once_and_reports_progress() {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(content(), vec![]);
    let model = model(&server.address, &content(), "1");
    assert_eq!(model.installed(folder.path()), None);
    let mut last = 0;
    let path = model
        .install(folder.path(), &Source::Internet, |done| {
            assert!(done >= last);
            last = done;
        })
        .unwrap();
    assert_eq!(last, 1_000_000);
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    assert_eq!(model.installed(folder.path()), Some(path));
    install(&model, folder.path()).unwrap();
    assert_eq!(server.asked.lock().unwrap().len(), 1);
}

#[test]
fn it_continues_after_cuts_and_errors() {
    let folder = tempfile::tempdir().unwrap();
    let faults = vec![Fault::CutAfter(300_000), Fault::ServerError, Fault::CutAfter(200_000)];
    let server = serve(content(), faults);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    let asked = server.asked.lock().unwrap().clone();
    assert_eq!(asked, [None, Some(300_000), Some(300_000), Some(500_000)]);
}

#[test]
fn it_continues_what_a_killed_process_left_behind() {
    let folder = tempfile::tempdir().unwrap();
    let partial = folder.path().join("test/1.partial");
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("file"), &content()[..700_000]).unwrap();
    let server = serve(content(), vec![]);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    assert_eq!(*server.asked.lock().unwrap(), [Some(700_000)]);
}

#[test]
fn a_server_that_restarts_the_file_does_not_corrupt_it() {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(content(), vec![Fault::CutAfter(300_000), Fault::IgnoreRange]);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
}

#[test]
fn damage_is_noticed_and_downloaded_again() {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(content(), vec![Fault::WrongBytes]);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    assert_eq!(server.asked.lock().unwrap().len(), 2);
}

#[test]
fn the_old_version_works_until_the_new_one_is_complete() {
    let folder = tempfile::tempdir().unwrap();
    let old = model(&serve(content(), vec![]).address, &content(), "1");
    let old_path = install(&old, folder.path()).unwrap();

    let mut changed = content();
    changed[5] ^= 1;
    let server = serve(changed.clone(), vec![Fault::ServerError; 5]);
    let new = model(&server.address, &changed, "2");
    assert!(matches!(install(&new, folder.path()), Err(Error::Network(_))));
    assert_eq!(new.installed(folder.path()), Some(old_path.clone()));

    let new_path = install(&new, folder.path()).unwrap();
    assert_eq!(new.installed(folder.path()), Some(new_path));
    assert!(!old_path.exists(), "the old version is cleaned up");
}

#[test]
fn a_file_that_is_always_wrong_is_never_installed() {
    let folder = tempfile::tempdir().unwrap();
    let mut wrong = content();
    wrong[7] ^= 1;
    let model = model(&serve(wrong, vec![]).address, &content(), "1");
    assert!(matches!(install(&model, folder.path()), Err(Error::Checksum(_))));
    assert_eq!(model.installed(folder.path()), None);
}

#[test]
fn it_installs_from_a_folder_without_internet() {
    let folder = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    let model = model("http://127.0.0.1:1/none", &content(), "1");
    fs::write(from.path().join("file"), b"wrong").unwrap();
    let source = Source::Folder(from.path());
    assert!(model.install(folder.path(), &source, |_| {}).is_err());
    fs::write(from.path().join("file"), content()).unwrap();
    model.install(folder.path(), &source, |_| {}).unwrap();
}

#[test]
fn a_weak_connection_gets_there_in_the_end() {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(content(), vec![Fault::CutAfter(120_000); 8]);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    assert_eq!(server.asked.lock().unwrap().len(), 9);
}

#[test]
fn a_server_that_goes_quiet_does_not_stop_the_download() {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(content(), vec![Fault::StallAfter(400_000)]);
    let path = install(&model(&server.address, &content(), "1"), folder.path()).unwrap();
    assert_eq!(fs::read(path.join("file")).unwrap(), content());
    assert_eq!(*server.asked.lock().unwrap(), [None, Some(400_000)]);
}

#[test]
fn killing_an_update_keeps_the_old_model_and_the_progress() {
    let folder = tempfile::tempdir().unwrap();
    let old = model(&serve(content(), vec![]).address, &content(), "1");
    let old_path = install(&old, folder.path()).unwrap();

    let mut changed = content();
    changed[5] ^= 1;
    let server = serve(changed.clone(), vec![Fault::StallAfter(600_000)]);
    let mut updater = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "updater_process", "--ignored"])
        .env("UPDATE_FROM", &server.address)
        .env("UPDATE_IN", folder.path())
        .spawn()
        .unwrap();
    let partial = folder.path().join("test/2.partial/file");
    while fs::metadata(&partial).map_or(0, |data| data.len()) < 600_000 {
        std::thread::sleep(Duration::from_millis(10));
    }
    updater.kill().unwrap();
    updater.wait().unwrap();

    let new = model(&server.address, &changed, "2");
    assert_eq!(new.installed(folder.path()), Some(old_path.clone()));
    assert_eq!(fs::read(old_path.join("file")).unwrap(), content());
    let new_path = install(&new, folder.path()).unwrap();
    assert_eq!(fs::read(new_path.join("file")).unwrap(), changed);
    assert_eq!(*server.asked.lock().unwrap(), [None, Some(600_000)]);
}

#[test]
#[ignore = "run by killing_an_update_keeps_the_old_model_and_the_progress"]
fn updater_process() {
    let mut changed = content();
    changed[5] ^= 1;
    let new = model(&std::env::var("UPDATE_FROM").unwrap(), &changed, "2");
    install(&new, Path::new(&std::env::var("UPDATE_IN").unwrap())).unwrap();
}
