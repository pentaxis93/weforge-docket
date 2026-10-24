//! The programs the works runs for itself, `rad` and `git`, each bounded in
//! time: a call still running at its limit is killed with everything it
//! started and fails naming the command.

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

/// Kills the process group `group` leads; returns whether `kill` did.
pub(crate) fn kill_group(group: u32) -> bool {
    Command::new("kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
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
        let started = Instant::now();
        let error = output(
            Command::new("sh").args(["-c", "sleep 30 & sleep 30; wait"]),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(
            error.to_string(),
            "`sh -c sleep 30 & sleep 30; wait` did not finish within 1 second and was killed"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn network_subcommands_get_the_network_limit() {
        assert_eq!(git_limit(&["fetch", "--quiet", "rad"]), NETWORK);
        assert_eq!(git_limit(&["push", "rad"]), NETWORK);
        assert_eq!(git_limit(&["rev-parse", "HEAD"]), LOCAL);
        assert_eq!(git_limit(&[]), LOCAL);
    }
}
