//! The Sync stage: the ledger and every served repository brought up to date
//! from the network, and the open issues of each noted.

use super::Run;
use crate::error::{Context, Error, Result};
use crate::forge::IssueState;
use crate::ledger::records::Stage;
use std::path::Path;
use std::process::{Command, Stdio};

/// Fetches the ledger and each served repository, clones the ones the work
/// area lacks and notes the open issues of each.
///
/// # Errors
///
/// Returns the first failure of `rad`, Git or the file system.
pub fn run(r: &mut Run) -> Result<()> {
    let mut notes = Vec::new();
    let repos = r.config.work.join("repos");
    for repository in &r.config.repositories {
        r.check_interrupt()?;
        r.rad.sync_fetch(&repository.rid)?;
        let clone = repos.join(&repository.name);
        if !clone.exists() {
            std::fs::create_dir_all(&repos)
                .context(|| format!("cannot create {}", repos.display()))?;
            r.rad.clone(&repository.rid, &clone)?;
        }
        r.guards.arm(&clone)?;
        fetch_remote(r, &clone)?;
        let mut open = Vec::new();
        for id in r.rad.issue_ids(&repository.rid)? {
            if r.rad.issue(&repository.rid, &id)?.state == IssueState::Open {
                open.push(id);
            }
        }
        notes.push(if open.is_empty() {
            format!("{}: no open issues", repository.name)
        } else {
            format!("{}: open issues {}", repository.name, open.join(" "))
        });
    }
    r.rad.sync_fetch(&r.ledger_git.rid()?)?;
    r.ledger_git.fetch()?;
    if r.ledger_git.fast_forward()? {
        notes.push("the ledger moved forward to the network's".to_string());
    }
    r.finish_stage(Stage::Sync, notes)
}

/// `git fetch rad` in the clone, as the loop.
fn fetch_remote(r: &Run, clone: &Path) -> Result<()> {
    let output = Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(["fetch", "--quiet", "rad"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("RAD_HOME", &r.rad.rad_home)
        .envs(r.rad.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .output()
        .context(|| format!("cannot run git in {}", clone.display()))?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "git fetch rad in {} failed ({}): {}",
            clone.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}
