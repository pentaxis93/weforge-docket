//! The Sync stage: the ledger and every served repository brought up to date
//! from the network, and the open issues of each noted.

use super::Run;
use crate::config::{Config, Repository};
use crate::error::{Context, Error, Result};
use crate::forge::IssueState;
use crate::ledger::records::{RunJournal, Stage};
use crate::process;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Fetches the ledger and each served repository, clones the ones the work
/// area lacks and notes the open issues of each.
///
/// # Errors
///
/// Returns the first failure of `rad`, Git or the file system.
pub fn run(r: &mut Run) -> Result<()> {
    let mut notes = Vec::new();
    for repository in &r.config.repositories {
        r.check_interrupt()?;
        r.rad.sync_fetch(&repository.rid)?;
        let clone = clone_path(&r.config, repository);
        if !clone.exists() {
            let repos = r.config.work.join("repos");
            std::fs::create_dir_all(&repos)
                .context(|| format!("cannot create {}", repos.display()))?;
            r.rad.clone(&repository.rid, &clone)?;
        }
        r.guards.arm(&clone)?;
        fetch_remote(r, &clone)?;
        let mut open = Vec::new();
        let mut sub_issues = Vec::new();
        for id in r.rad.issue_ids(&repository.rid)? {
            let issue = r.rad.issue(&repository.rid, &id)?;
            if issue.state == IssueState::Open {
                if issue.is_sub_issue() {
                    sub_issues.push(id.clone());
                }
                open.push(id);
            }
        }
        notes.push(open_note(&repository.name, &open));
        notes.push(sub_issue_note(&repository.name, &sub_issues));
    }
    r.rad.sync_fetch(&r.ledger_git.rid()?)?;
    r.ledger_git.fetch()?;
    if r.ledger_git.fast_forward()? {
        notes.push("the ledger moved forward to the network's".to_string());
    }
    r.finish_stage(Stage::Sync, notes)
}

/// Where the works keeps its clone of `repository`.
#[must_use]
pub fn clone_path(config: &Config, repository: &Repository) -> PathBuf {
    config.work.join("repos").join(&repository.name)
}

/// The note that lists a repository's open issues, which
/// [`noted_open_issues`] reads back.
fn open_note(name: &str, open: &[String]) -> String {
    if open.is_empty() {
        format!("{name}: no open issues")
    } else {
        format!("{name}: open issues {}", open.join(" "))
    }
}

/// The open issues of the repository named `name` as this run's Sync stage
/// listed them; `None` when it listed none for it, as when it failed first.
#[must_use]
pub fn noted_open_issues(journal: &RunJournal, name: &str) -> Option<Vec<String>> {
    let sync = journal
        .stages
        .iter()
        .find(|done| done.stage == Stage::Sync)?;
    let listing = format!("{name}: open issues ");
    sync.notes.iter().find_map(|note| {
        if *note == open_note(name, &[]) {
            Some(Vec::new())
        } else {
            let ids = note.strip_prefix(&listing)?;
            Some(ids.split_whitespace().map(str::to_string).collect())
        }
    })
}

/// The note that lists parts worked from their home, while the open list
/// continues to include them for reconciliation and open issue counts.
fn sub_issue_note(name: &str, ids: &[String]) -> String {
    if ids.is_empty() {
        format!("{name}: no sub-issues")
    } else {
        format!("{name}: sub-issues {}", ids.join(" "))
    }
}

/// The sub-issues of the repository named `name` as this run's Sync stage
/// listed them; `None` when it did not list sub-issues for that repository.
#[must_use]
pub fn noted_sub_issues(journal: &RunJournal, name: &str) -> Option<Vec<String>> {
    let sync = journal
        .stages
        .iter()
        .find(|done| done.stage == Stage::Sync)?;
    let listing = format!("{name}: sub-issues ");
    sync.notes.iter().find_map(|note| {
        if *note == sub_issue_note(name, &[]) {
            Some(Vec::new())
        } else {
            let ids = note.strip_prefix(&listing)?;
            Some(ids.split_whitespace().map(str::to_string).collect())
        }
    })
}

/// `git fetch rad` in the clone, as the loop.
pub(super) fn fetch_remote(r: &Run, clone: &Path) -> Result<()> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["fetch", "--quiet", "rad"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("RAD_HOME", &r.rad.rad_home)
            .envs(r.rad.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null()),
        process::NETWORK,
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::records::{FORMAT_VERSION, StageResult};
    use time::OffsetDateTime;
    use time::macros::date;

    fn journal(notes: &[String]) -> RunJournal {
        let now = OffsetDateTime::now_utc();
        RunJournal {
            format_version: FORMAT_VERSION,
            date: date!(2026 - 10 - 24),
            started_at: now,
            deadline_at: now,
            stages: vec![StageResult {
                stage: Stage::Sync,
                completed_at: now,
                notes: notes.to_vec(),
            }],
            launches: Vec::new(),
            completions: Vec::new(),
            unfinished: Vec::new(),
            due_deferrals: Vec::new(),
            unknown_answers: Vec::new(),
            notices: Vec::new(),
            environment: Vec::new(),
            measurements: None,
            complete: false,
            folded_into: None,
        }
    }

    #[test]
    fn the_open_issues_noted_for_a_repository_read_back() {
        let open = ["a1".to_string(), "b2".to_string()];
        let noted = journal(&[
            open_note("weforge", &open),
            open_note("weforge-x", &[]),
            "the ledger moved forward to the network's".to_string(),
        ]);
        assert_eq!(noted_open_issues(&noted, "weforge"), Some(open.to_vec()));
        assert_eq!(noted_open_issues(&noted, "weforge-x"), Some(Vec::new()));
        assert_eq!(noted_open_issues(&noted, "other"), None);
        assert_eq!(
            noted_open_issues(&journal(&["failed: no network".to_string()]), "weforge"),
            None
        );
    }

    #[test]
    fn the_sub_issues_noted_for_a_repository_read_back() {
        let noted = journal(&[
            "weforge: open issues a1 b2 c3".to_string(),
            "weforge: sub-issues a1 b2".to_string(),
            "weforge-x: no sub-issues".to_string(),
        ]);
        assert_eq!(
            noted_sub_issues(&noted, "weforge"),
            Some(vec!["a1".to_string(), "b2".to_string()])
        );
        assert_eq!(noted_sub_issues(&noted, "weforge-x"), Some(Vec::new()));
        assert_eq!(noted_sub_issues(&noted, "other"), None);
        assert_eq!(
            noted_sub_issues(&journal(&["failed: no network".to_string()]), "weforge"),
            None
        );
        assert_eq!(
            noted_sub_issues(&journal(&[open_note("weforge", &[])]), "weforge"),
            None
        );
    }
}
