//! The write bound: the loop writes to an issue at most once until another
//! identity writes to it or the operator answers an escalation naming it.

use crate::forge::IssueHistory;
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
    }
}
