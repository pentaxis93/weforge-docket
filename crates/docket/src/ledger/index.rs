//! The ledger's index page: the current state at a glance, rendered from the
//! records for a reader who opens the ledger on weforge.build.

use super::records::{DATE_FORMAT, Outcome, RecordStatus, RunJournal};
use super::store::Ledger;
use crate::config::Config;
use crate::error::Result;
use crate::run::revisit;
use std::fmt::Write;

/// The index: the served repositories, the escalations that still take an
/// answer, the deferred issues with the conditions that bring them back, the
/// last run's date and whether it completed every stage, and a link to its
/// briefing.
///
/// # Errors
///
/// Returns the failure to read the ledger.
///
/// # Panics
///
/// Never: a date formats as year-month-day.
pub fn render_index(ledger: &Ledger, config: &Config, last: &RunJournal) -> Result<String> {
    let date = last
        .date
        .format(DATE_FORMAT)
        .expect("a date formats as year-month-day");
    let completed = if last.unfinished.is_empty() {
        "completed every stage"
    } else {
        "did not complete every stage"
    };
    let mut text = format!(
        "# The docket ledger\n\nLast run: {date}, {completed}. \
         Latest briefing: [{date}](briefings/{date}.md).\n\n## Served repositories\n\n"
    );
    for repository in &config.repositories {
        let _ = writeln!(text, "- {} (`{}`)", repository.name, repository.rid);
    }
    text.push_str("\n## Open escalations\n\n");
    let mut empty = true;
    for escalation in ledger.escalations()? {
        if escalation.status.awaits_answer() {
            empty = false;
            bullet(
                &mut text,
                &format!("`{}`: {}", escalation.id, escalation.decision),
            );
        }
    }
    none_if(&mut text, empty);
    text.push_str("\n## Deferred issues\n\n");
    let mut empty = true;
    for repository in &config.repositories {
        for record in ledger.triages(&repository.rid)? {
            if let (RecordStatus::Open, Some(Outcome::Defer { revisit, .. })) =
                (record.status, &record.outcome)
            {
                empty = false;
                bullet(
                    &mut text,
                    &format!(
                        "{} {} {}: {}",
                        repository.name,
                        crate::run::triage::short(&record.issue),
                        record.title,
                        revisit::describe(revisit)
                    ),
                );
            }
        }
    }
    none_if(&mut text, empty);
    Ok(text)
}

/// Writes `None.` when a list had no entries.
fn none_if(text: &mut String, empty: bool) {
    if empty {
        text.push_str("None.\n");
    }
}

/// Writes `item` as one list entry: its continuation lines are indented, so
/// an item of several lines does not break the list.
pub(crate) fn bullet(text: &mut String, item: &str) {
    let mut lines = item.trim().lines();
    let _ = writeln!(text, "- {}", lines.next().unwrap_or_default().trim_end());
    for line in lines {
        if line.trim().is_empty() {
            text.push('\n');
        } else {
            let _ = writeln!(text, "  {}", line.trim_end());
        }
    }
}
