//! The project's documented checks, run by the works on the reviewed head
//! before it merges.

use crate::config::Repository;
use crate::error::{Context, Result};
use std::io::Read;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much of a check's output is kept, from its end.
const KEPT: usize = 64 * 1024;
/// How many lines of the kept output a failure reports.
const TAIL_LINES: usize = 40;
/// How often a running check is looked at.
const POLL: Duration = Duration::from_millis(50);
/// How long a finished check's output is waited for.
const SETTLE: Duration = Duration::from_secs(2);

/// The first check that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckFailure {
    pub argv: Vec<String>,
    /// The exit status; `128 + n` for a check killed by signal `n`, `-1` for
    /// one stopped at the timeout.
    pub status: i32,
    /// The last lines of its standard output and standard error together.
    pub tail: String,
}

/// Runs each of the repository's checks in `worktree`, in order, with an
/// environment of nothing but its `check_env`, the works' `PATH` and `HOME`.
/// The first failure stops the rest; a check still running when `timeout`
/// has passed since the first began is stopped and fails.
///
/// # Errors
///
/// Returns the failure to start a check or to wait for it.
pub fn run_all(
    repo: &Repository,
    worktree: &Path,
    timeout: Duration,
) -> Result<std::result::Result<(), CheckFailure>> {
    let deadline = Instant::now() + timeout;
    for argv in &repo.checks {
        let (program, args) = argv.split_first().map_or(("", &[][..]), |(p, a)| (p, a));
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(worktree)
            .env_clear()
            .envs(&repo.check_env)
            .stdin(Stdio::null())
            .process_group(0);
        for name in ["PATH", "HOME"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Err(failure) = run_one(command, argv, deadline)? {
            return Ok(Err(failure));
        }
    }
    Ok(Ok(()))
}

/// Runs one check to its end or the deadline.
fn run_one(
    mut command: Command,
    argv: &[String],
    deadline: Instant,
) -> Result<std::result::Result<(), CheckFailure>> {
    let shown = argv.join(" ");
    let (mut reader, writer) =
        std::io::pipe().context(|| format!("cannot make a pipe for the check {shown}"))?;
    let error_writer = writer
        .try_clone()
        .context(|| format!("cannot make a pipe for the check {shown}"))?;
    command.stdout(writer).stderr(error_writer);
    let spawned = command.spawn();
    // The command holds the pipe's write ends until it is dropped; the
    // reader sees the end of the output only once the check's own are closed.
    drop(command);
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return Ok(Err(CheckFailure {
                argv: argv.to_vec(),
                status: 127,
                tail: format!("cannot start {shown}: {error}"),
            }));
        }
    };
    let kept = Arc::new(Mutex::new(Vec::new()));
    let collector = {
        let kept = Arc::clone(&kept);
        std::thread::spawn(move || {
            let mut chunk = [0_u8; 8192];
            while let Ok(read) = reader.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                if let Ok(mut kept) = kept.lock() {
                    kept.extend_from_slice(&chunk[..read]);
                    if kept.len() > KEPT {
                        let excess = kept.len() - KEPT;
                        kept.drain(..excess);
                    }
                }
            }
        })
    };
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .context(|| format!("cannot wait for the check {shown}"))?
        {
            break Some(status);
        }
        if Instant::now() >= deadline {
            stop_group(&mut child);
            break None;
        }
        std::thread::sleep(POLL);
    };
    // A process the check left running can hold the pipe open; its output
    // is waited for only briefly.
    let settled = Instant::now() + SETTLE;
    while !collector.is_finished() && Instant::now() < settled {
        std::thread::sleep(POLL);
    }
    if collector.is_finished() {
        let _ = collector.join();
    }
    let output = kept.lock().map(|kept| kept.clone()).unwrap_or_default();
    let tail = tail(&String::from_utf8_lossy(&output));
    Ok(match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(CheckFailure {
            argv: argv.to_vec(),
            status: status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
            tail,
        }),
        None => Err(CheckFailure {
            argv: argv.to_vec(),
            status: -1,
            tail: format!("{tail}\n(stopped at the timeout)")
                .trim_start()
                .to_string(),
        }),
    })
}

/// Kills the check's whole process group, which it leads, so nothing it
/// started keeps running in the worktree, and reaps the leader. `kill` is
/// asked to signal the group; when it cannot be run, the leader alone is
/// killed.
fn stop_group(child: &mut std::process::Child) {
    let group = format!("-{}", child.id());
    let killed = Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !killed {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// The last lines of `text`.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Delivery;
    use std::collections::BTreeMap;

    fn repo(checks: &[&[&str]], env: &[(&str, &str)]) -> Repository {
        Repository {
            name: "weforge".to_string(),
            rid: "rad:z1".to_string(),
            target: "main".to_string(),
            escalate_paths: vec!["contracts/".to_string()],
            checks: checks
                .iter()
                .map(|argv| argv.iter().map(|word| (*word).to_string()).collect())
                .collect(),
            check_env: env
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect::<BTreeMap<_, _>>(),
            delivery: Delivery::None,
        }
    }

    #[test]
    fn checks_that_pass_pass() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(&[&["true"], &["sh", "-c", "exit 0"]], &[]);
        assert_eq!(
            run_all(&repo, dir.path(), Duration::from_secs(30)).unwrap(),
            Ok(())
        );
    }

    #[test]
    fn the_first_failure_stops_the_rest_and_reports_its_tail() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(
            &[
                &["sh", "-c", "echo out; echo err >&2; exit 3"],
                &["sh", "-c", "touch ran"],
            ],
            &[],
        );
        let failure = run_all(&repo, dir.path(), Duration::from_secs(30))
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.status, 3);
        assert_eq!(failure.argv[0], "sh");
        assert!(failure.tail.contains("out") && failure.tail.contains("err"));
        assert!(!dir.path().join("ran").exists());
    }

    #[test]
    fn a_check_sees_its_check_env_and_not_the_works_other_variables() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(
            &[&[
                "sh",
                "-c",
                "test \"$CHECK_FLAG\" = set && test -z \"$CARGO_MANIFEST_DIR\" && test -n \"$PATH\"",
            ]],
            &[("CHECK_FLAG", "set")],
        );
        assert_eq!(
            run_all(&repo, dir.path(), Duration::from_secs(30)).unwrap(),
            Ok(())
        );
    }

    #[test]
    fn a_check_past_the_timeout_is_stopped_with_everything_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(&[&["sh", "-c", "sleep 30 & echo $! > child; wait"]], &[]);
        let failure = run_all(&repo, dir.path(), Duration::from_millis(500))
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.status, -1);
        let child = std::fs::read_to_string(dir.path().join("child")).unwrap();
        let proc = Path::new("/proc").join(child.trim());
        let gone = Instant::now() + Duration::from_secs(5);
        // A killed child no init process has reaped yet is a zombie, which
        // runs nothing.
        while proc.exists()
            && !std::fs::read_to_string(proc.join("stat")).is_ok_and(|stat| stat.contains(") Z "))
        {
            assert!(Instant::now() < gone, "the check's child is still running");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn a_check_past_the_timeout_is_stopped_and_fails() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(&[&["sleep", "30"]], &[]);
        let started = Instant::now();
        let failure = run_all(&repo, dir.path(), Duration::from_millis(300))
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.status, -1);
        assert!(failure.tail.contains("stopped at the timeout"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
