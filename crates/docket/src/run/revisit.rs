//! Revisit conditions: the facts about the repositories that bring a deferred
//! issue back to triage, written as the answering guide writes them and
//! checked without judgment.

use super::Run;
use super::sync;
use crate::error::{Context, Error, Result};
use crate::forge::{IssueState, PatchStatus};
use crate::ledger::records::{DATE_FORMAT, Revisit};
use crate::process;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use time::Date;

/// The forms a condition is written in, for a reader who got one wrong.
const FORMS: &str = "after YYYY-MM-DD, issue-solved <rid> <issue>, patch-merged <rid> <patch>, \
                     release-at-least <rid> <version> or path-changed <rid> <path> <commit>";

/// Whether the condition holds on `today`, from the repositories' state:
/// the issue or patch as the forge shows it, and the tags and files of the
/// works' clone at `rad/<target>`.
///
/// # Errors
///
/// Returns the failure to read the forge or the clone, or that the
/// condition names a repository the loop does not serve where it needs the
/// clone, or a version that is not `MAJOR.MINOR.PATCH`.
pub fn met(revisit: &Revisit, r: &Run, today: Date) -> Result<bool> {
    match revisit {
        Revisit::After { date } => Ok(today >= *date),
        Revisit::IssueSolved { rid, issue } => {
            Ok(r.rad.issue(rid, issue)?.state == IssueState::Solved)
        }
        Revisit::PatchMerged { rid, patch } => Ok(matches!(
            r.rad.patch(rid, patch)?.status,
            PatchStatus::Merged { .. }
        )),
        Revisit::ReleaseAtLeast { rid, version } => {
            let least = version_of(version)
                .ok_or_else(|| Error::new(format!("version {version} is not MAJOR.MINOR.PATCH")))?;
            let (clone, target) = served_clone(r, rid)?;
            let output = git(&clone, &["tag", "--merged", &target])?;
            if !output.status.success() {
                return Err(failure(&clone, "tag", &output));
            }
            Ok(String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(tag_version)
                .any(|tagged| tagged >= least))
        }
        Revisit::PathChanged { rid, path, since } => {
            let (clone, target) = served_clone(r, rid)?;
            let output = git(&clone, &["diff", "--quiet", since, &target, "--", path])?;
            match output.status.code() {
                Some(0) => Ok(false),
                Some(1) => Ok(true),
                _ => Err(failure(&clone, "diff", &output)),
            }
        }
    }
}

/// Whether the works' clone of the served repository `rid` holds no tag
/// reachable from `rad/<target>`, so that no `release-at-least` condition on
/// it can hold.
///
/// # Errors
///
/// Returns the failure to read the clone, or that the loop does not serve
/// `rid`.
pub fn untagged(r: &Run, rid: &str) -> Result<bool> {
    let (clone, target) = served_clone(r, rid)?;
    let output = git(&clone, &["tag", "--merged", &target])?;
    if !output.status.success() {
        return Err(failure(&clone, "tag", &output));
    }
    Ok(output.stdout.iter().all(u8::is_ascii_whitespace))
}

/// Reads a condition in the answering guide's syntax.
///
/// # Errors
///
/// Returns the problem: a form that is not one of the five, a date that is
/// not `YYYY-MM-DD`, a repository that is not a RID, or a version that is
/// not `MAJOR.MINOR.PATCH`.
pub fn parse_condition(text: &str) -> std::result::Result<Revisit, String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let rid = |word: &str| {
        if word
            .strip_prefix("rad:")
            .is_some_and(|rest| !rest.is_empty())
        {
            Ok(word.to_string())
        } else {
            Err(format!(
                "revisit \"{text}\": {word} is not a repository RID (rad:…)"
            ))
        }
    };
    match words.as_slice() {
        ["after", date] => Date::parse(date, DATE_FORMAT)
            .map(|date| Revisit::After { date })
            .map_err(|_| format!("revisit \"{text}\": {date} is not a date YYYY-MM-DD")),
        ["issue-solved", repository, issue] => Ok(Revisit::IssueSolved {
            rid: rid(repository)?,
            issue: (*issue).to_string(),
        }),
        ["patch-merged", repository, patch] => Ok(Revisit::PatchMerged {
            rid: rid(repository)?,
            patch: (*patch).to_string(),
        }),
        ["release-at-least", repository, version] => {
            if version_of(version).is_none() {
                return Err(format!(
                    "revisit \"{text}\": {version} is not a version MAJOR.MINOR.PATCH"
                ));
            }
            Ok(Revisit::ReleaseAtLeast {
                rid: rid(repository)?,
                version: (*version).to_string(),
            })
        }
        ["path-changed", repository, path, since] => Ok(Revisit::PathChanged {
            rid: rid(repository)?,
            path: (*path).to_string(),
            since: (*since).to_string(),
        }),
        _ => Err(format!("revisit \"{text}\" is not one of {FORMS}")),
    }
}

