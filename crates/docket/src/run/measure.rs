//! The run's measurements: the capacity figures the briefing prints on one
//! line each morning, from the ledger and the forge.

use super::sync::noted_open_issues;
use crate::config::{Config, STALE_DAYS};
use crate::error::{Error, Result};
use crate::forge::Rad;
use crate::ledger::Ledger;
use crate::ledger::records::{
    EscalationStatus, Measurements, Outcome, RecordStatus, RunJournal, TriageRecord, WriteKind,
};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Display;
use time::{Date, OffsetDateTime, UtcOffset};

const SECONDS_PER_HOUR: f64 = 3600.0;
const SECONDS_PER_DAY: f64 = 86_400.0;

/// The measurements of the run `journal` on `today`, over every served
/// repository's records and the forge's open issues. The forge is read only
/// through `rad`; a field that needs a read that failed is `None`.
///
/// # Errors
///
/// Returns the failure to read the ledger.
pub fn measure(
    ledger: &Ledger,
    config: &Config,
    rad: &Rad,
    journal: &RunJournal,
    today: Date,
) -> Result<Measurements> {
    let previous = ledger.journal_before(journal.date)?;
    let mut records = Vec::new();
    for repository in &config.repositories {
        records.extend(ledger.triages(&repository.rid)?);
    }
    let journals = journals_with(ledger, journal)?;
    let escalations = ledger.escalations()?;
    let open = open_issues(rad, config, journal, &records).ok();
    let counts = IssueCounts::of(open.as_deref(), &records, previous.as_ref(), today);

    let mut filings = Filings::new(rad, open.as_deref().unwrap_or_default());
    let first_triage_hours = durations(&records, &mut filings, judged, SECONDS_PER_HOUR);
    let solved_days = durations(
        &records,
        &mut filings,
        |record| {
            record.writes.iter().find_map(|write| match write.kind {
                WriteKind::Resolved { .. } => Some(write.at),
                _ => None,
            })
        },
        SECONDS_PER_DAY,
    );

    let waiting: Vec<_> = escalations
        .iter()
        .filter(|escalation| escalation.status.awaits_answer())
        .collect();
    let answer_hours: Vec<f64> = escalations
        .iter()
        .filter_map(|escalation| match escalation.status {
            EscalationStatus::Answered { applied, .. } => {
                Some(as_f64((applied - escalation.raised).whole_days()) * 24.0)
            }
            _ => None,
        })
        .collect();

    let completions = completions(&journals);
    let corrections = ledger.corrections_count()?;
    Ok(Measurements {
        open_issues: counts.open,
        triaged_within_one_run: counts.triaged_within_one_run,
        filed_this_run: counts.filed_this_run,
        stale_untriaged: counts.stale_untriaged,
        open_escalations: u32::try_from(waiting.len())
            .map_err(|_| Error::new("too many escalations to count"))?,
        oldest_escalation_days: waiting
            .iter()
            .map(|escalation| (today - escalation.raised).whole_days())
            .max(),
        median_escalation_answer_hours: median(answer_hours),
        median_filing_to_first_triage_hours: first_triage_hours,
        median_filing_to_solved_days: solved_days,
        routine_completions: completions,
        corrections,
        wrong_call_rate: (completions > 0).then(|| f64::from(corrections) / f64::from(completions)),
        incomplete_runs: u32::try_from(
            journals
                .iter()
                .filter(|other| {
                    (other.date != journal.date && !other.complete) || !other.unfinished.is_empty()
                })
                .count(),
        )
        .map_err(|_| Error::new("too many runs to count"))?,
    })
}

/// What the forge's open issues say against the records.
struct IssueCounts {
    open: Option<u32>,
    stale_untriaged: Option<u32>,
    filed_this_run: Option<u32>,
    triaged_within_one_run: Option<u32>,
}

