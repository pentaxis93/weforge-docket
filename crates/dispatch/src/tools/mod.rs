//! The tool server: a worker's only route to an issue or the ledger. It
//! serves one session's tools over stdio, checks every filing against the
//! session's scope, writes ledger files directly for the works to commit, and
//! bounds every write to an issue.

pub mod args;
pub mod bound;
pub mod protocol;
pub mod session;

use crate::error::{Context, Error, Result};
use crate::forge::{IssueState, Rad};
use crate::json;
use crate::ledger::Ledger;
use crate::ledger::records::{
    Escalation, EscalationStatus, FORMAT_VERSION, FollowUp, IssueWrite, Outcome, RecordStatus,
    Revisit, TriageRecord, WriteKind,
};
use args::{FileEscalation, FileTriage, RecordOutcome, ResolveIssue, TriageOutcome, WorkResult};
use bound::Permit;
use protocol::{CallResult, Handler, Tool};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use session::Session;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use time::{Date, OffsetDateTime};

/// The file in the session directory recording every message served, each
/// answer with its method, tool, outcome and duration.
pub const LOG: &str = "tools.jsonl";

/// Every problem a tool found, one sentence each.
pub type Problems = Vec<String>;

/// What an implementation or ship launch reported for one issue, kept in
/// `<session>/outcome-<issue>.json` for the works to read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkOutcome {
    pub format_version: u32,
    pub issue: String,
    pub result: WorkResult,
}

/// Where a session keeps the outcome reported for `issue`.
#[must_use]
pub fn outcome_path(session_dir: &Path, issue: &str) -> PathBuf {
    session_dir.join(format!("outcome-{issue}.json"))
}

/// One session's tool server.
pub struct Server {
    session: Session,
    dir: PathBuf,
    ledger: Ledger,
    rad: Rad,
    log: File,
    /// The last failure to write the log, for the next tool answer to name.
    log_failure: Option<String>,
}

impl Server {
    /// The server of the session staged in `session_dir`.
    ///
    /// # Errors
    ///
    /// Returns the failure to read the session, open its ledger or open its
    /// log.
    pub fn open(session_dir: &Path) -> Result<Server> {
        let session = session::read(session_dir)?;
        let ledger = Ledger::open(&session.ledger)?;
        let rad = Rad {
            bin: session.rad_bin.clone(),
            rad_home: session.rad_home.clone(),
            env: Vec::new(),
        };
        let path = session_dir.join(LOG);
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .context(|| format!("cannot open {}", path.display()))?;
        Ok(Server {
            session,
            dir: session_dir.to_path_buf(),
            ledger,
            rad,
            log,
            log_failure: None,
        })
    }

    /// Serves the session until the harness closes the connection.
    ///
    /// # Errors
    ///
    /// Returns the failure of the connection.
    pub fn serve_stdio(&mut self) -> Result<()> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        protocol::serve(stdin.lock(), stdout.lock(), self)
            .context(|| "the tool server's connection failed".to_string())
    }

    fn describe(name: &str) -> Option<Tool> {
        let schema = match name {
            "file_triage" => args::schema_for::<FileTriage>(),
            "file_escalation" => args::schema_for::<FileEscalation>(),
            "record_outcome" => args::schema_for::<RecordOutcome>(),
            "resolve_issue" => args::schema_for::<ResolveIssue>(),
            _ => return None,
        };
        Some(Tool {
            name: name.to_string(),
            description: schema["description"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            input_schema: schema,
        })
    }

    /// The arguments as the tool's type, or the problem with the path to
    /// the argument it is in.
    fn parse<T: DeserializeOwned + JsonSchema>(
        name: &str,
        arguments: Value,
    ) -> std::result::Result<T, Problems> {
        serde_path_to_error::deserialize(arguments).map_err(|error| {
            let path = error.path().to_string();
            let inner = error.into_inner();
            vec![if path == "." {
                format!("{name}'s arguments are not valid: {inner}")
            } else {
                format!("{name}'s argument {path} is not valid: {inner}")
            }]
        })
    }

    /// Adds a problem when `issue` is not one the session may file for.
    fn check_scope(&self, issue: &str, problems: &mut Problems) -> bool {
        let in_scope = self.session.issues.iter().any(|id| id == issue);
        if !in_scope {
            problems.push(format!("issue {issue} is not in this session's scope"));
        }
        in_scope
    }

    /// The marker that `issue` was filed this session. Markers are files, so
    /// a filing stands even when the harness restarts the server.
    fn filed_marker(&self, issue: &str) -> PathBuf {
        self.dir.join("filed").join(issue)
    }
}

