//! The run lock: one run at a time over a work area. The lock file holds
//! the instant the run holding it began.

use crate::error::{Context, Error, Result};
use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Held for as long as the value lives.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);

/// What taking the lock came to.
#[derive(Debug)]
pub enum Taken {
    Lock(Lock),
    /// Another run holds it, which began at `since` when the file says.
    Held {
        since: Option<OffsetDateTime>,
    },
}

/// Where the lock of the work area at `work` is kept.
#[must_use]
pub fn path(work: &Path) -> PathBuf {
    work.join(".docket.lock")
}

/// Takes the lock of the work area, creating the area when it is absent, and
/// writes the instant the run began into it. Reports when the run holding
/// it began, when another does.
///
/// # Errors
///
/// Returns the failure to create, lock or write the file.
pub fn take(work: &Path) -> Result<Taken> {
    fs::create_dir_all(work).context(|| format!("cannot create {}", work.display()))?;
    let path = path(work);
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(&path)
        .context(|| format!("cannot open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {
            let now = OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|error| Error::new(error.to_string()))?;
            file.set_len(0)
                .and_then(|()| writeln!(file, "{now}"))
                .context(|| format!("cannot write {}", path.display()))?;
            Ok(Taken::Lock(Lock(file)))
        }
        Err(TryLockError::WouldBlock) => {
            let since = fs::read_to_string(&path)
                .ok()
                .and_then(|text| OffsetDateTime::parse(text.trim(), &Rfc3339).ok());
            Ok(Taken::Held { since })
        }
        Err(TryLockError::Error(error)) => Err(Error::new(format!(
            "cannot lock {}: {error}",
            path.display()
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
