//! The Brief stage: the morning briefing and the ledger's index rendered from
//! the ledger, committed, pushed and announced.

use super::measure::{measure, measurements_line};
use super::triage::{short, written_since_judged};
use super::{Run, deadline_missed};
use crate::config::{Config, Repository};
use crate::error::{Error, Result};
use crate::forge::Rad;
use crate::ledger::Ledger;
use crate::ledger::git::LedgerGit;
use crate::ledger::git::Published;
use crate::ledger::index::{bullet, render_index};
use crate::ledger::records::{
    DATE_FORMAT, Escalation, EscalationStatus, Outcome, RecordStatus, Revisit, RunJournal, Stage,
    TriageRecord, WriteKind,
};
use std::fmt::Write;
use std::io::Write as _;
use std::path::Path;
use time::macros::format_description;
use time::{Date, UtcOffset};

const NONE: &str = "None.";

/// Measures the run, renders and writes the briefing and the index, records
/// the stage and puts the ledger on the network. Returns why the ledger
/// could not be put there, when it could not.
///
/// # Errors
///
/// Returns the failure to render, write or commit.
pub fn run(r: &mut Run) -> Result<Option<String>> {
    // A run folded into a day that never briefed now briefs on its own, so
    // that day's briefing, if it is ever written, must not carry it too.
    if let Some(into) = r.journal.folded_into
        && !r
            .ledger
            .journal(into)?
            .is_some_and(|journal| journal.complete)
    {
        r.journal.folded_into = None;
    }
    let previous = r.ledger.journal_before(r.date)?;
    r.journal.measurements = Some(measure(&r.ledger, &r.config, &r.rad, &r.journal, r.date)?);
    let briefing = render(&r.ledger, &r.config, &r.journal, previous.as_ref())?;
    r.ledger.write_briefing(r.date, &briefing)?;
    r.ledger
        .write_index(&render_index(&r.ledger, &r.config, &r.journal)?)?;
    r.journal.complete = true;
    r.finish_stage(Stage::Brief, vec!["rendered the briefing".to_string()])?;
    Ok(deliver(&r.rad, &r.ledger_git, &r.config))
}

/// Prints the briefing of `date`: the committed `briefings/<date>.md`, byte
/// for byte, when the ledger holds it. Only when it does not is the briefing
/// rendered from the ledger's records of that run, which writes nothing; a
/// briefing rendered for a past date reflects the ledger as it is now, not as
/// it was that morning.
///
/// # Errors
///
/// Returns the failure to load the configuration or read the ledger, or that
/// the ledger holds no briefing or run of `date`.
pub fn print(config_path: &Path, date: Date) -> Result<()> {
    let config = crate::config::load(config_path)?;
    let checkout = config.work.join("ledger");
    if !checkout.exists() {
        return Err(Error::new(format!(
            "{} holds no ledger; run docket first",
            checkout.display()
        )));
    }
    let ledger = Ledger::open(&checkout)?;
    let text = if let Some(committed) = ledger.briefing(date)? {
        committed
    } else {
        let journal = ledger.journal(date)?.ok_or_else(|| {
            Error::new(format!(
                "the ledger holds no briefing or run of {}",
                date.format(DATE_FORMAT).unwrap_or_default()
            ))
        })?;
        let previous = ledger.journal_before(date)?;
        rerender(&ledger, &config, &journal, previous.as_ref())?.into_bytes()
    };
    std::io::stdout()
        .write_all(&text)
        .map_err(|error| Error::new(format!("cannot print the briefing: {error}")))
}

/// The briefing of `journal`'s run, which `previous`, the run before it,
/// bounds: the escalations raised since `previous` are new this run. The
/// deferrals that have stood past the age bound and were never listed are
/// listed, and each record is marked with the briefing's date so no later
/// briefing lists it.
///
/// # Errors
///
/// Returns the failure to read or write the ledger.
pub fn render(
    ledger: &Ledger,
    config: &Config,
    journal: &RunJournal,
    previous: Option<&RunJournal>,
) -> Result<String> {
    let (text, newly_standing) = compose(ledger, config, journal, previous)?;
    for mut record in newly_standing {
        record.standing_listed = Some(journal.date);
        ledger.write_triage(&record)?;
    }
    Ok(text)
}

