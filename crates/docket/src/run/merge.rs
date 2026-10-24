//! The works' own merge: the target branch fast-forwarded to a reviewed patch
//! head by a push the workers' pre-push hook does not see, and the forge read
//! back to confirm it.

use crate::error::{Context, Error, Result};
use crate::forge::{PatchStatus, Rad};
use crate::launch::guards::UNGUARDED_HOOKS;
use crate::process;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// What the push to the target branch came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pushed {
    /// The target branch points at the head.
    Done,
    /// The forge refused the push, for the reason it gave.
    Refused(String),
    /// The target branch holds a commit the head does not contain, so it
    /// cannot be fast-forwarded to the head.
    TargetMoved { target_head: String },
}

/// Fast-forwards `target` on the clone's `rad` remote to `head`:
/// `git -c core.hooksPath=/var/empty push -o no-sync rad <head>:refs/heads/<target>`,
/// as the loop. A target that already points at `head` is not pushed to,
/// since Git can kill a push with nothing to update before its push options
/// are sent.
///
/// # Errors
///
/// Returns the failure to run Git, or to fetch or read the remote.
pub fn fast_forward(rad: &Rad, clone: &Path, head: &str, target: &str) -> Result<Pushed> {
    run(rad, clone, &["fetch", "--quiet", "rad"])?;
    let Some(current) = remote_head(rad, clone, target)? else {
        return Err(Error::new(format!(
            "the rad remote of {} has no branch {target}",
            clone.display()
        )));
    };
    if current == head {
        return Ok(Pushed::Done);
    }
    if !contains(rad, clone, head, &current)? {
        return Ok(Pushed::TargetMoved {
            target_head: current,
        });
    }
    let refspec = format!("{head}:refs/heads/{target}");
    let pushed = output(
        rad,
        clone,
        &["push", "--quiet", "-o", "no-sync", "rad", &refspec],
    )?;
    if pushed.status.success() {
        return Ok(Pushed::Done);
    }
    // The target may have moved between the read and the push.
    match remote_head(rad, clone, target)? {
        Some(now) if now == head => Ok(Pushed::Done),
        Some(now) if now != current => {
            run(rad, clone, &["fetch", "--quiet", "rad"])?;
            if contains(rad, clone, head, &now)? {
                Ok(Pushed::Refused(reasons(&pushed)))
            } else {
                Ok(Pushed::TargetMoved { target_head: now })
            }
        }
        _ => Ok(Pushed::Refused(reasons(&pushed))),
    }
}

/// Whether the forge shows the merge: the patch recorded as merged as
/// `head`, and the clone's `rad` remote holding `head` on `target`.
///
/// # Errors
///
/// Returns the failure to read the patch or the remote.
pub fn confirmed(
    rad: &Rad,
    clone: &Path,
    rid: &str,
    patch: &str,
    head: &str,
    target: &str,
) -> Result<bool> {
    let merged = matches!(
        rad.patch(rid, patch)?.status,
        PatchStatus::Merged { ref commit, .. } if commit == head
    );
    Ok(merged && landed(rad, clone, head, target)?)
}

/// Whether `target` on the clone's `rad` remote holds `head`: it points at
/// `head`, or at a commit that descends from it, as once another delegate
/// has merged after it.
///
/// # Errors
///
/// Returns the failure to fetch or read the remote.
pub fn landed(rad: &Rad, clone: &Path, head: &str, target: &str) -> Result<bool> {
    let Some(current) = remote_head(rad, clone, target)? else {
        return Ok(false);
    };
    if current == head {
        return Ok(true);
    }
    run(rad, clone, &["fetch", "--quiet", "rad"])?;
    contains(rad, clone, &current, head)
}

/// The commit `target` points at on the clone's `rad` remote, `None` when
/// the remote has no such branch.
fn remote_head(rad: &Rad, clone: &Path, target: &str) -> Result<Option<String>> {
    let listed = run(
        rad,
        clone,
        &["ls-remote", "rad", &format!("refs/heads/{target}")],
    )?;
    Ok(listed.split_whitespace().next().map(str::to_string))
}

/// Whether `commit` is `head` or one of its ancestors.
fn contains(rad: &Rad, clone: &Path, head: &str, commit: &str) -> Result<bool> {
    let args = ["merge-base", "--is-ancestor", commit, head];
    let checked = output(rad, clone, &args)?;
    match checked.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failure(clone, &args, &checked)),
    }
}

/// Git in `clone` as the loop, with the workers' hooks out of the way.
fn output(rad: &Rad, clone: &Path, args: &[&str]) -> Result<Output> {
    process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .arg("-c")
            .arg(format!("core.hooksPath={UNGUARDED_HOOKS}"))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("RAD_HOME", &rad.rad_home)
            .envs(rad.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null()),
        process::git_limit(args),
    )
    .context(|| format!("cannot run git in {}", clone.display()))
}

fn run(rad: &Rad, clone: &Path, args: &[&str]) -> Result<String> {
    let output = output(rad, clone, args)?;
    if !output.status.success() {
        return Err(failure(clone, args, &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn failure(clone: &Path, args: &[&str], output: &Output) -> Error {
    Error::new(format!(
        "git {} in {} failed ({}): {}",
        args.join(" "),
        clone.display(),
        output.status,
        reasons(output)
    ))
}

/// What Git and the remote helper printed, both streams.
fn reasons(output: &Output) -> String {
    [&output.stderr, &output.stdout]
        .into_iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_string())
        .filter(|reason| !reason.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
