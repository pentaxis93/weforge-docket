//! The run lock: one run at a time over a work area.

use crate::error::{Context, Error, Result};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Held for as long as the value lives.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);

/// Where the lock of the work area at `work` is kept.
#[must_use]
pub fn path(work: &Path) -> PathBuf {
    work.join(".dispatch.lock")
}

/// Takes the lock of the work area, creating the area when it is absent.
/// Returns `None` when another run holds it.
///
/// # Errors
///
/// Returns the failure to create or lock the file.
pub fn take(work: &Path) -> Result<Option<Lock>> {
    fs::create_dir_all(work).context(|| format!("cannot create {}", work.display()))?;
    let file = File::options()
        .create(true)
        .append(true)
        .open(path(work))
        .context(|| format!("cannot open {}", path(work).display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Lock(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(Error::new(format!(
            "cannot lock {}: {error}",
            path(work).display()
        ))),
    }
}

/// Whether a run holds the lock of the work area, without creating anything.
///
/// # Errors
///
/// Returns the failure to open or lock an existing lock file.
pub fn held(work: &Path) -> Result<bool> {
    let file = match File::open(path(work)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(Error::new(format!(
                "cannot open {}: {error}",
                path(work).display()
            )));
        }
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(Error::new(format!(
            "cannot lock {}: {error}",
            path(work).display()
        ))),
    }
}