/// The briefing of `journal`'s run as [`render`] wrote it, from the ledger
/// alone: a deferral listed on the briefing's date is listed again, and
/// nothing is written.
///
/// # Errors
///
/// Returns the failure to read the ledger.
pub fn rerender(
    ledger: &Ledger,
    config: &Config,
    journal: &RunJournal,
    previous: Option<&RunJournal>,
) -> Result<String> {
    compose(ledger, config, journal, previous).map(|(text, _)| text)
}

/// The briefing, and the records of deferrals it lists as standing that were
/// not yet marked as listed.
fn compose(
    ledger: &Ledger,
    config: &Config,
    journal: &RunJournal,
    previous: Option<&RunJournal>,
) -> Result<(String, Vec<TriageRecord>)> {
    let mut records = Vec::new();
    for repository in &config.repositories {
        records.extend(ledger.triages(&repository.rid)?);
    }
    let escalations = ledger.escalations()?;
    let folded = ledger.folded_into(journal.date)?;
    let standing = standing_deferrals(config, journal, &records);
    let newly_standing = standing
        .iter()
        .filter(|record| record.standing_listed.is_none())
        .map(|record| (*record).clone())
        .collect();

    let mut text = format!(
        "# Docket briefing, {}\n\n{}\n",
        date_text(journal.date),
        summary(config, journal, &records)
    );
    heading(&mut text, "1. Routine changes completed");
    list(&mut text, &completed_items(config, journal, &records));
    for earlier in &folded {
        interrupted(
            &mut text,
            earlier,
            &completed_items(config, earlier, &records),
        );
    }

    heading(&mut text, "2. Escalations");
    let (new, old): (Vec<&Escalation>, Vec<&Escalation>) = escalations
        .iter()
        .filter(|escalation| escalation.status == EscalationStatus::Standing)
        .partition(|escalation| previous.is_none_or(|previous| escalation.raised > previous.date));
    subheading(&mut text, "New this run");
    let new: Vec<String> = new
        .iter()
        .map(|escalation| new_escalation(config, escalation))
        .collect();
    list(&mut text, &new);
    text.push('\n');
    subheading(&mut text, "Standing");
    let old: Vec<String> = old
        .iter()
        .map(|escalation| {
            format!(
                "{} (since {}): {}",
                escalation.id,
                date_text(escalation.raised),
                escalation.decision
            )
        })
        .collect();
    list(&mut text, &old);

    heading(&mut text, "3. Deferrals that came due");
    list(&mut text, &due_items(config, journal, &standing));

    heading(&mut text, "4. Unfinished work");
    list(
        &mut text,
        &unfinished_items(config, journal, &records, &escalations),
    );
    for earlier in &folded {
        let mut items = vec![format!(
            "The run of {} stopped before it briefed; what it recorded is listed here.",
            date_text(earlier.date)
        )];
        items.extend(earlier.unfinished.iter().cloned());
        items.extend(earlier.notices.iter().cloned());
        interrupted(&mut text, earlier, &items);
    }

    heading(&mut text, "5. Audit sample");
    list(&mut text, &audit_items(config, journal));
    for earlier in &folded {
        interrupted(&mut text, earlier, &audit_items(config, earlier));
    }

    heading(&mut text, "6. Measurements");
    match &journal.measurements {
        Some(measurements) => {
            let _ = writeln!(text, "{}", measurements_line(measurements));
        }
        None => {
            let _ = writeln!(text, "{NONE}");
        }
    }
    if !journal.environment.is_empty() {
        let _ = write!(
            text,
            "\nThe works ran with these environment variables: {}.\n",
            journal.environment.join(", ")
        );
    }
    Ok((text, newly_standing))
}

