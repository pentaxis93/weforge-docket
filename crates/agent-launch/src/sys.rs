#![allow(unsafe_code)]
//! The system calls std does not wrap: pipes with close-on-exec, descriptor
//! inheritance for the gate, process-group signals and start tokens.

use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// A pipe whose two ends close on exec.
pub(crate) fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 writes two new descriptors into the array on success.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created and nothing else owns them.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Clears close-on-exec on `fd` in the child only, so the gate inherits it.
pub(crate) fn inherit(command: &mut Command, fd: RawFd) {
    // SAFETY: fcntl is async-signal-safe and changes only the child's copy of
    // the descriptor between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

/// Takes ownership of the open descriptor the launcher passed to the gate.
pub(crate) fn inherited(fd: RawFd) -> Option<std::fs::File> {
    if fd < 0 {
        return None;
    }
    // SAFETY: fcntl checks whether `fd` is open without changing its ownership.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
        return None;
    }
    // SAFETY: the launcher created this descriptor for the gate alone, and the
    // gate validated that it is open and takes it exactly once.
    Some(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Whether any process remains in the group.
pub(crate) fn group_present(pgid: i32) -> bool {
    // SAFETY: signal 0 checks for the group without delivering anything.
    if unsafe { libc::kill(-pgid, 0) } == 0 {
        return true;
    }
    io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub(crate) fn signal_group(pgid: i32, signal: i32) -> io::Result<()> {
    // SAFETY: killpg only sends a signal.
    if unsafe { libc::killpg(pgid, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `boot_id:starttime` of a live, non-zombie process: the boot ID from
/// `/proc/sys/kernel/random/boot_id` and field 22 of `/proc/<pid>/stat`.
pub fn start_token(pid: i32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = stat.get(stat.rfind(')')? + 2..)?;
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    if *fields.first()? == "Z" {
        return None;
    }
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(format!("{}:{}", boot.trim(), fields.get(19)?))
}
