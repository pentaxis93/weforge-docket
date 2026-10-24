//! The ledger's record types. Every file-level record carries
//! `format_version`; dates are stored as `YYYY-MM-DD` and instants as RFC 3339.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

/// The only `format_version` this docket reads and writes in the ledger.
pub const FORMAT_VERSION: u32 = 1;

/// How a date is written: in records, in file names and in prose.
pub const DATE_FORMAT: &[BorrowedFormatItem<'static>] = format_description!("[year]-[month]-[day]");

time::serde::format_description!(pub(crate) ymd, Date, DATE_FORMAT);

/// The judgment of one issue, and what the loop has done about it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TriageRecord {
    pub format_version: u32,
    pub rid: String,
    pub issue: String,
    pub title: String,
    pub author: String,
    /// When `outcome` was judged; for an issue never judged, when the works
    /// first recorded it.
    #[serde(with = "time::serde::rfc3339")]
    pub judged_at: OffsetDateTime,
    pub history_head: String,
    /// The judgment that stands; `None` while the issue awaits triage, its
    /// last judgment moved to `prior`, or once the operator closed it.
    pub outcome: Option<Outcome>,
    pub evidence: String,
    pub prior: Vec<PriorOutcome>,
    pub writes: Vec<IssueWrite>,
    pub execution: Option<Execution>,
    pub follow_ups: Vec<FollowUp>,
    pub status: RecordStatus,
    #[serde(with = "ymd::option")]
    pub standing_listed: Option<Date>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Routine {
        acceptance: String,
    },
    Clarify {
        question: String,
    },
    Route {
        destination: String,
        title: String,
        description: String,
    },
    Defer {
        reason: String,
        revisit: Revisit,
    },
    Escalate {
        decision: String,
        options: Vec<String>,
        escalation: String,
    },
}

/// The condition under which a deferred issue is judged again.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Revisit {
    /// Judge the issue again on or after a date.
    After {
        /// The first day to judge it again, as `YYYY-MM-DD`.
        #[serde(with = "ymd")]
        #[schemars(with = "String")]
        date: Date,
    },
    /// Judge the issue again once another issue is solved.
    IssueSolved {
        /// The repository the awaited issue belongs to, as a RID.
        rid: String,
        /// The awaited issue's id.
        issue: String,
    },
    /// Judge the issue again once a patch is merged.
    PatchMerged {
        /// The repository the awaited patch belongs to, as a RID.
        rid: String,
        /// The awaited patch's id.
        patch: String,
    },
    /// Judge the issue again once a repository has released a version.
    ReleaseAtLeast {
        /// The repository whose release is awaited, as a RID.
        rid: String,
        /// The least version that counts, such as `1.4.0`.
        version: String,
    },
    /// Judge the issue again once a path has changed since a commit.
    PathChanged {
        /// The repository holding the path, as a RID.
        rid: String,
        /// The path to watch, relative to the repository root.
        path: String,
        /// The commit the path is compared against.
        since: String,
    },
}

/// An earlier judgment of an issue and why it no longer stands.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PriorOutcome {
    #[serde(with = "time::serde::rfc3339")]
    pub judged_at: OffsetDateTime,
    pub outcome: Outcome,
    pub invalidated_by: Invalidation,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "cause", rename_all = "snake_case", deny_unknown_fields)]
pub enum Invalidation {
    OtherIdentity { op: String },
    RevisitMet,
    Answer { escalation: String },
    Failure { reason: String },
}

/// A write the loop made to an issue, and the issue's history head after it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct IssueWrite {
    pub kind: WriteKind,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub history_head_after: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WriteKind {
    Resolved {
        patch: String,
        commit: String,
    },
    Routed {
        new_issue: String,
        destination: String,
    },
    Clarified,
    /// Closed with the reason the operator gave in answer to an escalation.
    Closed {
        escalation: String,
    },
}

/// How far the implementation of a routine issue has come.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    pub worktree: PathBuf,
    pub step: Step,
    pub patch: Option<String>,
    pub reviewed_revision: Option<String>,
    pub merged_commit: Option<String>,
    pub review_rejections: u8,
    pub check_failures: u8,
    pub target_moves: u8,
    #[serde(with = "ymd")]
    pub run: Date,
    /// The ship worker launched since the last implementation launch, whose
    /// review is the only one by the loop's key that counts.
    #[serde(default)]
    pub ship_launch: Option<ShipLaunch>,
}

/// The revision a ship launch started from, and whether the loop's key had
/// already reviewed it then, in which case only a revision published after
/// it can carry that launch's review.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShipLaunch {
    pub revision: String,
    pub already_reviewed: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Implement,
    Routing,
    Ship,
    Checks,
    Merge,
    Resolve,
    Done,
    Escalated,
    Stopped,
    /// Ended when the issue was judged afresh and not routine; its patch is
    /// left open.
    Ended,
}

impl Step {
    /// Whether an execution at this step still goes on to a launch, a review
    /// or a merge. One at `Resolve` has merged and awaits only its closing
    /// write.
    #[must_use]
    pub fn is_live(self) -> bool {
        !matches!(
            self,
            Step::Resolve | Step::Done | Step::Escalated | Step::Ended
        )
    }
}

/// An issue a worker found worth filing, and where it was filed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    pub title: String,
    pub description: String,
    pub opened_as: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecordStatus {
    Open,
    Resolved,
    Closed,
    SolvedByOthers,
    Untriaged,
}

/// A decision the loop leaves to the operator.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Escalation {
    pub format_version: u32,
    pub id: String,
    pub rid: String,
    pub issue: Option<String>,
    #[serde(with = "ymd")]
    pub raised: Date,
    pub decision: String,
    pub options: Vec<String>,
    pub evidence: String,
    pub patch: Option<String>,
    pub status: EscalationStatus,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum EscalationStatus {
    Standing,
    Answered {
        file: String,
        #[serde(with = "ymd")]
        applied: Date,
    },
    Unreadable {
        file: String,
        problem: String,
    },
    Withdrawn,
}

