//! Launching one worker: its harness on its tier's model, confined by the
//! guards, ended at its timeout, relaunched once when it crashes, and failed
//! when its shells would bypass the shim or the harness served another model
//! than the tier asks for.

mod attempt;
pub mod bindings;
pub mod guards;

pub use attempt::{clear_stale_git_locks, served_model};

use crate::catalog::{Binding, Role};
use crate::error::{Error, Result};
use crate::ledger::records::{LaunchRecord, ServedModel};
use crate::tools;
use agent_launch::{ExitFacts, Interrupt};
use attempt::{Attempt, Ended};
use guards::Guards;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One worker to launch.
#[derive(Clone, Debug)]
pub struct Launch {
    pub role: Role,
    pub binding: Binding,
    /// Where the worker runs: a clone or worktree the guards have armed.
    pub cwd: PathBuf,
    pub prompt: String,
    /// The session directory, holding the staged `tools.json`; each attempt
    /// gets a directory in it.
    pub session: PathBuf,
    /// Variables added to the worker's environment after the works' own. A
    /// `PATH` here is the one the shim is put in front of.
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
    /// The issue the launch is for, for its record.
    pub issue: Option<String>,
    pub guards: Guards,
    /// The ssh-agent socket holding the loop's key, when one is configured.
    pub ssh_auth_sock: Option<PathBuf>,
}

/// How a launch ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Finished {
    Done {
        last_message: String,
        served: ServedModel,
    },
    Failed {
        reason: String,
    },
    /// The worker reached its timeout and was terminated.
    Stopped {
        after: Duration,
    },
}

/// What one attempt settled: the launch's end, or a crash that may be
/// relaunched.
enum Settled {
    Finished(Finished),
    Crashed(String),
}

/// Launches the worker, and once more when the first attempt crashes,
/// appending a record of each attempt to `record`.
///
/// # Errors
///
/// Fails when an attempt cannot be prepared or launched, and when the run's
/// `interrupt` ends the worker.
pub fn run(
    launch: &Launch,
    dispatch: &Path,
    interrupt: &Interrupt,
    record: &mut Vec<LaunchRecord>,
) -> Result<Finished> {
    if let Settled::Finished(finished) = settle(launch, 1, dispatch, interrupt, record)? {
        return Ok(finished);
    }
    match settle(launch, 2, dispatch, interrupt, record)? {
        Settled::Finished(finished) => Ok(finished),
        Settled::Crashed(mut reason) => {
            if !tools::started(&launch.session) {
                reason.push_str("; the tool server was never initialized");
            }
            Ok(Finished::Failed { reason })
        }
    }
}

fn settle(
    launch: &Launch,
    number: u32,
    dispatch: &Path,
    interrupt: &Interrupt,
    record: &mut Vec<LaunchRecord>,
) -> Result<Settled> {
    let attempt = attempt::run(launch, number, dispatch, interrupt)?;
    let stdout =
        std::fs::read_to_string(attempt.dir.join(agent_launch::STDOUT)).unwrap_or_default();
    let binding = &launch.binding;
    let served = served_model(&stdout, binding.harness, &binding.model);
    let mut keep = |outcome: &str| {
        record.push(LaunchRecord {
            role: launch.role.name().to_string(),
            tier: binding.tier.clone(),
            harness: binding.harness.program().to_string(),
            model: binding.model.clone(),
            served_model: served.clone(),
            issue: launch.issue.clone(),
            attempt_dir: attempt.dir.clone(),
            outcome: outcome.to_string(),
            seconds: attempt.elapsed.as_secs(),
        });
    };
    let Attempt { ended, elapsed, .. } = &attempt;
    let facts = match ended {
        Ended::Interrupted(signal) => {
            keep(&format!("interrupted by signal {signal}"));
            clear_stale_git_locks(&launch.cwd)?;
            return Err(Error::new(format!(
                "the {} worker was ended by signal {signal}",
                launch.role.name()
            )));
        }
        Ended::TimedOut => {
            keep("stopped at its timeout");
            clear_stale_git_locks(&launch.cwd)?;
            return Ok(Settled::Finished(Finished::Stopped { after: *elapsed }));
        }
        Ended::Unguarded(reason) => {
            keep(reason);
            return Ok(Settled::Finished(Finished::Failed {
                reason: reason.clone(),
            }));
        }
        Ended::Exited(facts) => facts,
    };
    if let ServedModel::Mismatch { model } = &served {
        let reason = format!(
            "the harness served {model} for tier {}, which asks for {}",
            binding.tier, binding.model
        );
        keep(&reason);
        return Ok(Settled::Finished(Finished::Failed { reason }));
    }
    if let Some(reason) = crash(facts) {
        keep(&reason);
        return Ok(Settled::Crashed(reason));
    }
    keep("done");
    let last_message = attempt::last_message(&attempt.dir, binding.harness, &stdout)?;
    Ok(Settled::Finished(Finished::Done {
        last_message,
        served,
    }))
}

/// Why an exit counts as a crash, or `None` for a clean one.
fn crash(facts: &ExitFacts) -> Option<String> {
    match (facts.code, facts.signal) {
        (Some(0), _) => None,
        (Some(code), _) => Some(format!("the worker exited with status {code}")),
        (None, Some(signal)) => Some(format!("the worker was killed by signal {signal}")),
        (None, None) => Some("the worker's exit status is unknown".to_string()),
    }
}