/// The routine changes the run merged, each with its issue, patch, commit
/// and delivery.
fn completed_items(config: &Config, journal: &RunJournal, records: &[TriageRecord]) -> Vec<String> {
    journal
        .completions
        .iter()
        .map(|done| {
            let title = records
                .iter()
                .find(|record| record.rid == done.rid && record.issue == done.issue)
                .map_or(String::new(), |record| format!(" {}", record.title));
            format!(
                "{} {}{title}: patch {}, merged as {}; {}.",
                config.repository_name(&done.rid),
                short(&done.issue),
                short(&done.patch),
                short(&done.commit),
                done.delivery
            )
        })
        .collect()
}

/// The deferrals that came due this run, then those standing past the age
/// bound.
fn due_items(config: &Config, journal: &RunJournal, standing: &[&TriageRecord]) -> Vec<String> {
    let mut due = journal.due_deferrals.clone();
    for record in standing {
        let revisit = match &record.outcome {
            Some(Outcome::Defer {
                revisit: Revisit::After { date },
                ..
            }) => format!("; revisit after {}", date_text(*date)),
            _ => String::new(),
        };
        due.push(format!(
            "{} {} {}: standing since {}{revisit}",
            config.repository_name(&record.rid),
            short(&record.issue),
            record.title,
            date_text(judged_on(record))
        ));
    }
    due
}

/// Under a subheading naming the interrupted run `earlier`, the items of a
/// section it recorded, when there are any.
fn interrupted(text: &mut String, earlier: &RunJournal, items: &[String]) {
    if items.is_empty() {
        return;
    }
    text.push('\n');
    subheading(
        text,
        &format!("From the interrupted run of {}", date_text(earlier.date)),
    );
    list(text, items);
}

/// What the run could not finish, what it noticed, the answers the loop could
/// not read and the identifiers it was given that it never raised. When the
/// deadline skipped Triage, also the routes it left unwritten.
fn unfinished_items(
    config: &Config,
    journal: &RunJournal,
    records: &[TriageRecord],
    escalations: &[Escalation],
) -> Vec<String> {
    let mut unfinished = journal.unfinished.clone();
    unfinished.extend(journal.notices.iter().cloned());
    for escalation in escalations {
        if let EscalationStatus::Unreadable { file, problem } = &escalation.status {
            unfinished.push(format!(
                "{} ({}): the answer {file} is unreadable: {}. Correct the answer in \
                 escalations/{}/.",
                escalation.id,
                subject(config, escalation),
                problem.trim_end().trim_end_matches('.'),
                escalation.id
            ));
        }
    }
    for id in &journal.unknown_answers {
        unfinished.push(format!(
            "escalations/{id}/ holds an answer, but the loop raised no escalation {id}."
        ));
    }
    if journal.unfinished.contains(&deadline_missed(Stage::Triage)) {
        for record in records.iter().filter(|record| route_waits(record)) {
            unfinished.push(format!(
                "route of {} {} waits for the next run",
                config.repository_name(&record.rid),
                short(&record.issue)
            ));
        }
    }
    unfinished
}

/// Every completion listed for the operator's glance.
fn audit_items(config: &Config, journal: &RunJournal) -> Vec<String> {
    journal
        .completions
        .iter()
        .filter(|done| done.audited)
        .map(|done| {
            format!(
                "glance: {} {}, patch {}, commit {}",
                config.repository_name(&done.rid),
                short(&done.issue),
                short(&done.patch),
                short(&done.commit)
            )
        })
        .collect()
}

