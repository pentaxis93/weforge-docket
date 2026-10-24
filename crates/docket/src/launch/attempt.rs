//! One attempt of a launch: its directory, its environment and the check
//! that the worker's shells find the shim, the watcher that ends it at its
//! timeout or the run's interrupt, and what its harness left.

use super::Launch;
use super::bindings::{self, CLAUDE_TOOLS_CONFIG, CODEX_LAST_MESSAGE, ToolServer};
use crate::catalog::Harness;
use crate::error::{Context, Error, Result};
use crate::json;
use crate::ledger::records::ServedModel;
use crate::process;
use crate::tools::session;
use agent_launch::{ExitFacts, Interrupt, LaunchError, LaunchSpec};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often the watcher looks at the clock and the run's interrupt.
const WATCH: Duration = Duration::from_millis(100);

/// How an attempt's harness ended.
pub(super) enum Ended {
    Exited(ExitFacts),
    /// Its timeout elapsed and its process group was terminated.
    TimedOut,
    /// The run received this signal and the process group was terminated.
    Interrupted(i32),
    /// Never launched: the worker's shells would find a `rad` other than the
    /// shim, for this reason.
    Unguarded(String),
}

pub(super) struct Attempt {
    pub dir: PathBuf,
    pub ended: Ended,
    pub elapsed: Duration,
}

/// Runs attempt `number` of `launch` in `<session>/attempt-<number>`,
/// replacing what an earlier try of that attempt left there.
pub(super) fn run(
    launch: &Launch,
    number: u32,
    docket: &Path,
    interrupt: &Interrupt,
) -> Result<Attempt> {
    let dir = launch.session.join(format!("attempt-{number}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).context(|| format!("cannot clear {}", dir.display()))?;
    }
    fs::create_dir_all(&dir).context(|| format!("cannot create {}", dir.display()))?;
    let prompt = dir.join("prompt.txt");
    json::write_text_atomic(&prompt, &launch.prompt)?;
    let tools = ToolServer::for_session(docket, &launch.session);
    if launch.binding.harness == Harness::Claude {
        json::write_atomic(&dir.join(CLAUDE_TOOLS_CONFIG), &tools.claude_config())?;
    }
    let rad_home = session::read(&launch.session)?.rad_home;
    let spec = LaunchSpec {
        gate: docket.to_path_buf(),
        argv: bindings::argv(&launch.binding, &dir, &tools),
        cwd: launch.cwd.clone(),
        env: environment(launch, &rad_home),
        stdin: prompt,
        dir: dir.clone(),
        facts: serde_json::json!({
            "role": launch.role.name(),
            "tier": launch.binding.tier,
            "model": launch.binding.model,
        }),
        settle_grace: agent_launch::SETTLE_GRACE,
    };

    let checking = Instant::now();
    if let Some(reason) = launch.guards.verify_path(&spec.env, &spec.cwd)? {
        return Ok(Attempt {
            dir,
            ended: Ended::Unguarded(reason),
            elapsed: checking.elapsed(),
        });
    }

    let own = Interrupt::new();
    // Set before the launch, the harness is never released.
    if interrupt.received().is_some() {
        own.trigger(libc::SIGTERM);
    }
    let settled = AtomicBool::new(false);
    let started = Instant::now();
    let launched = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !settled.load(Ordering::SeqCst) {
                if interrupt.received().is_some() || started.elapsed() >= launch.timeout {
                    own.trigger(libc::SIGTERM);
                    return;
                }
                std::thread::sleep(WATCH);
            }
        });
        let launched = agent_launch::launch(&spec, &own);
        settled.store(true, Ordering::SeqCst);
        launched
    });
    let elapsed = started.elapsed();
    let ended = match launched {
        Ok(facts) => Ended::Exited(facts),
        Err(LaunchError::Interrupted(_)) => match interrupt.received() {
            Some(signal) => Ended::Interrupted(signal),
            None => Ended::TimedOut,
        },
        Err(error) => {
            return Err(Error::new(format!(
                "cannot launch the {} worker: {error}",
                launch.role.name()
            )));
        }
    };
    Ok(Attempt {
        dir,
        ended,
        elapsed,
    })
}

/// The worker's environment: `PATH` with the shim first, the loop's
/// `RAD_HOME`, `HOME`, the agent socket when one is configured and `TERM`,
/// then the launch's own variables. A `PATH` among those is the one the shim
/// is put in front of, in place of the parent's.
fn environment(launch: &Launch, rad_home: &Path) -> Vec<(OsString, OsString)> {
    let inherited = launch
        .env
        .iter()
        .rev()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("PATH"));
    let mut env = vec![
        (
            OsString::from("PATH"),
            launch.guards.path_env(inherited.as_deref()),
        ),
        (OsString::from("RAD_HOME"), rad_home.as_os_str().to_owned()),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        env.push(("HOME".into(), home));
    }
    if let Some(socket) = &launch.ssh_auth_sock {
        env.push(("SSH_AUTH_SOCK".into(), socket.as_os_str().to_owned()));
    }
    if let Some(term) = std::env::var_os("TERM") {
        env.push(("TERM".into(), term));
    }
    env.extend(launch.env.iter().filter(|(key, _)| key != "PATH").cloned());
    env
}

