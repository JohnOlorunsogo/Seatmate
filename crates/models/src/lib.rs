//! Downloads speech models. A model is either fully there and verified, or not there at all.
//!
//! Each version has its own folder, `<models>/<id>/<version>`, which appears in one step once
//! every file is verified. Until then the previous version stays in use.

mod catalog;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub use catalog::{CATALOG, DEFAULT, find};

/// Failures in a row before giving up.
const ATTEMPTS: u32 = 5;
/// Space to leave free for recordings.
const SPARE_BYTES: u64 = 2 << 30;

#[derive(Debug, Clone)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub licence: &'static str,
    /// Changes whenever any file does.
    pub version: &'static str,
    pub files: &'static [ModelFile],
}

#[derive(Debug, Clone)]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("download failed: {0}")]
    Network(#[from] ureq::Error),
    #[error("{0} is damaged or has changed")]
    Checksum(String),
    #[error("not enough free disk space: {0} MB more needed")]
    DiskSpace(u64),
}

/// Where the files come from.
pub enum Source<'a> {
    Internet,
    /// A folder that already holds them, for computers without internet.
    Folder(&'a Path),
}

impl Model {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }

    /// The folder to load the model from: this version, or else another one still on disk.
    pub fn installed(&self, models: &Path) -> Option<PathBuf> {
        let folder = models.join(self.id);
        let current = folder.join(self.version);
        if current.is_dir() {
            return Some(current);
        }
        let mut others: Vec<_> = fs::read_dir(folder)
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.is_dir() && path.extension().is_none_or(|end| end != "partial"))
            .collect();
        others.sort();
        others.pop()
    }

    /// Installs this version, continuing an interrupted download. `progress` gets the bytes
    /// done so far.
    pub fn install(
        &self,
        models: &Path,
        source: &Source<'_>,
        mut progress: impl FnMut(u64),
    ) -> Result<PathBuf, Error> {
        let folder = models.join(self.id);
        let finished = folder.join(self.version);
        if finished.is_dir() {
            return Ok(finished);
        }
        let partial = folder.join(format!("{}.partial", self.version));
        fs::create_dir_all(&partial)?;
        let present: u64 = self.files.iter().map(|file| size(&partial.join(file.name))).sum();
        let needed = self.bytes().saturating_sub(present) + SPARE_BYTES;
        let free = free_bytes(&partial)?;
        if free < needed {
            return Err(Error::DiskSpace((needed - free) >> 20));
        }

        let mut before = 0;
        for file in self.files {
            let path = partial.join(file.name);
            match source {
                Source::Internet => file.download(&path, |done| progress(before + done))?,
                Source::Folder(from) => {
                    fs::copy(from.join(file.name), &path)?;
                    file.verify(&path)?;
                }
            }
            before += file.bytes;
            progress(before);
        }
        File::open(&partial)?.sync_all()?;
        fs::rename(&partial, &finished)?;
        File::open(&folder)?.sync_all()?;
        // Older versions are of no more use. A running engine has them in memory already.
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            if path != finished && path.is_dir() {
                fs::remove_dir_all(path)?;
            }
        }
        Ok(finished)
    }
}

impl ModelFile {
    fn download(&self, path: &Path, mut progress: impl FnMut(u64)) -> Result<(), Error> {
        let (mut failures, mut damaged) = (0, false);
        loop {
            let before = size(path);
            if before >= self.bytes {
                match self.verify(path) {
                    // Continuing a damaged file cannot help, but a fresh one might.
                    Err(Error::Checksum(_)) if !damaged => {
                        damaged = true;
                        fs::remove_file(path)?;
                    }
                    result => return result,
                }
            }
            let Err(error) = self.fetch(path, &mut progress) else { continue };
            // On a weak connection a large file may need many tries, so only those that get
            // nowhere count.
            failures = if size(path) > before { 1 } else { failures + 1 };
            if failures >= ATTEMPTS {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(250 << failures));
        }
    }

    /// Downloads what is missing.
    fn fetch(&self, path: &Path, progress: &mut impl FnMut(u64)) -> Result<(), Error> {
        let have = size(path);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // Without this, a server that goes quiet would hold up the download forever.
            .timeout_per_read(Some(Duration::from_secs(20)))
            .build()
            .into();
        let mut request = agent.get(self.url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let response = request.call()?;
        // A server that ignores the range sends the file from the start.
        let resumed = response.status() == 206;
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(path)?;
        let mut done = if resumed { have } else { 0 };
        // Never take more than expected, whatever the server sends.
        let mut body = response.into_body().into_reader().take(self.bytes - done.min(self.bytes));
        let mut buffer = vec![0; 1 << 18];
        loop {
            let count = body.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            out.write_all(&buffer[..count])?;
            done += count as u64;
            progress(done);
        }
        out.sync_all()?;
        if done < self.bytes {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        Ok(())
    }

    fn verify(&self, path: &Path) -> Result<(), Error> {
        let mut file = File::open(path)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        let found: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if found == self.sha256 { Ok(()) } else { Err(Error::Checksum(self.name.into())) }
    }
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |data| data.len())
}

fn free_bytes(path: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: an all-zero `statvfs` is valid, the path is NUL-terminated and the pointer is
    // valid for writes.
    let stats = unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stats) != 0 {
            return Err(io::Error::last_os_error());
        }
        stats
    };
    Ok(u64::from(stats.f_bavail) * stats.f_frsize)
}
