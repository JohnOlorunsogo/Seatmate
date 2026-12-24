use std::path::Path;

use anyhow::{Context, anyhow};
use objc2_foundation::{NSFileManager, NSURL};

/// Moves a folder to the Trash of macOS, where the user can still get it back.
pub fn move_to_trash(folder: &Path) -> anyhow::Result<()> {
    let url = NSURL::from_directory_path(folder).context("not a usable path")?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| anyhow!("{}", error.localizedDescription()))
}
