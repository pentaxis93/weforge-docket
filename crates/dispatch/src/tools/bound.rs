//! The write bound: the loop writes to an issue at most once until another
//! identity writes to it or the operator answers an escalation naming it.
//! Every write to an issue is made through [`write`].

use super::Problems;
use crate::forge::{IssueHistory, IssueState, Rad};
use crate::ledger::records::{
    DATE_FORMAT, Escalation, EscalationStatus, IssueWrite, TriageRecord, WriteKind,
};
use time::{OffsetDateTime, UtcOffset};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Permit {
    Allowed,
    /// The write is refused, for the reason given.
    Refused(String),
}

/// Whether the loop, as `me`, may write to the record's issue now. A first
/// write is allowed. A later one is allowed only when the issue's history
/// shows an operation by another identity since the loop's last write, or an
/// operator answer naming the issue was applied after it (`answered_since`,
/// from [`answered_since`]).
#[must_use]
pub fn may_write(
    record: &TriageRecord,
    history: &IssueHistory,
    me: &str,
    answered_since: Option<OffsetDateTime>,
) -> Permit {
    let Some(last) = record.writes.last() else {
        return Permit::Allowed;
    };
    if answered_since.is_some_and(|answered| answered > last.at) {
        return Permit::Allowed;
    }
    if !history
        .ops
        .iter()
        .any(|op| op.id == last.history_head_after)
    {
        return Permit::Refused(format!(
            "the loop's write to issue {} on {} ({}) is not in the issue's history, so what \
             came after it cannot be told",
            record.issue,
            day(last),
            kind(&last.kind)
        ));
    }
    if history
        .other_identity_since(&last.history_head_after, me)
        .is_some()
    {
        return Permit::Allowed;
    }
    Permit::Refused(format!(
        "the loop already wrote to issue {} on {} ({}); no other identity has written to it \
         since and no answer names it",
        record.issue,
        day(last),
        kind(&last.kind)
    ))
}

/// When the operator's latest answer naming `issue` of `rid` was applied, as
/// 00:00 UTC of the day it was applied; `None` when no answered escalation
/// names it. The day suffices to order an answer against a write: a run
/// applies answers before it makes any write.
#[must_use]
pub fn answered_since(
    escalations: &[Escalation],
    rid: &str,
    issue: &str,
) -> Option<OffsetDateTime> {
    escalations
        .iter()
        .filter(|e| e.rid == rid && e.issue.as_deref() == Some(issue))
        .filter_map(|e| match &e.status {
            EscalationStatus::Answered { applied, .. } => Some(applied.midnight().assume_utc()),
            _ => None,
        })
        .max()
}

/// One write to an issue: a comment, then a state when one is given.
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub comment: String,
    pub state: Option<IssueState>,
    /// What the record calls the write once it is made.
    pub kind: WriteKind,
}

/// Makes `write` to the record's issue in `rid` as `me`, through the bound,
/// and records it in `record` (not in the ledger, which is the caller's to
/// write) with the issue's history head after it, only once every half has
/// been made, so a write that did not complete never refuses the next
/// attempt. Each half is made only when the forge does not already show it,
/// so an attempt that follows one that failed partway never repeats the
/// comment or the state change. Returns a note to add to the caller's report,
/// empty when there is nothing to add.
///
/// # Errors
///
/// Returns the bound's refusal, or the failure to read or write the forge.
pub fn write(
    rad: &Rad,
    me: &str,
    rid: &str,
    record: &mut TriageRecord,
    answered_since: Option<OffsetDateTime>,
    write: Write,
    now: OffsetDateTime,
) -> std::result::Result<String, Problems> {
    let issue = record.issue.clone();
    let history = rad.issue_history(rid, &issue)?;
    if let Permit::Refused(reason) = may_write(record, &history, me, answered_since) {
        return Err(vec![reason]);
    }
    // The forge is the ground truth of what an earlier attempt made: only the
    // loop's own comment with exactly this text counts as made.
    let shown = rad.issue(rid, &issue)?;
    let commented = shown
        .comments
        .iter()
        .any(|comment| comment.author == me && comment.body == write.comment);
    if !commented {
        rad.comment(rid, &issue, &write.comment)?;
    }
    if let Some(state) = write.state
        && shown.state != state
    {
        rad.set_state(rid, &issue, state).map_err(|error| {
            vec![format!(
                "issue {issue} has the comment but is not {}, and nothing is recorded: {error}",
                state.as_str()
            )]
        })?;
    }
    // Every half is on the forge. The head recorded is the loop's own latest
    // operation, so an operation another identity makes after it still counts
    // as since the write. When the history cannot be read again, the head
    // before the writes stands in: what follows it is the loop's own, which
    // neither the bound nor reconcile counts.
    let (head, note) = match rad.issue_history(rid, &issue) {
        Ok(after) => {
            let mine = after.ops.iter().rev().find(|op| op.author == me);
            let head = mine.map_or_else(|| after.head(), |op| op.id.as_str());
            (head.to_string(), String::new())
        }
        Err(error) => (
            history.head().to_string(),
            format!(
                "; the history could not be read again, so the head before the writes is \
                 recorded: {error}"
            ),
        ),
    };
    record.writes.push(IssueWrite {
        kind: write.kind,
        at: now,
        history_head_after: head.clone(),
    });
    record.history_head = head;
    Ok(note)
}

fn day(write: &IssueWrite) -> String {
    write
        .at
        .to_offset(UtcOffset::UTC)
        .date()
        .format(DATE_FORMAT)
        .expect("a date formats as year-month-day")
}

fn kind(kind: &WriteKind) -> &'static str {
    match kind {
        WriteKind::Resolved { .. } => "resolved",
        WriteKind::Routed { .. } => "routed",
        WriteKind::Clarified => "clarified",
        WriteKind::Closed { .. } => "closed",
    }
}