/// The header paragraph: what the run served and whether it finished.
fn summary(config: &Config, journal: &RunJournal, records: &[TriageRecord]) -> String {
    let served: Vec<String> = config
        .repositories
        .iter()
        .map(|repository| served(repository, journal, records))
        .collect();
    let began = journal
        .started_at
        .to_offset(UtcOffset::UTC)
        .format(format_description!("[hour]:[minute]"))
        .unwrap_or_default();
    let outcome = if journal.unfinished.is_empty() {
        "completed every stage".to_string()
    } else {
        let reasons: Vec<String> = journal
            .unfinished
            .iter()
            .map(|reason| reason.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        format!("did not complete every stage: {}", reasons.join("; "))
    };
    // A folded day run again later repeats what the briefing it was folded
    // into already listed.
    let reported = journal.folded_into.map_or_else(String::new, |into| {
        format!(
            " The briefing of {} already reported what this run recorded before it was \
             interrupted.",
            date_text(into)
        )
    });
    format!(
        "Served: {}. Run began {began} UTC and {outcome}.{reported}",
        served.join("; ")
    )
}

/// One served repository's counts: its open issues as Sync listed them, the
/// issues judged since the run began and the deferrals standing.
fn served(repository: &Repository, journal: &RunJournal, records: &[TriageRecord]) -> String {
    let mine = || records.iter().filter(|record| record.rid == repository.rid);
    let open = super::sync::noted_open_issues(journal, &repository.name).map_or_else(
        || "open issues unknown".to_string(),
        |open| match open.len() {
            1 => "1 open issue".to_string(),
            count => format!("{count} open issues"),
        },
    );
    let triaged = mine()
        .filter(|record| record.outcome.is_some() && record.judged_at >= journal.started_at)
        .count();
    let deferred = mine()
        .filter(|record| {
            record.status == RecordStatus::Open
                && matches!(record.outcome, Some(Outcome::Defer { .. }))
        })
        .count();
    format!(
        "{} ({open}, {triaged} triaged this run, {deferred} deferred)",
        repository.name
    )
}

/// The open deferrals the briefing lists as standing: an `after` condition
/// judged longer ago than the age bound, not yet listed or listed on this
/// briefing's own date.
fn standing_deferrals<'a>(
    config: &Config,
    journal: &RunJournal,
    records: &'a [TriageRecord],
) -> Vec<&'a TriageRecord> {
    records
        .iter()
        .filter(|record| {
            record.status == RecordStatus::Open
                && matches!(
                    record.outcome,
                    Some(Outcome::Defer {
                        revisit: Revisit::After { .. },
                        ..
                    })
                )
                && (journal.date - judged_on(record)).whole_days()
                    > i64::from(config.run.deferral_age_days)
                && record
                    .standing_listed
                    .is_none_or(|listed| listed == journal.date)
        })
        .collect()
}

/// A record judged a route that no write has carried out since.
fn route_waits(record: &TriageRecord) -> bool {
    record.status == RecordStatus::Open
        && matches!(record.outcome, Some(Outcome::Route { .. }))
        && !written_since_judged(record, |kind| matches!(kind, WriteKind::Routed { .. }))
}

fn judged_on(record: &TriageRecord) -> Date {
    record.judged_at.to_offset(UtcOffset::UTC).date()
}

/// What an escalation concerns: the repository, and its issue or patch.
fn subject(config: &Config, escalation: &Escalation) -> String {
    let mut subject = config.repository_name(&escalation.rid).to_string();
    if let Some(issue) = &escalation.issue {
        let _ = write!(subject, " {}", short(issue));
    }
    if let Some(patch) = &escalation.patch {
        let _ = write!(subject, ", patch {}", short(patch));
    }
    subject
}

fn new_escalation(config: &Config, escalation: &Escalation) -> String {
    let options = if escalation.options.is_empty() {
        String::new()
    } else {
        format!(
            " Options: {}.",
            escalation.options.join("; ").trim_end_matches('.')
        )
    };
    format!(
        "{}: {} ({}).{options} Answer: escalations/{}/",
        escalation.id,
        escalation.decision,
        subject(config, escalation),
        escalation.id
    )
}

fn date_text(date: Date) -> String {
    date.format(DATE_FORMAT)
        .expect("a date formats as year-month-day")
}

fn heading(text: &mut String, heading: &str) {
    let _ = write!(text, "\n## {heading}\n\n");
}

fn subheading(text: &mut String, heading: &str) {
    let _ = write!(text, "### {heading}\n\n");
}

/// Writes the items as list entries, or `None.` for no items.
fn list(text: &mut String, items: &[String]) {
    if items.is_empty() {
        let _ = writeln!(text, "{NONE}");
    }
    for item in items {
        bullet(text, item);
    }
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