impl IssueCounts {
    /// The counts over `open`, which is `None` when the forge could not be
    /// read. An issue is filed this run when it was opened after the previous
    /// run began, or whenever there was no previous run; one whose filing
    /// time was not read is filed this run when it was first judged then.
    fn of(
        open: Option<&[OpenIssue]>,
        records: &[TriageRecord],
        previous: Option<&RunJournal>,
        today: Date,
    ) -> IssueCounts {
        let Some(open) = open else {
            return IssueCounts {
                open: None,
                stale_untriaged: None,
                filed_this_run: None,
                triaged_within_one_run: None,
            };
        };
        let record_of = |issue: &OpenIssue| {
            records
                .iter()
                .find(|record| record.rid == issue.rid && record.issue == issue.id)
        };
        let count = |issues: &[&OpenIssue]| u32::try_from(issues.len()).ok();
        let stale: Vec<_> = open
            .iter()
            .filter(|issue| {
                issue
                    .opened_at
                    .is_some_and(|opened| age_days(today, opened) >= STALE_DAYS)
                    && record_of(issue).is_none_or(|record| record.outcome.is_none())
            })
            .collect();
        let filed: Vec<_> = open
            .iter()
            .filter(|issue| {
                let since =
                    |at: OffsetDateTime| previous.is_none_or(|previous| at > previous.started_at);
                match issue.opened_at {
                    Some(opened) => since(opened),
                    None => record_of(issue).and_then(judged).is_some_and(since),
                }
            })
            .collect();
        let triaged: Vec<_> = filed
            .iter()
            .copied()
            .filter(|issue| record_of(issue).is_some_and(|record| judged(record).is_some()))
            .collect();
        IssueCounts {
            open: u32::try_from(open.len()).ok(),
            stale_untriaged: count(&stale),
            filed_this_run: count(&filed),
            triaged_within_one_run: count(&triaged),
        }
    }
}

/// The measurements as one line of `key=value` in the order of the fields,
/// with `-` for one that is `None`.
#[must_use]
pub fn measurements_line(m: &Measurements) -> String {
    let fields = [
        ("open_issues", shown(m.open_issues)),
        ("triaged_within_one_run", shown(m.triaged_within_one_run)),
        ("filed_this_run", shown(m.filed_this_run)),
        ("stale_untriaged", shown(m.stale_untriaged)),
        ("open_escalations", m.open_escalations.to_string()),
        ("oldest_escalation_days", shown(m.oldest_escalation_days)),
        (
            "median_escalation_answer_hours",
            shown_to(m.median_escalation_answer_hours, 1),
        ),
        (
            "median_filing_to_first_triage_hours",
            shown_to(m.median_filing_to_first_triage_hours, 1),
        ),
        (
            "median_filing_to_solved_days",
            shown_to(m.median_filing_to_solved_days, 1),
        ),
        ("routine_completions", m.routine_completions.to_string()),
        ("corrections", m.corrections.to_string()),
        ("wrong_call_rate", shown_to(m.wrong_call_rate, 2)),
        ("incomplete_runs", m.incomplete_runs.to_string()),
    ];
    fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn shown(value: Option<impl Display>) -> String {
    value.map_or_else(|| "-".to_string(), |value| value.to_string())
}

fn shown_to(value: Option<f64>, places: usize) -> String {
    value.map_or_else(|| "-".to_string(), |value| format!("{value:.places$}"))
}

/// An open issue of a served repository. Its filing time is `None` for a
/// deferral whose condition is unmet, which the loop does not read until the
/// condition holds.
struct OpenIssue {
    rid: String,
    id: String,
    opened_at: Option<OffsetDateTime>,
}

/// Whether the record is a deferral still waiting: Reconcile returned every
/// deferral whose condition was met to triage, so one that stands has not
/// had its condition met this run.
fn waiting(record: &TriageRecord) -> bool {
    record.status == RecordStatus::Open && matches!(record.outcome, Some(Outcome::Defer { .. }))
}

/// Every open issue of every served repository as the Sync stage listed it.
/// The forge is read for each one but a waiting deferral.
fn open_issues(
    rad: &Rad,
    config: &Config,
    journal: &RunJournal,
    records: &[TriageRecord],
) -> Result<Vec<OpenIssue>> {
    let mut open = Vec::new();
    for repository in &config.repositories {
        let ids = noted_open_issues(journal, &repository.name).ok_or_else(|| {
            Error::new(format!(
                "the Sync stage listed no issues of {}",
                repository.name
            ))
        })?;
        for id in ids {
            let deferred = records.iter().any(|record| {
                record.rid == repository.rid && record.issue == id && waiting(record)
            });
            let opened_at = if deferred {
                None
            } else {
                Some(rad.issue(&repository.rid, &id)?.opened_at)
            };
            open.push(OpenIssue {
                rid: repository.rid.clone(),
                id,
                opened_at,
            });
        }
    }
    Ok(open)
}

/// When an issue was first filed, read from the forge once.
struct Filings<'a> {
    rad: &'a Rad,
    opened: HashMap<(String, String), Option<OffsetDateTime>>,
}

