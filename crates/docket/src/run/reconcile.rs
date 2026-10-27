//! The Reconcile stage: the ledger brought up to date with what happened
//! since the last run, before Triage reads it. Operator answers are applied,
//! a triage whose issue another identity changed is undone, deferral
//! conditions are checked, issues solved by others are noted, and every open
//! issue with no record gets one for Triage.

use super::answers::{self, Answer, Decision};
use super::{Run, clock, execute, revisit, sync};
use crate::config::Repository;
use crate::error::{Error, Result};
use crate::forge::IssueState;
use crate::ledger::records::{
    Escalation, EscalationStatus, FORMAT_VERSION, Invalidation, Outcome, PriorOutcome,
    RecordStatus, Revisit, Stage, Step, TriageRecord, WriteKind,
};
use crate::tools::bound;
use time::OffsetDateTime;

/// Reconciles every served repository in turn: (1) the answers to its
/// standing escalations, (2) each record against its issue, or for a
/// deferral against its condition alone, and (3) a record for each open issue
/// that has none. Then lists answers under identifiers no escalation has.
///
/// # Errors
///
/// Returns a signal received, or the failure to read or write the ledger.
/// What one answer, issue or condition could not do is listed as unfinished
/// and the stage goes on.
pub fn run(r: &mut Run) -> Result<()> {
    let me = r.config.identity.did.clone();
    let mut notes = Vec::new();
    let repositories = r.config.repositories.clone();
    for repository in &repositories {
        r.check_interrupt()?;
        apply_answers(r, repository, &me, &mut notes)?;
        let Some(open) = sync::noted_open_issues(&r.journal, &repository.name) else {
            notes.push(format!(
                "{}: the Sync stage listed no open issues, so no record was reconciled",
                repository.name
            ));
            continue;
        };
        reconcile_records(r, repository, &open, &me, &mut notes)?;
        record_new_issues(r, repository, &open, &mut notes)?;
    }
    for id in r.ledger.unknown_answer_ids()? {
        notes.push(format!(
            "escalations/{id}/ holds an answer, but the loop raised no escalation {id}"
        ));
        if !r.journal.unknown_answers.contains(&id) {
            r.journal.unknown_answers.push(id);
        }
    }
    r.finish_stage(Stage::Reconcile, notes)
}

/// Applies, to each escalation of `repository` that awaits an answer, the
/// first of its answer files in name order that is readable and can apply to
/// it. When none can, the escalation is marked unreadable with the problems.
fn apply_answers(
    r: &mut Run,
    repository: &Repository,
    me: &str,
    notes: &mut Vec<String>,
) -> Result<()> {
    let mut escalations = r.ledger.escalations()?;
    for index in 0..escalations.len() {
        let escalation = &escalations[index];
        if escalation.rid != repository.rid || !escalation.status.awaits_answer() {
            continue;
        }
        let id = escalation.id.clone();
        let mut problems = Vec::new();
        let mut chosen = None;
        for (file, text) in r.ledger.answer_files(&id)? {
            match answers::parse(&text).and_then(|answer| applicable(escalation, answer)) {
                Ok(answer) => {
                    chosen = Some((file, answer));
                    break;
                }
                Err(problem) => problems.push((file, problem)),
            }
        }
        if let Some((file, answer)) = chosen {
            match apply(r, &mut escalations, index, &file, answer, me) {
                Ok(note) => notes.push(note),
                Err(error) => {
                    let line = format!("the answer {file} to {id} was not applied: {error}");
                    notes.push(line.clone());
                    r.journal.unfinished.push(line);
                }
            }
        } else if let Some((file, _)) = problems.first() {
            let problem = problems
                .iter()
                .enumerate()
                .map(|(n, (other, problem))| {
                    if n == 0 {
                        problem.clone()
                    } else {
                        format!("{other}: {problem}")
                    }
                })
                .collect::<Vec<_>>()
                .join("; ");
            notes.push(format!("{id}: the answer {file} is unreadable: {problem}"));
            escalations[index].status = EscalationStatus::Unreadable {
                file: file.clone(),
                problem,
            };
            r.ledger.write_escalation(&escalations[index])?;
        }
    }
    Ok(())
}