/// The condition in the syntax [`parse_condition`] reads.
///
/// # Panics
///
/// Never: every date formats as `YYYY-MM-DD`.
#[must_use]
pub fn describe(revisit: &Revisit) -> String {
    match revisit {
        Revisit::After { date } => format!(
            "after {}",
            date.format(DATE_FORMAT)
                .expect("a date formats as year-month-day")
        ),
        Revisit::IssueSolved { rid, issue } => format!("issue-solved {rid} {issue}"),
        Revisit::PatchMerged { rid, patch } => format!("patch-merged {rid} {patch}"),
        Revisit::ReleaseAtLeast { rid, version } => format!("release-at-least {rid} {version}"),
        Revisit::PathChanged { rid, path, since } => {
            format!("path-changed {rid} {path} {since}")
        }
    }
}

/// `MAJOR.MINOR.PATCH`, with an optional leading `v`, as numbers.
fn version_of(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.').map(|part| {
        if !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) {
            part.parse::<u64>().ok()
        } else {
            None
        }
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// The version a tag names: its last `-`-separated segment, so that
/// `weforge-v1.4.0` names 1.4.0 and `v1.4.0-rc1` names none.
fn tag_version(tag: &str) -> Option<(u64, u64, u64)> {
    version_of(tag.trim().rsplit('-').next()?)
}

/// The works' clone of the served repository `rid` and its `rad/<target>`.
fn served_clone(r: &Run, rid: &str) -> Result<(PathBuf, String)> {
    let repository = r
        .config
        .repositories
        .iter()
        .find(|repository| repository.rid == rid)
        .ok_or_else(|| {
            Error::new(format!(
                "{rid} is not a repository the loop serves, so it has no clone to check"
            ))
        })?;
    Ok((
        sync::clone_path(&r.config, repository),
        format!("rad/{}", repository.target),
    ))
}

fn git(clone: &std::path::Path, args: &[&str]) -> Result<Output> {
    process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null()),
        process::git_limit(args),
    )
    .context(|| format!("cannot run git in {}", clone.display()))
}

fn failure(clone: &std::path::Path, command: &str, output: &Output) -> Error {
    Error::new(format!(
        "git {command} in {} failed ({}): {}",
        clone.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn a_tag_names_the_version_of_its_last_segment() {
        assert_eq!(tag_version("weforge-v1.4.0"), Some((1, 4, 0)));
        assert_eq!(tag_version("v2.10.3"), Some((2, 10, 3)));
        assert_eq!(tag_version("1.0.0"), Some((1, 0, 0)));
        assert_eq!(tag_version("v1.4.0-rc1"), None);
        assert_eq!(tag_version("v1.4"), None);
        assert_eq!(tag_version("v1.4.0.1"), None);
        assert_eq!(tag_version("release"), None);
        assert_eq!(tag_version("v1.+4.0"), None);
        assert!(tag_version("v1.10.0") > tag_version("v1.9.9"));
    }

    #[test]
    fn a_condition_reads_back_as_it_is_described() {
        let after = parse_condition("after 2026-12-01").unwrap();
        assert_eq!(
            after,
            Revisit::After {
                date: date!(2026 - 12 - 01)
            }
        );
        assert_eq!(describe(&after), "after 2026-12-01");
    }

    #[test]
    fn a_condition_out_of_form_names_the_forms() {
        for (text, expected) in [
            ("someday", "is not one of after YYYY-MM-DD"),
            ("after 2026-13-01", "is not a date YYYY-MM-DD"),
            ("after", "is not one of"),
            ("issue-solved z1 abc", "z1 is not a repository RID"),
            ("release-at-least rad:z1 1.4", "1.4 is not a version"),
            ("path-changed rad:z1 docs", "is not one of"),
        ] {
            let problem = parse_condition(text).unwrap_err();
            assert!(problem.contains(expected), "{text}: {problem}");
        }
    }
}