impl<'a> Filings<'a> {
    fn new(rad: &'a Rad, known: &[OpenIssue]) -> Filings<'a> {
        Filings {
            rad,
            opened: known
                .iter()
                .filter(|issue| issue.opened_at.is_some())
                .map(|issue| ((issue.rid.clone(), issue.id.clone()), issue.opened_at))
                .collect(),
        }
    }

    fn opened(&mut self, rid: &str, issue: &str) -> Option<OffsetDateTime> {
        *self
            .opened
            .entry((rid.to_string(), issue.to_string()))
            .or_insert_with(|| self.rad.issue(rid, issue).ok().map(|issue| issue.opened_at))
    }
}

/// The median, in `unit` seconds, of the time from filing to the instant
/// `until` names, over the records it names one for. `None` when no record
/// names one or a filing time could not be read.
fn durations(
    records: &[TriageRecord],
    filings: &mut Filings,
    until: impl Fn(&TriageRecord) -> Option<OffsetDateTime>,
    unit: f64,
) -> Option<f64> {
    let mut spans = Vec::new();
    for record in records {
        let Some(end) = until(record).filter(|_| !waiting(record)) else {
            continue;
        };
        let opened = filings.opened(&record.rid, &record.issue)?;
        // A judgment before the filing time is clock skew, not a wait.
        spans.push((as_f64((end - opened).whole_seconds()) / unit).max(0.0));
    }
    median(spans)
}

/// When the issue was first judged: the earliest of its prior judgments and
/// the one that stands. `None` for an issue never judged.
fn judged(record: &TriageRecord) -> Option<OffsetDateTime> {
    record
        .prior
        .iter()
        .map(|prior| prior.judged_at)
        .chain(record.outcome.as_ref().map(|_| record.judged_at))
        .min()
}

/// The journals of every run, with `journal` standing for its own day's
/// file, which may not yet hold what this run has recorded.
fn journals_with(ledger: &Ledger, journal: &RunJournal) -> Result<Vec<RunJournal>> {
    let mut journals: Vec<RunJournal> = ledger
        .journals()?
        .into_iter()
        .filter(|other| other.date != journal.date)
        .collect();
    journals.push(journal.clone());
    Ok(journals)
}

/// The routine changes merged over every run, each counted once.
fn completions(journals: &[RunJournal]) -> u32 {
    let merged: BTreeSet<(&str, &str, &str)> = journals
        .iter()
        .flat_map(|journal| &journal.completions)
        .map(|done| (done.rid.as_str(), done.issue.as_str(), done.commit.as_str()))
        .collect();
    u32::try_from(merged.len()).unwrap_or(u32::MAX)
}

fn age_days(today: Date, opened: OffsetDateTime) -> i64 {
    (today - opened.to_offset(UtcOffset::UTC).date()).whole_days()
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[middle]),
        _ => Some(f64::midpoint(values[middle - 1], values[middle])),
    }
}

/// A count of seconds or days as a number to take medians of; the counts
/// here are far below the 2^53 a float holds exactly.
#[allow(clippy::cast_precision_loss)]
fn as_f64(count: i64) -> f64 {
    count as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_of_an_even_count_is_the_mean_of_the_middle_two() {
        assert_eq!(median(vec![4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(vec![5.0, 1.0, 3.0]), Some(3.0));
        assert_eq!(median(Vec::new()), None);
    }
}
