//! The programs the works runs for itself, `rad` and `git`, each bounded in
//! time: a call still running at its limit is killed with everything it
//! started and fails naming the command.

use rustix::process::{Pid, Signal};
use std::io::{Error, ErrorKind, Result};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// The limit of a call that reaches the network: a sync, fetch, push or
/// clone.
pub const NETWORK: Duration = Duration::from_mins(10);
/// The limit of a call that reads or writes only what is on this host.
pub const LOCAL: Duration = Duration::from_mins(2);

/// How long a killed call's output is waited for.
const SETTLE: Duration = Duration::from_secs(2);

/// The limit of `git <args>`, by its subcommand: [`NETWORK`] for one that
/// talks to a remote, [`LOCAL`] for any other.
#[must_use]
pub fn git_limit(args: &[&str]) -> Duration {
    match args.first() {
        Some(&("fetch" | "push" | "pull" | "clone" | "ls-remote")) => NETWORK,
        _ => LOCAL,
    }
}

/// Runs `command` to its end, capturing both output streams, in a process
/// group of its own. When it is still running after `limit`, the whole group
/// is killed and the call fails with `ErrorKind::TimedOut`, naming the
/// command and the limit.
///
/// # Errors
///
/// Returns the failure to start the command, or its timeout.
pub fn output(command: &mut Command, limit: Duration) -> Result<Output> {
    let shown = shown(command);
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let group = child.id();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(limit) {
        Ok(output) => output,
        Err(RecvTimeoutError::Timeout) => {
            kill_group(group);
            // A process that left the group can hold the output open; it
            // is waited for only briefly.
            let _ = receiver.recv_timeout(SETTLE);
            Err(Error::new(
                ErrorKind::TimedOut,
                format!(
                    "`{shown}` did not finish within {} and was killed",
                    duration(limit)
                ),
            ))
        }
        Err(RecvTimeoutError::Disconnected) => {
            Err(Error::other(format!("`{shown}` ended without a status")))
        }
    }
}

/// Kills the process group `group` leads, by a signal to the group rather
/// than a `kill` program, so it does not depend on `PATH`.
pub(crate) fn kill_group(group: u32) {
    // The id of a child the works started, so never 0 or init's 1, which
    // would make the signal reach far more than the group.
    if let Some(group) = i32::try_from(group).ok().and_then(Pid::from_raw)
        && group != Pid::INIT
    {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
    }
}

/// The command as a reader would type it.
fn shown(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn duration(limit: Duration) -> String {
    let seconds = limit.as_secs();
    match seconds {
        60 => "1 minute".to_string(),
        1 => "1 second".to_string(),
        _ if seconds >= 60 && seconds.is_multiple_of(60) => format!("{} minutes", seconds / 60),
        _ => format!("{seconds} seconds"),
    }
}

/// Waits until the process whose id the file `pid` holds runs nothing, and
/// fails the test after five seconds. A killed process no init process has
/// reaped yet is a zombie, which runs nothing.
#[cfg(test)]
pub(crate) fn assert_stopped(pid: &std::path::Path) {
    let pid = std::fs::read_to_string(pid).unwrap();
    let proc = std::path::Path::new("/proc").join(pid.trim());
    let gone = std::time::Instant::now() + Duration::from_secs(5);
    while proc.exists()
        && !std::fs::read_to_string(proc.join("stat")).is_ok_and(|stat| stat.contains(") Z "))
    {
        assert!(
            std::time::Instant::now() < gone,
            "process {} is still running",
            pid.trim()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_call_within_its_limit_returns_its_output() {
        let output = output(
            Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    #[test]
    fn a_call_past_its_limit_is_killed_with_what_it_started_and_named() {
        let dir = tempfile::tempdir().unwrap();
        let script = "sleep 30 & echo $! > child; sleep 30; wait";
        let started = Instant::now();
        let error = output(
            Command::new("sh")
                .args(["-c", script])
                .current_dir(dir.path()),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(
            error.to_string(),
            format!("`sh -c {script}` did not finish within 1 second and was killed")
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_stopped(&dir.path().join("child"));
    }

    #[test]
    fn calls_and_checks_past_their_limit_are_killed_with_no_kill_on_path() {
        // A PATH holding only what the two tests run, and no `kill`.
        let bin = tempfile::tempdir().unwrap();
        let path = std::env::var_os("PATH").unwrap();
        for program in ["sh", "sleep"] {
            let found = std::env::split_paths(&path)
                .map(|directory| directory.join(program))
                .find(|candidate| candidate.is_file())
                .unwrap();
            std::os::unix::fs::symlink(found, bin.path().join(program)).unwrap();
        }
        for test in [
            "process::tests::a_call_past_its_limit_is_killed_with_what_it_started_and_named",
            "run::checks::tests::a_check_past_the_timeout_is_stopped_with_everything_it_started",
        ] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test])
                .env("PATH", bin.path())
                .output()
                .unwrap();
            let shown = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && shown.contains(" 1 passed;"),
                "{test} with no kill on PATH:\n{shown}"
            );
        }
    }

    #[test]
    fn network_subcommands_get_the_network_limit() {
        assert_eq!(git_limit(&["fetch", "--quiet", "rad"]), NETWORK);
        assert_eq!(git_limit(&["push", "rad"]), NETWORK);
        assert_eq!(git_limit(&["rev-parse", "HEAD"]), LOCAL);
        assert_eq!(git_limit(&[]), LOCAL);
    }
}