impl Handler for Server {
    fn tools(&self) -> Vec<Tool> {
        self.session
            .tools
            .iter()
            .filter_map(|name| Self::describe(name))
            .collect()
    }

    fn call(&mut self, name: &str, arguments: Value) -> CallResult {
        let result = match name {
            "file_triage" => Self::parse(name, arguments).and_then(|args| file_triage(self, args)),
            "file_escalation" => {
                Self::parse(name, arguments).and_then(|args| file_escalation(self, args))
            }
            "record_outcome" => {
                Self::parse(name, arguments).and_then(|args| record_outcome(self, args))
            }
            "resolve_issue" => Self::parse(name, arguments).and_then(|args: ResolveIssue| {
                let mut problems = Vec::new();
                if !self.check_scope(&args.issue, &mut problems) {
                    return Err(problems);
                }
                resolve_issue(
                    &self.ledger,
                    &self.rad,
                    &self.session.did,
                    &self.session.rid,
                    &args,
                    OffsetDateTime::now_utc(),
                )
            }),
            other => Err(vec![format!("no tool named {other} in this session")]),
        };
        let mut answer = match result {
            Ok(text) => CallResult {
                text,
                is_error: false,
            },
            Err(problems) => CallResult {
                text: problems.join("\n"),
                is_error: true,
            },
        };
        if let Some(failure) = self.log_failure.take() {
            answer.text.push('\n');
            answer.text.push_str(&failure);
        }
        answer
    }

    /// Appends a line to the log. A failure is written to standard error and
    /// named in the next tool answer: the log is how the works knows the
    /// server started.
    fn log(&mut self, line: &Value) {
        if let Err(error) = writeln!(self.log, "{line}") {
            let failure = format!("cannot write the tool log {LOG}: {error}");
            eprintln!("dispatch tools: {failure}");
            self.log_failure = Some(failure);
        }
    }
}

/// Whether the server of this session ever received initialize.
#[must_use]
pub fn started(session_dir: &Path) -> bool {
    fs::read_to_string(session_dir.join(LOG)).is_ok_and(|log| {
        log.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|line| line["message"]["method"] == "initialize")
    })
}

/// Files the triage of one issue: its record, carrying over what the loop
/// did before, and for an escalation the escalation it raises.
///
/// # Errors
///
/// Returns every problem found with the filing, or the failure to write it.
pub fn file_triage(s: &mut Server, args: FileTriage) -> std::result::Result<String, Problems> {
    let mut problems = Vec::new();
    if s.check_scope(&args.issue, &mut problems) && s.filed_marker(&args.issue).exists() {
        problems.push(format!(
            "issue {} is already filed this session; the first filing stands",
            args.issue
        ));
    }
    check_outcome(&args.outcome, s.session.date, &mut problems);
    nonempty("evidence", &args.evidence, &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    let rid = s.session.rid.clone();
    let head_file = s.dir.join("issues").join(format!("{}.head", args.issue));
    let head = fs::read_to_string(&head_file)
        .map(|text| text.trim().to_string())
        .map_err(|error| {
            vec![format!(
                "issue {} has no staged history head: cannot read {}: {error}",
                args.issue,
                head_file.display()
            )]
        })?;
    let existing = s
        .ledger
        .triage(&rid, &args.issue)?
        .ok_or_else(|| vec![format!("issue {} has no record in the ledger", args.issue)])?;
    let mut raised = None;
    let outcome = match args.outcome {
        TriageOutcome::Routine { acceptance } => Outcome::Routine { acceptance },
        TriageOutcome::Clarify { question } => Outcome::Clarify { question },
        TriageOutcome::Route {
            destination,
            title,
            description,
        } => Outcome::Route {
            destination,
            title,
            description,
        },
        TriageOutcome::Defer { reason, revisit } => Outcome::Defer { reason, revisit },
        TriageOutcome::Escalate { decision, options } => {
            let id = raise(
                s,
                Some(args.issue.clone()),
                None,
                decision.clone(),
                options.clone(),
                args.evidence.clone(),
            )?;
            raised = Some(id.clone());
            Outcome::Escalate {
                decision,
                options,
                escalation: id,
            }
        }
    };
    let record = TriageRecord {
        format_version: FORMAT_VERSION,
        rid: rid.clone(),
        issue: args.issue.clone(),
        title: existing.title,
        author: existing.author,
        judged_at: OffsetDateTime::now_utc(),
        history_head: head,
        outcome,
        evidence: args.evidence,
        prior: existing.prior,
        writes: existing.writes,
        execution: existing.execution,
        follow_ups: existing.follow_ups,
        status: RecordStatus::Open,
        standing_listed: None,
    };
    s.ledger.write_triage(&record)?;
    let marker = s.filed_marker(&args.issue);
    if let Some(parent) = marker.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| vec![format!("cannot create {}: {error}", parent.display())])?;
    }
    File::create(&marker)
        .map_err(|error| vec![format!("cannot write {}: {error}", marker.display())])?;
    let path = s.ledger.triage_path(&rid, &args.issue)?;
    let shown = path
        .strip_prefix(s.ledger.root())
        .unwrap_or(&path)
        .display();
    Ok(match raised {
        Some(id) => format!("filed {shown} and raised {id}"),
        None => format!("filed {shown}"),
    })
}