impl EscalationStatus {
    /// Whether the escalation still takes an answer: it stands, or the
    /// answers under it so far could not be read.
    #[must_use]
    pub fn awaits_answer(&self) -> bool {
        matches!(
            self,
            EscalationStatus::Standing | EscalationStatus::Unreadable { .. }
        )
    }
}

/// One night's run: what each stage did, what was launched and what it cost.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunJournal {
    pub format_version: u32,
    #[serde(with = "ymd")]
    pub date: Date,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub deadline_at: OffsetDateTime,
    pub stages: Vec<StageResult>,
    pub launches: Vec<LaunchRecord>,
    pub completions: Vec<Completion>,
    pub unfinished: Vec<String>,
    pub due_deferrals: Vec<String>,
    pub unknown_answers: Vec<String>,
    /// What the operator should know that left no work unfinished, listed
    /// under unfinished work without counting against the run.
    #[serde(default)]
    pub notices: Vec<String>,
    /// The names, never the values, of the works' environment variables
    /// when the run began.
    #[serde(default)]
    pub environment: Vec<String>,
    pub measurements: Option<Measurements>,
    pub complete: bool,
    /// For a run that stopped before it briefed: the later run whose
    /// briefing carries what it recorded.
    #[serde(default, with = "ymd::option")]
    pub folded_into: Option<Date>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Sync,
    Reconcile,
    Triage,
    Execute,
    Brief,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StageResult {
    pub stage: Stage,
    #[serde(with = "time::serde::rfc3339")]
    pub completed_at: OffsetDateTime,
    pub notes: Vec<String>,
}

/// One worker launch: what was asked, which model served it and how it ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LaunchRecord {
    pub role: String,
    pub tier: String,
    pub harness: String,
    pub model: String,
    pub served_model: ServedModel,
    pub issue: Option<String>,
    pub attempt_dir: PathBuf,
    pub outcome: String,
    pub seconds: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServedModel {
    Confirmed { model: String },
    Unconfirmed,
    Mismatch { model: String },
}

/// A routine issue carried to its merge.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub rid: String,
    pub issue: String,
    pub patch: String,
    pub commit: String,
    pub delivery: String,
    pub audited: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    // The first four are read from the forge and are `None` when it could
    // not be read.
    pub open_issues: Option<u32>,
    pub triaged_within_one_run: Option<u32>,
    pub filed_this_run: Option<u32>,
    pub stale_untriaged: Option<u32>,
    pub open_escalations: u32,
    pub oldest_escalation_days: Option<i64>,
    pub median_escalation_answer_hours: Option<f64>,
    pub median_filing_to_first_triage_hours: Option<f64>,
    pub median_filing_to_solved_days: Option<f64>,
    pub routine_completions: u32,
    pub corrections: u32,
    pub wrong_call_rate: Option<f64>,
    pub incomplete_runs: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::date;

    #[test]
    fn an_outcome_serialises_with_its_kind_tag() {
        let outcome = Outcome::Defer {
            reason: "later".to_string(),
            revisit: Revisit::After {
                date: date!(2026 - 12 - 01),
            },
        };
        assert_eq!(
            serde_json::to_value(&outcome).unwrap(),
            json!({
                "kind": "defer",
                "reason": "later",
                "revisit": {"type": "after", "date": "2026-12-01"}
            })
        );
        assert_eq!(
            serde_json::from_value::<Outcome>(serde_json::to_value(&outcome).unwrap()).unwrap(),
            outcome
        );
    }

    #[test]
    fn an_execution_without_a_ship_launch_reads_with_none() {
        let execution: Execution = serde_json::from_value(json!({
            "worktree": "/work/wt", "step": "ship", "patch": "p", "reviewed_revision": null,
            "merged_commit": null, "review_rejections": 0, "check_failures": 0,
            "target_moves": 0, "run": "2026-10-24"
        }))
        .unwrap();
        assert_eq!(execution.ship_launch, None);
    }

    #[test]
    fn every_revisit_condition_round_trips() {
        let rid = || "rad:z1".to_string();
        for revisit in [
            Revisit::After {
                date: date!(2026 - 12 - 01),
            },
            Revisit::IssueSolved {
                rid: rid(),
                issue: "i".to_string(),
            },
            Revisit::PatchMerged {
                rid: rid(),
                patch: "p".to_string(),
            },
            Revisit::ReleaseAtLeast {
                rid: rid(),
                version: "1.2.0".to_string(),
            },
            Revisit::PathChanged {
                rid: rid(),
                path: "a/b".to_string(),
                since: "c".to_string(),
            },
        ] {
            let value = serde_json::to_value(&revisit).unwrap();
            assert_eq!(serde_json::from_value::<Revisit>(value).unwrap(), revisit);
        }
    }

    #[test]
    fn the_revisit_schema_describes_every_property_and_inlines_everything() {
        let schema = serde_json::to_value(schemars::schema_for!(Revisit)).unwrap();
        let text = schema.to_string();
        assert!(!text.contains("$ref") && !text.contains("$defs"), "{text}");
        let variants = schema["oneOf"].as_array().unwrap();
        assert_eq!(variants.len(), 5);
        for variant in variants {
            assert!(variant["description"].is_string(), "{variant}");
            for (name, property) in variant["properties"].as_object().unwrap() {
                if name != "type" {
                    assert!(property["description"].is_string(), "{name}: {property}");
                }
            }
        }
        assert_eq!(variants[0]["properties"]["date"]["type"], "string");
    }
}
