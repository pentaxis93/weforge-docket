//! The Brief stage: the morning briefing and the ledger's index rendered from
//! the ledger, committed, pushed and announced.

use super::Run;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::forge::Rad;
use crate::ledger::git::LedgerGit;
use crate::ledger::git::Published;
use crate::ledger::records::{DATE_FORMAT, Escalation, EscalationStatus, RunJournal, Stage};
use std::fmt::Write;
use std::fs;
use time::Date;

const NONE: &str = "None.";

/// Renders and writes the briefing and the index, records the stage and puts
/// the ledger on the network. Returns why the ledger could not be put there,
/// when it could not.
///
/// # Errors
///
/// Returns the failure to render, write or commit.
pub fn run(r: &mut Run) -> Result<Option<String>> {
    let briefing = render(&r.journal, &r.ledger.escalations()?);
    r.ledger.write_briefing(r.date, &briefing)?;
    r.ledger.write_index(&index(r)?)?;
    r.journal.complete = true;
    r.finish_stage(Stage::Brief, vec!["rendered the briefing".to_string()])?;
    Ok(deliver(&r.rad, &r.ledger_git, &r.config))
}

/// The briefing: a header line and the six sections in their fixed order.
fn render(journal: &RunJournal, escalations: &[Escalation]) -> String {
    let standing: Vec<_> = escalations
        .iter()
        .filter(|escalation| escalation.status == EscalationStatus::Standing)
        .collect();
    let mut text = format!(
        "# Briefing for {}\n\nStanding escalations: {}. Unfinished work: {}.\n",
        journal.date.format(DATE_FORMAT).unwrap_or_default(),
        standing.len(),
        journal.unfinished.len()
    );
    section(
        &mut text,
        "Routine changes completed",
        journal
            .completions
            .iter()
            .map(|done| {
                format!(
                    "{} issue {}: patch {}, merged as {}, delivery {}",
                    done.rid, done.issue, done.patch, done.commit, done.delivery
                )
            })
            .collect(),
    );
    section(
        &mut text,
        "Escalations",
        standing
            .iter()
            .map(|escalation| format!("`{}`: {}", escalation.id, escalation.decision))
            .collect(),
    );
    section(
        &mut text,
        "Deferrals that came due",
        journal.due_deferrals.clone(),
    );
    section(
        &mut text,
        "Work the loop could not finish",
        journal.unfinished.clone(),
    );
    section(&mut text, "Audit sample", Vec::new());
    section(&mut text, "Measurements", Vec::new());
    text
}

fn section(text: &mut String, heading: &str, items: Vec<String>) {
    let _ = write!(text, "\n## {heading}\n\n");
    if items.is_empty() {
        let _ = writeln!(text, "{NONE}");
    }
    for item in items {
        let _ = writeln!(text, "- {item}");
    }
}

/// The index: a link to every briefing in the ledger, newest first.
fn index(r: &Run) -> Result<String> {
    let directory = r.ledger.root().join("briefings");
    let mut days: Vec<String> = match fs::read_dir(&directory) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter_map(|name| name.strip_suffix(".md").map(str::to_string))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            return Err(Error::new(format!(
                "cannot read {}: {error}",
                directory.display()
            )));
        }
    };
    let today = day(r.date);
    if !days.contains(&today) {
        days.push(today);
    }
    days.sort_unstable_by(|a, b| b.cmp(a));
    let mut text = "# The dispatch ledger\n\n## Briefings\n\n".to_string();
    for name in days {
        let _ = writeln!(text, "- [{name}](briefings/{name}.md)");
    }
    Ok(text)
}

fn day(date: Date) -> String {
    date.format(DATE_FORMAT)
        .expect("a date formats as year-month-day")
}

/// The Brief stage's network steps: brings the network's answers in,
/// publishes the ledger and announces it and every served repository. Returns
/// why a step failed, when one did. A rerun of a finished day repeats these.
#[must_use]
pub fn deliver(rad: &Rad, ledger_git: &LedgerGit, config: &Config) -> Option<String> {
    let rid = match ledger_git.rid() {
        Ok(rid) => rid,
        Err(error) => return Some(format!("cannot name the ledger: {error}")),
    };
    if let Err(error) = rad.sync_fetch(&rid) {
        return Some(format!("cannot fetch the ledger {rid}: {error}"));
    }
    match ledger_git.publish() {
        Ok(Published::Pushed { .. }) => {}
        Ok(Published::Conflict { paths }) => {
            return Some(format!(
                "the ledger {rid} conflicts with the network's in {}; nothing was pushed",
                paths.join(", ")
            ));
        }
        Err(error) => return Some(format!("cannot push the ledger {rid}: {error}")),
    }
    let served = config.repositories.iter().map(|repo| repo.rid.as_str());
    let failures: Vec<String> = std::iter::once(rid.as_str())
        .chain(served)
        .filter_map(|rid| {
            rad.sync_announce(rid)
                .err()
                .map(|error| format!("cannot announce {rid}: {error}"))
        })
        .collect();
    (!failures.is_empty()).then(|| failures.join("\n"))
}