/// Raises an escalation that is not the triage of one issue.
///
/// # Errors
///
/// Returns every problem found with the escalation, or the failure to write it.
pub fn file_escalation(
    s: &mut Server,
    args: FileEscalation,
) -> std::result::Result<String, Problems> {
    let mut problems = Vec::new();
    if let Some(issue) = &args.issue {
        s.check_scope(issue, &mut problems);
    }
    nonempty("decision", &args.decision, &mut problems);
    nonempty("evidence", &args.evidence, &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    let id = raise(
        s,
        args.issue,
        args.patch,
        args.decision,
        args.options,
        args.evidence,
    )?;
    Ok(format!("raised {id}"))
}

/// Records what a launch did for one issue in the session, and its follow-ups
/// in the issue's triage record, each once.
///
/// # Errors
///
/// Returns every problem found with the report, or the failure to write it.
pub fn record_outcome(
    s: &mut Server,
    args: RecordOutcome,
) -> std::result::Result<String, Problems> {
    let mut problems = Vec::new();
    s.check_scope(&args.issue, &mut problems);
    match &args.result {
        WorkResult::Patch { patch, .. } | WorkResult::Reviewed { patch, .. } => {
            if !is_full_id(patch) {
                problems.push("patch must be a full patch ID".to_string());
            }
        }
        WorkResult::NotRoutine { reason } | WorkResult::Failed { reason } => {
            nonempty("reason", reason, &mut problems);
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    if !args.follow_ups.is_empty() {
        let mut record = s
            .ledger
            .triage(&s.session.rid, &args.issue)?
            .ok_or_else(|| vec![format!("issue {} has no record in the ledger", args.issue)])?;
        for follow_up in args.follow_ups {
            let known = record
                .follow_ups
                .iter()
                .any(|f| f.title == follow_up.title && f.description == follow_up.description);
            if !known {
                record.follow_ups.push(FollowUp {
                    title: follow_up.title,
                    description: follow_up.description,
                    opened_as: None,
                });
            }
        }
        s.ledger.write_triage(&record)?;
    }
    let outcome = WorkOutcome {
        format_version: FORMAT_VERSION,
        issue: args.issue,
        result: args.result,
    };
    json::write_atomic(&outcome_path(&s.dir, &outcome.issue), &outcome)?;
    Ok(format!("recorded the outcome of issue {}", outcome.issue))
}

/// Makes the closing write to an issue the works has resolved, through the
/// write bound: a comment naming the patch and the merged commit, then the
/// state solved. The write is recorded, with the issue's history head after
/// it, only once both have been made, so a write that did not complete never
/// refuses the next attempt. Each half is made only when the forge does not
/// already show it, so an attempt that follows one that failed partway never
/// repeats the comment or the state change.
///
/// # Errors
///
/// Returns the bound's refusal, or the failure to read or write the forge or
/// the ledger.
pub fn resolve_issue(
    ledger: &Ledger,
    rad: &Rad,
    did: &str,
    rid: &str,
    args: &ResolveIssue,
    now: OffsetDateTime,
) -> std::result::Result<String, Problems> {
    let mut record = ledger
        .triage(rid, &args.issue)?
        .ok_or_else(|| vec![format!("issue {} has no record in the ledger", args.issue)])?;
    let history = rad.issue_history(rid, &args.issue)?;
    let escalations = ledger.escalations()?;
    let answered = bound::answered_since(&escalations, rid, &args.issue);
    if let Permit::Refused(reason) = bound::may_write(&record, &history, did, answered) {
        return Err(vec![reason]);
    }
    let body = format!(
        "Resolved by patch {}, merged as {}.",
        args.patch, args.commit
    );
    // The forge is the ground truth of what an earlier attempt made: only the
    // loop's own comment with exactly this text counts as made.
    let shown = rad.issue(rid, &args.issue)?;
    let commented = shown
        .comments
        .iter()
        .any(|comment| comment.author == did && comment.body == body);
    if !commented {
        rad.comment(rid, &args.issue, &body)?;
    }
    if shown.state != IssueState::Solved {
        rad.set_state(rid, &args.issue, IssueState::Solved)
            .map_err(|error| {
                vec![format!(
                    "issue {} has the closing comment but is not solved, and nothing is \
                     recorded: {error}",
                    args.issue
                )]
            })?;
    }
    // Both halves are on the forge. The head recorded is the loop's own latest
    // operation, so an operation another identity makes after it still counts
    // as since the write. When the history cannot be read again, the head
    // before the writes stands in: what follows it is the loop's own, which
    // neither the bound nor reconcile counts.
    let (head, note) = match rad.issue_history(rid, &args.issue) {
        Ok(after) => {
            let mine = after.ops.iter().rev().find(|op| op.author == did);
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
        kind: WriteKind::Resolved {
            patch: args.patch.clone(),
            commit: args.commit.clone(),
        },
        at: now,
        history_head_after: head.clone(),
    });
    record.history_head = head;
    record.status = RecordStatus::Resolved;
    ledger.write_triage(&record)?;
    Ok(format!(
        "resolved issue {}: comment and state solved{note}",
        args.issue
    ))
}

/// Allocates the next escalation id for the session's day and writes the
/// escalation.
fn raise(
    s: &Server,
    issue: Option<String>,
    patch: Option<String>,
    decision: String,
    options: Vec<String>,
    evidence: String,
) -> std::result::Result<String, Problems> {
    let id = s.ledger.next_escalation_id(s.session.date)?;
    let escalation = Escalation {
        format_version: FORMAT_VERSION,
        id: id.clone(),
        rid: s.session.rid.clone(),
        issue,
        raised: s.session.date,
        decision,
        options,
        evidence,
        patch,
        status: EscalationStatus::Standing,
    };
    s.ledger.write_escalation(&escalation)?;
    Ok(id)
}

/// Adds every problem with an outcome's own fields.
fn check_outcome(outcome: &TriageOutcome, today: Date, problems: &mut Problems) {
    match outcome {
        TriageOutcome::Routine { acceptance } => nonempty("acceptance", acceptance, problems),
        TriageOutcome::Clarify { question } => nonempty("question", question, problems),
        TriageOutcome::Route { destination, .. } => {
            let named = |prefix: &str| {
                destination
                    .strip_prefix(prefix)
                    .is_some_and(|rest| !rest.trim().is_empty())
            };
            if !named("rad:") && !named("loop:") {
                problems.push("destination must be a repository RID or loop:<name>".to_string());
            }
        }
        TriageOutcome::Defer { reason, revisit } => {
            nonempty("reason", reason, problems);
            if let Revisit::After { date } = revisit
                && *date <= today
            {
                let shown = date
                    .format(crate::ledger::records::DATE_FORMAT)
                    .expect("a date formats as year-month-day");
                problems.push(format!("revisit after {shown} is not after today"));
            }
        }
        TriageOutcome::Escalate { decision, .. } => nonempty("decision", decision, problems),
    }
}

fn nonempty(field: &str, value: &str, problems: &mut Problems) {
    if value.trim().is_empty() {
        problems.push(format!("{field} must not be empty"));
    }
}

/// A full object id: 40 hexadecimal characters.
fn is_full_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A failure of the works' own machinery, as the one problem a tool reports.
impl From<Error> for Problems {
    fn from(error: Error) -> Problems {
        vec![error.to_string()]
    }
}