/// The answer, when it can apply to `escalation`: one that names no issue
/// can only be withdrawn, and one about a patch cannot be made routine.
fn applicable(escalation: &Escalation, answer: Answer) -> std::result::Result<Answer, String> {
    if escalation.issue.is_none() && answer.decision != Decision::Withdraw {
        return Err(format!(
            "{} names no issue, so only withdraw can answer it",
            escalation.id
        ));
    }
    if let Some(patch) = &escalation.patch
        && answer.decision == Decision::Routine
    {
        return Err(format!(
            "a routine answer cannot apply to an escalation about patch {patch}: the works \
             never merges a patch it escalated. Merge it yourself and answer close, or answer \
             defer, route or withdraw."
        ));
    }
    Ok(answer)
}

/// Applies `answer`, read from `file`, to `escalations[index]` and the record
/// of the issue it names, and marks the escalation answered or withdrawn.
/// A close is written to the issue only while it is open. Nothing is written
/// unless the whole answer applied.
fn apply(
    r: &Run,
    escalations: &mut [Escalation],
    index: usize,
    file: &str,
    answer: Answer,
    me: &str,
) -> Result<String> {
    let id = escalations[index].id.clone();
    let status = match answer.decision {
        Decision::Withdraw => EscalationStatus::Withdrawn,
        _ => EscalationStatus::Answered {
            file: file.to_string(),
            applied: clock::today_utc(),
        },
    };
    let Some(issue) = escalations[index].issue.clone() else {
        escalations[index].status = status;
        r.ledger.write_escalation(&escalations[index])?;
        return Ok(format!("{id}: withdrawn by {file}"));
    };
    let rid = escalations[index].rid.clone();
    let mut record = r
        .ledger
        .triage(&rid, &issue)?
        .ok_or_else(|| Error::new(format!("{id} names issue {issue}, which has no record")))?;
    let earlier = record.outcome.take();
    let now = OffsetDateTime::now_utc();
    if !matches!(answer.decision, Decision::Close { .. }) {
        // The record is judged against the issue as the operator answered
        // it, so what came before the answer does not undo it.
        record.history_head = r.rad.issue_history(&rid, &issue)?.head().to_string();
    }
    let (outcome, judged, word) = match answer.decision {
        Decision::Routine => (
            Some(Outcome::Routine {
                acceptance: answer.text,
            }),
            RecordStatus::Open,
            "routine",
        ),
        Decision::Defer(revisit) => (
            Some(Outcome::Defer {
                reason: answer.text,
                revisit,
            }),
            RecordStatus::Open,
            "defer",
        ),
        Decision::Route { destination } => (
            Some(Outcome::Route {
                destination,
                title: record.title.clone(),
                description: answer.text,
            }),
            RecordStatus::Open,
            "route",
        ),
        Decision::Close { reason } => 'close: {
            // An issue someone else has already closed or solved keeps the
            // state they gave it, and no comment.
            let state = r.rad.issue(&rid, &issue)?.state;
            if state != IssueState::Open {
                let status = match (record.status, state) {
                    (RecordStatus::Resolved | RecordStatus::Closed, _) => record.status,
                    (_, IssueState::Solved) => RecordStatus::SolvedByOthers,
                    _ => RecordStatus::Closed,
                };
                break 'close (
                    None,
                    status,
                    "close; the issue was no longer open, so nothing was written to it",
                );
            }
            // The answer counts for the bound as applied, as it is once the
            // write is made.
            let mut answered = escalations.to_vec();
            answered[index].status = status.clone();
            let since = bound::answered_since(&answered, &rid, &issue);
            let closing = bound::Write {
                comment: reason,
                state: Some(IssueState::Closed),
                kind: WriteKind::Closed {
                    escalation: id.clone(),
                },
            };
            bound::write(&r.rad, me, &rid, &mut record, since, closing, now)
                .map_err(|problems| Error::new(problems.join("; ")))?;
            (None, RecordStatus::Closed, "close")
        }
        Decision::Withdraw => (None, RecordStatus::Untriaged, "withdraw"),
    };
    record.status = judged;
    record.outcome = outcome;
    if let Some(outcome) = earlier {
        record.prior.push(PriorOutcome {
            judged_at: record.judged_at,
            outcome,
            invalidated_by: Invalidation::Answer {
                escalation: id.clone(),
            },
        });
    }
    record.judged_at = now;
    record.evidence = format!("the operator's answer escalations/{id}/{file}");
    r.ledger.write_triage(&record)?;
    escalations[index].status = status;
    r.ledger.write_escalation(&escalations[index])?;
    Ok(format!("{id}: applied {file}, {word}"))
}