/// Which model the harness says served the launch. Claude Code names it in
/// its first `system` `init` event; Codex names none.
#[must_use]
pub fn served_model(stdout_jsonl: &str, harness: Harness, requested: &str) -> ServedModel {
    if harness == Harness::Codex {
        return ServedModel::Unconfirmed;
    }
    let served = stdout_jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "system" && event["subtype"] == "init")
        .and_then(|init| init["model"].as_str().map(String::from));
    match served {
        Some(model) if model == requested => ServedModel::Confirmed { model },
        Some(model) => ServedModel::Mismatch { model },
        None => ServedModel::Unconfirmed,
    }
}

/// The harness's closing message: Codex's `last-message.txt`, or the text
/// of Claude Code's last `result` event. Empty when it left none.
pub(super) fn last_message(dir: &Path, harness: Harness, stdout_jsonl: &str) -> Result<String> {
    match harness {
        Harness::Codex => {
            let path = dir.join(CODEX_LAST_MESSAGE);
            match fs::read_to_string(&path) {
                Ok(message) => Ok(message),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(error) => Err(Error::new(format!(
                    "cannot read {}: {error}",
                    path.display()
                ))),
            }
        }
        Harness::Claude => Ok(stdout_jsonl
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|event| event["type"] == "result" && event["result"].is_string())
            .and_then(|event| event["result"].as_str().map(String::from))
            .unwrap_or_default()),
    }
}

/// Removes the `*.lock` files under the worktree's Git directory and its
/// common directory, which a worker terminated mid-command leaves behind;
/// returns what it removed, in order.
///
/// # Errors
///
/// Fails when Git cannot name the directories or a lock cannot be removed.
pub fn clear_stale_git_locks(worktree: &Path) -> Result<Vec<PathBuf>> {
    let output = process::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args([
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
            ]),
        process::LOCAL,
    )
    .context(|| format!("cannot run git in {}", worktree.display()))?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "cannot find the Git directories of {}: {}",
            worktree.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut locks = BTreeSet::new();
    for dir in String::from_utf8_lossy(&output.stdout).lines() {
        collect_locks(Path::new(dir), &mut locks)?;
    }
    for lock in &locks {
        match fs::remove_file(lock) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::new(format!(
                    "cannot remove {}: {error}",
                    lock.display()
                )));
            }
        }
    }
    Ok(locks.into_iter().collect())
}

fn collect_locks(dir: &Path, locks: &mut BTreeSet<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(dir).context(|| format!("cannot read {}", dir.display()))?;
    for entry in entries {
        let entry = entry.context(|| format!("cannot read {}", dir.display()))?;
        let kind = entry
            .file_type()
            .context(|| format!("cannot read {}", entry.path().display()))?;
        let path = entry.path();
        if kind.is_dir() {
            collect_locks(&path, locks)?;
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == "lock")
        {
            locks.insert(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_names_the_model_in_its_first_init_event() {
        let stream = concat!(
            "not json\n",
            "{\"type\":\"system\",\"subtype\":\"hook\",\"model\":\"m-hook\"}\n",
            "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m-one\"}\n",
            "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m-two\"}\n",
        );
        assert_eq!(
            served_model(stream, Harness::Claude, "m-one"),
            ServedModel::Confirmed {
                model: "m-one".into()
            }
        );
        assert_eq!(
            served_model(stream, Harness::Claude, "m-two"),
            ServedModel::Mismatch {
                model: "m-one".into()
            }
        );
        assert_eq!(
            served_model("", Harness::Claude, "m-one"),
            ServedModel::Unconfirmed
        );
        assert_eq!(
            served_model(stream, Harness::Codex, "m-one"),
            ServedModel::Unconfirmed
        );
    }

    #[test]
    fn locks_in_a_worktrees_own_and_common_git_directories_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.org")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.org")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        let main = dir.path().join("main");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "--quiet", "--initial-branch", "main"]);
        git(&main, &["commit", "--quiet", "--allow-empty", "-m", "One"]);
        let tree = dir.path().join("tree");
        git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "work",
                tree.to_str().unwrap(),
            ],
        );
        let common = main.join(".git");
        let planted = [
            common.join("worktrees").join("tree").join("index.lock"),
            common.join("refs").join("heads").join("work.lock"),
            common.join("config.lock"),
        ];
        for lock in &planted {
            fs::write(lock, "").unwrap();
        }
        let kept = common.join("refs").join("heads").join("work");
        let mut expected = planted.to_vec();
        expected.sort();
        assert_eq!(clear_stale_git_locks(&tree).unwrap(), expected);
        assert!(planted.iter().all(|lock| !lock.exists()));
        assert!(kept.is_file());
        assert_eq!(clear_stale_git_locks(&tree).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_closing_message_is_the_last_result_event() {
        let dir = tempfile::tempdir().unwrap();
        let stream = "{\"type\":\"result\",\"result\":\"first\"}\n{\"type\":\"result\",\"result\":\"last\"}\n";
        assert_eq!(
            last_message(dir.path(), Harness::Claude, stream).unwrap(),
            "last"
        );
        assert_eq!(
            last_message(dir.path(), Harness::Codex, stream).unwrap(),
            ""
        );
        fs::write(dir.path().join(CODEX_LAST_MESSAGE), "codex said").unwrap();
        assert_eq!(
            last_message(dir.path(), Harness::Codex, "").unwrap(),
            "codex said"
        );
    }
}