/// Brings each record of `repository` up to date with its issue. An issue no
/// longer open was solved by others unless the loop resolved or closed it. A
/// deferral is checked by its condition alone, and its issue is not read; an
/// escalation awaiting its answer is left as it stands; any other record is
/// undone when another identity has operated on its issue since the head it
/// was judged against.
fn reconcile_records(
    r: &mut Run,
    repository: &Repository,
    open: &[String],
    me: &str,
    notes: &mut Vec<String>,
) -> Result<()> {
    let name = &repository.name;
    let mut waiting = 0;
    let awaiting: Vec<String> = r
        .ledger
        .escalations()?
        .into_iter()
        .filter(|escalation| escalation.status.awaits_answer())
        .map(|escalation| escalation.id)
        .collect();
    for mut record in r.ledger.triages(&repository.rid)? {
        r.check_interrupt()?;
        let shown = short(&record.issue).to_string();
        if !open.contains(&record.issue) {
            if !matches!(
                record.status,
                RecordStatus::Resolved | RecordStatus::Closed | RecordStatus::SolvedByOthers
            ) {
                record.status = RecordStatus::SolvedByOthers;
                r.ledger.write_triage(&record)?;
                notes.push(format!("{name} {shown}: no longer open; solved by others"));
            }
            continue;
        }
        if let Some(Outcome::Defer { revisit, .. }) = &record.outcome {
            let condition = revisit::describe(revisit);
            match revisit::met(revisit, r, r.date) {
                Ok(true) => {
                    undo(&mut record, Invalidation::RevisitMet);
                    let rewound = rewind(r, repository, &mut record);
                    r.ledger.write_triage(&record)?;
                    let due = format!("{name} {shown}: {condition} holds; back to triage{rewound}");
                    notes.push(due.clone());
                    r.journal.due_deferrals.push(due);
                }
                Ok(false) => {
                    waiting += 1;
                    if let Revisit::ReleaseAtLeast { rid, .. } = revisit
                        && revisit::untagged(r, rid).unwrap_or(false)
                    {
                        let notice = format!(
                            "the works' clone of {} holds no tags on its target branch, so no \
                             release-at-least deferral on it can come due; fetch its tags into \
                             the clone",
                            r.config.repository_name(rid)
                        );
                        if !r.journal.notices.contains(&notice) {
                            r.journal.notices.push(notice);
                        }
                    }
                }
                Err(error) => r.journal.unfinished.push(format!(
                    "the revisit condition of {name} {shown}, {condition}, could not be checked: \
                     {error}"
                )),
            }
            continue;
        }
        // An escalation still awaiting its answer stands unchanged, whatever
        // is said on the issue meanwhile; applying the answer reads the issue
        // afresh.
        if let Some(Outcome::Escalate { escalation, .. }) = &record.outcome
            && awaiting.contains(escalation)
        {
            continue;
        }
        let history = match r.rad.issue_history(&repository.rid, &record.issue) {
            Ok(history) => history,
            Err(error) => {
                r.journal.unfinished.push(format!(
                    "the history of {name} {shown} could not be read: {error}"
                ));
                continue;
            }
        };
        let Some(op) = history.other_identity_since(&record.history_head, me) else {
            continue;
        };
        if record.outcome.is_some() || record.status != RecordStatus::Untriaged {
            let author = op.author.clone();
            undo(
                &mut record,
                Invalidation::OtherIdentity { op: op.id.clone() },
            );
            let rewound = rewind(r, repository, &mut record);
            r.ledger.write_triage(&record)?;
            notes.push(format!(
                "{name} {shown}: changed by {author}; back to triage{rewound}"
            ));
        }
    }
    if waiting > 0 {
        notes.push(format!(
            "{name}: {waiting} deferred, waiting on their conditions"
        ));
    }
    Ok(())
}

/// Moves the record's outcome to its prior outcomes and returns the issue to
/// triage, keeping what the loop did about it.
fn undo(record: &mut TriageRecord, cause: Invalidation) {
    if let Some(outcome) = record.outcome.take() {
        record.prior.push(PriorOutcome {
            judged_at: record.judged_at,
            outcome,
            invalidated_by: cause,
        });
    }
    record.status = RecordStatus::Untriaged;
}

/// Takes back what an execution still under way did under the judgment just
/// undone, so none of it carries across to the next: no review counts, and an
/// execution past the review returns to it. A merge of the reviewed head that
/// already stands goes on to its closing write. Returns the note's ending
/// saying what was done, empty when there was no execution to take back.
fn rewind(r: &Run, repository: &Repository, record: &mut TriageRecord) -> String {
    let Some(execution) = record.execution.as_ref().filter(|e| e.step.is_live()) else {
        return String::new();
    };
    if let Some(patch) = execution.patch.clone()
        && execution.reviewed_revision.is_some()
    {
        let merged = r
            .rad
            .patch(&repository.rid, &patch)
            .ok()
            .and_then(|state| execute::merged_as_reviewed(record, &state).ok().flatten());
        if let Some(commit) = merged
            && let Some(execution) = record.execution.as_mut()
        {
            execution.merged_commit = Some(commit.clone());
            execution.step = Step::Resolve;
            return format!(
                "; patch {patch} is already merged as {commit}, so its closing write goes on"
            );
        }
    }
    let Some(execution) = record.execution.as_mut() else {
        return String::new();
    };
    execution.reviewed_revision = None;
    execution.ship_launch = None;
    if matches!(execution.step, Step::Checks | Step::Merge) {
        execution.step = Step::Ship;
    }
    match &execution.patch {
        Some(patch) => {
            format!("; no review of patch {patch} counts until the review is made again")
        }
        None => String::new(),
    }
}

/// Gives each open issue of `repository` with no record an untriaged one,
/// with its title, author and history head, for Triage to judge.
fn record_new_issues(
    r: &mut Run,
    repository: &Repository,
    open: &[String],
    notes: &mut Vec<String>,
) -> Result<()> {
    let rid = &repository.rid;
    let sub_issues = sync::noted_sub_issues(&r.journal, &repository.name).unwrap_or_default();
    let mut added = 0;
    for id in open {
        if sub_issues.contains(id) || r.ledger.triage(rid, id)?.is_some() {
            continue;
        }
        let read = r
            .rad
            .issue(rid, id)
            .and_then(|issue| Ok((issue, r.rad.issue_history(rid, id)?)));
        let (issue, history) = match read {
            Ok(read) => read,
            Err(error) => {
                r.journal.unfinished.push(format!(
                    "new issue {} {} could not be read: {error}",
                    repository.name,
                    short(id)
                ));
                continue;
            }
        };
        r.ledger.write_triage(&TriageRecord {
            format_version: FORMAT_VERSION,
            rid: rid.clone(),
            issue: id.clone(),
            title: issue.title,
            author: issue.author,
            judged_at: OffsetDateTime::now_utc(),
            history_head: history.head().to_string(),
            outcome: None,
            evidence: String::new(),
            prior: Vec::new(),
            writes: Vec::new(),
            execution: None,
            follow_ups: Vec::new(),
            status: RecordStatus::Untriaged,
            standing_listed: None,
        })?;
        added += 1;
    }
    if added > 0 {
        notes.push(format!(
            "{}: {added} new issues await triage",
            repository.name
        ));
    }
    Ok(())
}

/// The first seven characters of an id, as the briefing shows it.
fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}
