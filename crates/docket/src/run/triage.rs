//! The Triage stage: the triage worker launched over every issue that awaits
//! triage, once more for any it left unfiled, and the route and clarify
//! writes the works makes from what was filed.

use super::{Run, execute, sync};
use crate::catalog::Role;
use crate::config::Repository;
use crate::doctrine;
use crate::error::{Context, Error, Result};
use crate::forge::{Issue, IssueHistory, IssueState, Rad};
use crate::json;
use crate::launch::{Finished, Launch};
use crate::ledger::records::{
    DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, Invalidation, Outcome, PriorOutcome,
    RecordStatus, Stage, Step, TriageRecord, WriteKind,
};
use crate::process;
use crate::tools::bound::{self, Permit};
use crate::tools::session::{self, Session};
use serde::Serialize;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use time::OffsetDateTime;

/// Triages each served repository's issues that await triage, then makes
/// the route and clarify writes its records call for.
///
/// # Errors
///
/// Returns a signal received, or the failure to stage, launch, or read or
/// write the ledger. What one issue or write could not do is listed as
/// unfinished, or noted, and the stage goes on.
pub fn run(r: &mut Run) -> Result<()> {
    let mut notes = Vec::new();
    let repositories = r.config.repositories.clone();
    for repository in &repositories {
        r.check_interrupt()?;
        triage_repository(r, repository, &mut notes)?;
        notes.extend(apply_writes(r, repository)?);
    }
    r.finish_stage(Stage::Triage, notes)
}

/// Launches the triage worker over the issues of `repo` that await triage,
/// and once more over those it left unfiled.
fn triage_repository(r: &mut Run, repo: &Repository, notes: &mut Vec<String>) -> Result<()> {
    let name = &repo.name;
    let mut issues = Vec::new();
    let mut histories = Vec::new();
    let mut records = Vec::new();
    let sub_issues = sync::noted_sub_issues(&r.journal, name).unwrap_or_default();
    for record in r.ledger.triages(&repo.rid)? {
        if record.status != RecordStatus::Untriaged || sub_issues.contains(&record.issue) {
            continue;
        }
        let read = r
            .rad
            .issue(&repo.rid, &record.issue)
            .and_then(|issue| Ok((issue, r.rad.issue_history(&repo.rid, &record.issue)?)));
        match read {
            Ok((issue, history)) => {
                issues.push(issue);
                histories.push(history);
                records.push(record);
            }
            Err(error) => r.journal.unfinished.push(format!(
                "{name} {} could not be read for triage: {error}",
                short(&record.issue)
            )),
        }
    }
    if issues.is_empty() {
        notes.push(format!("{name}: no issues await triage"));
        return Ok(());
    }
    if r.past_deadline() {
        r.journal.unfinished.push(format!(
            "the deadline passed before the triage of {name}; no launch was made"
        ));
        return Ok(());
    }
    let session = stage_session(r, repo, &issues, &histories, &records)?;
    let clone = sync::clone_path(&r.config, repo);
    let worktree = worktree_path(r, repo)?;
    add_worktree(&clone, &worktree, &repo.target)?;
    let launched = cover(r, repo, &session, &worktree, &issues, &histories, &records);
    if let Err(error) = remove_worktree(&clone, &worktree) {
        notes.push(format!("{name}: the triage worktree was left: {error}"));
    }
    notes.push(launched?);
    notes.extend(ended_executions(r, repo, &records)?);
    Ok(())
}

/// Lists, for the operator, each execution that was under way before the
/// triage and that a judgment other than routine ended, with the patch it
/// leaves open, and discards its worktree and branch. Returns the notes.
fn ended_executions(
    r: &mut Run,
    repo: &Repository,
    staged: &[TriageRecord],
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for before in staged {
        let Some(execution) = before.execution.as_ref().filter(|e| e.step.is_live()) else {
            continue;
        };
        let Some(now) = r.ledger.triage(&repo.rid, &before.issue)? else {
            continue;
        };
        if now.execution.as_ref().map(|e| e.step) != Some(Step::Ended) {
            continue;
        }
        let shown = execute::shown(repo, &now);
        let judged = match &now.outcome {
            Some(Outcome::Escalate { escalation, .. }) => format!("escalated as {escalation}"),
            Some(Outcome::Clarify { .. }) => "judged to need a clarification".to_string(),
            Some(Outcome::Route { .. }) => "judged to belong elsewhere".to_string(),
            Some(Outcome::Defer { .. }) => "deferred".to_string(),
            Some(Outcome::Routine { .. }) | None => "judged afresh".to_string(),
        };
        let left = match &execution.patch {
            Some(patch) => format!("; patch {patch} is left open"),
            None => String::new(),
        };
        let line = format!(
            "{shown}: the issue changed and was {judged}, so its execution ended at {}{left}",
            execute::step_name(execution.step)
        );
        r.journal.unfinished.push(line.clone());
        notes.push(line);
        let clone = sync::clone_path(&r.config, repo);
        if let Err(error) =
            execute::discard(&clone, &execution.worktree, &execute::branch(&now.issue))
        {
            notes.push(format!("{shown}: the worktree was left: {error}"));
        }
    }
    Ok(notes)
}

/// Launches the worker over every issue staged in `session`, then once more
/// over those it left unfiled, and lists the ones still unfiled. Returns the
/// stage's note on the launches.
fn cover(
    r: &mut Run,
    repo: &Repository,
    session: &Path,
    worktree: &Path,
    issues: &[Issue],
    histories: &[IssueHistory],
    records: &[TriageRecord],
) -> Result<String> {
    let name = &repo.name;
    let ids: Vec<String> = issues.iter().map(|issue| issue.id.clone()).collect();
    let first = prompt(repo, session, worktree, &ids);
    let finished = launch_worker(r, session, worktree, first.clone())?;
    let mut unfiled = unfiled(session, &ids);
    let mut launches = 1_u8;
    if let Some(problem) = problem(&finished) {
        r.journal
            .unfinished
            .push(format!("the triage worker of {name} {problem}"));
    }
    // A launch that failed has been relaunched once already when it crashed,
    // or would fail again as it did; one that finished or ran out of time is
    // given the issues it left.
    let relaunch = !unfiled.is_empty()
        && !matches!(
            finished,
            Finished::Failed { .. } | Finished::Unsettled { .. }
        );
    if relaunch && r.past_deadline() {
        r.journal.unfinished.push(format!(
            "the deadline passed before the second triage launch of {name}; none was made"
        ));
    } else if relaunch {
        let left: Vec<usize> = (0..ids.len())
            .filter(|&n| unfiled.contains(&ids[n]))
            .collect();
        let repair = stage_into(
            r,
            &session.join("repair"),
            repo,
            &left.iter().map(|&n| issues[n].clone()).collect::<Vec<_>>(),
            &left
                .iter()
                .map(|&n| histories[n].clone())
                .collect::<Vec<_>>(),
            &left.iter().map(|&n| records[n].clone()).collect::<Vec<_>>(),
        )?;
        let text = repair_prompt(&first, &repair, &unfiled);
        let finished = launch_worker(r, &repair, worktree, text)?;
        launches += 1;
        if let Some(problem) = problem(&finished) {
            r.journal
                .unfinished
                .push(format!("the second triage worker of {name} {problem}"));
        }
        unfiled = self::unfiled(&repair, &unfiled);
    }
    for id in &unfiled {
        r.journal
            .unfinished
            .push(format!("triage of {id} was not filed"));
    }
    Ok(format!(
        "{name}: {} of {} issues triaged in {}",
        ids.len() - unfiled.len(),
        ids.len(),
        if launches == 1 {
            "one launch"
        } else {
            "two launches"
        }
    ))
}

/// What went wrong with a launch, as the end of a sentence naming it.
fn problem(finished: &Finished) -> Option<String> {
    match finished {
        Finished::Done { .. } => None,
        Finished::Failed { reason } => Some(format!("failed: {reason}")),
        Finished::Unsettled { reason } => Some(format!("came to no result: {reason}")),
        Finished::Stopped { after } => Some(format!(
            "was stopped at its timeout after {} minutes",
            after.as_secs() / 60
        )),
    }
}

/// Launches the triage worker in `worktree` for the session staged in
/// `session`.
fn launch_worker(r: &mut Run, session: &Path, worktree: &Path, prompt: String) -> Result<Finished> {
    let launch = Launch {
        role: Role::Triage,
        binding: r.catalog.binding(Role::Triage)?,
        cwd: worktree.to_path_buf(),
        prompt,
        session: session.to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(u64::from(r.config.run.worker_timeout_minutes) * 60),
        issue: None,
        guards: r.guards.clone(),
        ssh_auth_sock: r.config.identity.ssh_auth_sock.clone(),
        deadline: r.journal.deadline_at,
    };
    r.launch(&launch)
}

/// The issues among `ids` that have no filing in `session`.
fn unfiled(session: &Path, ids: &[String]) -> Vec<String> {
    ids.iter()
        .filter(|id| !session.join("filed").join(id).exists())
        .cloned()
        .collect()
}

/// Stages the triage session of `repo` in `<work>/runs/<date>/triage/<name>/`
/// and returns its directory: `tools.json` scoped to the issues,
/// `issues/<id>.md` and `issues/<id>.head` for each, `prior/<id>.json` for
/// each with earlier judgments in `prior`, and `corrections.md`.
///
/// # Errors
///
/// Returns the failure to read the ledger or write the files.
pub fn stage_session(
    r: &Run,
    repo: &Repository,
    issues: &[Issue],
    histories: &[IssueHistory],
    prior: &[TriageRecord],
) -> Result<PathBuf> {
    let dir = r
        .config
        .work
        .join("runs")
        .join(date(r)?)
        .join("triage")
        .join(&repo.name);
    stage_into(r, &dir, repo, issues, histories, prior)
}

/// Stages a triage session in `dir`; see [`stage_session`].
fn stage_into(
    r: &Run,
    dir: &Path,
    repo: &Repository,
    issues: &[Issue],
    histories: &[IssueHistory],
    prior: &[TriageRecord],
) -> Result<PathBuf> {
    let escalations = r.ledger.escalations()?;
    let staged = dir.join("issues");
    for directory in [&staged, &dir.join("prior")] {
        fs::create_dir_all(directory)
            .context(|| format!("cannot create {}", directory.display()))?;
    }
    for (index, issue) in issues.iter().enumerate() {
        json::write_text_atomic(&staged.join(format!("{}.md", issue.id)), &issue.render())?;
        let head = histories
            .get(index)
            .ok_or_else(|| Error::new(format!("issue {} has no history to stage", issue.id)))?
            .head();
        json::write_text_atomic(
            &staged.join(format!("{}.head", issue.id)),
            &format!("{head}\n"),
        )?;
        let earlier = prior
            .iter()
            .find(|record| record.issue == issue.id)
            .map_or(&[][..], |record| record.prior.as_slice());
        let path = dir.join("prior").join(format!("{}.json", issue.id));
        if earlier.is_empty() {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::new(format!(
                        "cannot remove {}: {error}",
                        path.display()
                    )));
                }
            }
            continue;
        }
        let staged_prior = StagedPrior {
            format_version: FORMAT_VERSION,
            issue: &issue.id,
            prior: earlier
                .iter()
                .map(|earlier| StagedOutcome {
                    earlier,
                    escalation_status: answered_how(earlier, &escalations),
                })
                .collect(),
        };
        json::write_atomic(&path, &staged_prior)?;
    }
    let corrections = r.ledger.corrections_text()?;
    let corrections = if corrections.trim().is_empty() {
        "No corrections are recorded.\n".to_string()
    } else {
        corrections
    };
    json::write_text_atomic(&dir.join("corrections.md"), &corrections)?;
    session::write(
        dir,
        &Session {
            format_version: FORMAT_VERSION,
            role: Role::Triage,
            ledger: r.ledger.root().to_path_buf(),
            rid: repo.rid.clone(),
            repository: repo.name.clone(),
            date: r.date,
            issues: issues.iter().map(|issue| issue.id.clone()).collect(),
            tools: session::tools_for(Role::Triage),
            did: r.config.identity.did.clone(),
            rad_bin: r.config.harnesses.rad_bin.clone(),
            rad_home: r.config.identity.rad_home.clone(),
        },
    )?;
    Ok(dir.to_path_buf())
}

/// The earlier judgments of one issue, as the session stages them.
#[derive(Serialize)]
struct StagedPrior<'a> {
    format_version: u32,
    issue: &'a str,
    prior: Vec<StagedOutcome<'a>>,
}

/// One earlier judgment, and for one an operator answer invalidated, whether
/// the operator answered the escalation or withdrew it.
#[derive(Serialize)]
struct StagedOutcome<'a> {
    #[serde(flatten)]
    earlier: &'a PriorOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    escalation_status: Option<&'static str>,
}

fn answered_how(earlier: &PriorOutcome, escalations: &[Escalation]) -> Option<&'static str> {
    let Invalidation::Answer { escalation } = &earlier.invalidated_by else {
        return None;
    };
    let found = escalations.iter().find(|e| &e.id == escalation)?;
    match found.status {
        EscalationStatus::Answered { .. } => Some("answered"),
        EscalationStatus::Withdrawn => Some("withdrawn"),
        EscalationStatus::Standing | EscalationStatus::Unreadable { .. } => None,
    }
}

/// The triage worker's prompt over the issues staged in `session`, for the
/// repository checked out at `worktree`.
#[must_use]
pub fn prompt(repo: &Repository, session: &Path, worktree: &Path, issue_ids: &[String]) -> String {
    let mut issues = String::new();
    for id in issue_ids {
        let _ = write!(
            issues,
            "- {id}: {}",
            session.join("issues").join(format!("{id}.md")).display()
        );
        let prior = session.join("prior").join(format!("{id}.json"));
        if prior.is_file() {
            let _ = write!(issues, "; earlier judgments: {}", prior.display());
        }
        issues.push('\n');
    }
    doctrine::TRIAGE
        .replace("{{session}}", &session.display().to_string())
        .replace("{{repository}}", &repo.name)
        .replace("{{rid}}", &repo.rid)
        .replace("{{worktree}}", &worktree.display().to_string())
        .replace("{{issues}}", issues.trim_end())
        .replace(
            "{{corrections}}",
            &session.join("corrections.md").display().to_string(),
        )
}

/// The second launch's prompt: the first one, then the issues it left
/// unfiled, whose filings `session` takes.
fn repair_prompt(first: &str, session: &Path, unfiled: &[String]) -> String {
    let listed: Vec<String> = unfiled.iter().map(|id| format!("- {id}")).collect();
    doctrine::REPAIR
        .replace("{{session}}", &session.display().to_string())
        .replace("{{unfiled}}", &listed.join("\n"))
        .replacen("{{prompt}}", first.trim_end(), 1)
}

/// Makes the writes the records of `repo` call for and returns the notes on
/// them. Every open record judged a route and not routed since is routed,
/// whether a worker filed the route or an operator's answer set it: a
/// destination repository gets the issue, and this issue a comment naming it
/// and the state closed. Every open record judged a clarify and not asked
/// since asks an outside author its question on the issue, and becomes an
/// escalation for an author who is a WeForge identity. A write the forge
/// could not make is therefore tried again on the next run. Every write to an issue passes the write bound; a
/// refusal is noted.
///
/// # Errors
///
/// Returns the failure to read or write the ledger. A write the forge could
/// not make is listed as unfinished.
pub fn apply_writes(r: &mut Run, repo: &Repository) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let mut weforge: Option<Vec<String>> = None;
    let sub_issues = sync::noted_sub_issues(&r.journal, &repo.name).unwrap_or_default();
    for record in r.ledger.triages(&repo.rid)? {
        if record.status != RecordStatus::Open || sub_issues.contains(&record.issue) {
            continue;
        }
        let made = match &record.outcome {
            Some(Outcome::Route { .. })
                if !written_since_judged(&record, |kind| {
                    matches!(kind, WriteKind::Routed { .. })
                }) =>
            {
                route(r, repo, record)?
            }
            Some(Outcome::Clarify { .. })
                if !written_since_judged(&record, |kind| *kind == WriteKind::Clarified) =>
            {
                if weforge.is_none() {
                    match weforge_identities(r) {
                        Ok(identities) => weforge = Some(identities),
                        Err(error) => {
                            r.journal.unfinished.push(format!(
                                "{} {}: the clarify was not made, since the WeForge \
                                 identities could not be read: {error}",
                                repo.name,
                                short(&record.issue)
                            ));
                            continue;
                        }
                    }
                }
                let identities = weforge.as_deref().unwrap_or_default();
                clarify(r, repo, record, identities)?
            }
            _ => continue,
        };
        match made {
            Made::Note(note) => notes.push(note),
            Made::Unfinished(line) => r.journal.unfinished.push(line),
        }
    }
    Ok(notes)
}

/// What one write came to.
enum Made {
    /// Done, or refused by the bound: a note for the stage.
    Note(String),
    /// Not done, for the briefing's unfinished work.
    Unfinished(String),
}

/// Whether the record holds a write of the kind since it was judged.
pub(super) fn written_since_judged(
    record: &TriageRecord,
    kind: impl Fn(&WriteKind) -> bool,
) -> bool {
    record
        .writes
        .iter()
        .any(|write| kind(&write.kind) && write.at >= record.judged_at)
}

/// The loop's own identity, the operator's and every delegate of a served
/// repository.
fn weforge_identities(r: &Run) -> Result<Vec<String>> {
    let mut identities = vec![
        r.config.identity.did.clone(),
        r.config.ledger.operator_did.clone(),
    ];
    for repository in &r.config.repositories {
        identities.extend(r.rad.delegates(&repository.rid)?);
    }
    Ok(identities)
}

/// Whether the bound lets the loop write to the record's issue now: the
/// answer time to write with, or the reason it does not.
fn permit(
    r: &Run,
    repo: &Repository,
    record: &TriageRecord,
) -> Result<std::result::Result<Option<OffsetDateTime>, String>> {
    let history = r.rad.issue_history(&repo.rid, &record.issue)?;
    let since = bound::answered_since(&r.ledger.escalations()?, &repo.rid, &record.issue);
    Ok(
        match bound::may_write(record, &history, &r.config.identity.did, since) {
            Permit::Allowed => Ok(since),
            Permit::Refused(reason) => Err(reason),
        },
    )
}

/// Routes the record's issue to its destination.
fn route(r: &Run, repo: &Repository, mut record: TriageRecord) -> Result<Made> {
    let Some(Outcome::Route {
        destination,
        title,
        description,
    }) = record.outcome.clone()
    else {
        return Err(Error::new("only a route is routed"));
    };
    let shown = format!("{} {}", repo.name, short(&record.issue));
    if destination.starts_with("loop:") {
        return Ok(Made::Unfinished(format!(
            "{shown}: route to {destination} has no destination repository"
        )));
    }
    let not_made = |error: &dyn std::fmt::Display| {
        Made::Unfinished(format!(
            "{shown}: the route to {destination} was not made: {error}"
        ))
    };
    let since = match permit(r, repo, &record) {
        Ok(Ok(since)) => since,
        Ok(Err(reason)) => {
            return Ok(Made::Note(format!(
                "{shown}: the route to {destination} was refused: {reason}"
            )));
        }
        Err(error) => return Ok(not_made(&error)),
    };
    let me = &r.config.identity.did;
    let body = format!(
        "{}\n\nRequested by issue {} of {} ({}).",
        description.trim_end(),
        record.issue,
        repo.name,
        repo.rid
    );
    let opened = match opened_before(&r.rad, &destination, me, &title, &body) {
        Ok(Some(id)) => Ok(id),
        Ok(None) => r.rad.open_issue(&destination, &title, &body),
        Err(error) => Err(error),
    };
    let new_issue = match opened {
        Ok(id) => id,
        Err(error) => return Ok(not_made(&error)),
    };
    let write = bound::Write {
        comment: format!(
            "This change belongs to {destination}, where it is requested as issue {new_issue}."
        ),
        state: Some(IssueState::Closed),
        kind: WriteKind::Routed {
            new_issue: new_issue.clone(),
            destination: destination.clone(),
        },
    };
    let now = OffsetDateTime::now_utc();
    match bound::write(&r.rad, me, &repo.rid, &mut record, since, write, now) {
        Ok(note) => {
            record.status = RecordStatus::Closed;
            r.ledger.write_triage(&record)?;
            Ok(Made::Note(format!(
                "{shown}: routed to issue {new_issue} in {destination} and closed{note}"
            )))
        }
        Err(problems) => Ok(Made::Unfinished(format!(
            "{shown}: issue {new_issue} was opened in {destination}, but this issue was not \
             closed: {}",
            problems.join("; ")
        ))),
    }
}

/// The issue the loop already opened in `rid` with this title and
/// description, as when an earlier route opened it and could not close its
/// source, or an earlier follow-up was opened but its id not recorded.
pub(super) fn opened_before(
    rad: &Rad,
    rid: &str,
    me: &str,
    title: &str,
    body: &str,
) -> Result<Option<String>> {
    for id in rad.issue_ids(rid)? {
        let issue = rad.issue(rid, &id)?;
        if issue.author == me && issue.title == title && issue.body.trim_end() == body.trim_end() {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Asks the record's question of its issue's author: on the issue when the
/// author is an outside identity, in the briefing as an escalation when the
/// author is a WeForge identity, one of `weforge`.
fn clarify(
    r: &Run,
    repo: &Repository,
    mut record: TriageRecord,
    weforge: &[String],
) -> Result<Made> {
    let Some(Outcome::Clarify { question }) = record.outcome.clone() else {
        return Err(Error::new("only a clarify is asked"));
    };
    let shown = format!("{} {}", repo.name, short(&record.issue));
    if weforge.contains(&record.author) {
        let id = r.ledger.next_escalation_id(r.date)?;
        r.ledger.write_escalation(&Escalation {
            format_version: FORMAT_VERSION,
            id: id.clone(),
            rid: repo.rid.clone(),
            issue: Some(record.issue.clone()),
            raised: r.date,
            decision: question.clone(),
            options: Vec::new(),
            evidence: format!(
                "The triage asks this of the issue's author, {}, a WeForge identity, whom the \
                 briefing reaches. {}",
                record.author, record.evidence
            ),
            patch: None,
            status: EscalationStatus::Standing,
        })?;
        record.outcome = Some(Outcome::Escalate {
            decision: question,
            options: Vec::new(),
            escalation: id.clone(),
        });
        r.ledger.write_triage(&record)?;
        return Ok(Made::Note(format!(
            "{shown}: its author is a WeForge identity, so the question is escalation {id}"
        )));
    }
    let since = match permit(r, repo, &record) {
        Ok(Ok(since)) => since,
        Ok(Err(reason)) => {
            return Ok(Made::Note(format!(
                "{shown}: the question was refused: {reason}"
            )));
        }
        Err(error) => {
            return Ok(Made::Unfinished(format!(
                "{shown}: the question was not asked: {error}"
            )));
        }
    };
    let write = bound::Write {
        comment: question,
        state: None,
        kind: WriteKind::Clarified,
    };
    let me = &r.config.identity.did;
    let now = OffsetDateTime::now_utc();
    match bound::write(&r.rad, me, &repo.rid, &mut record, since, write, now) {
        Ok(note) => {
            r.ledger.write_triage(&record)?;
            Ok(Made::Note(format!("{shown}: asked its author{note}")))
        }
        Err(problems) => Ok(Made::Unfinished(format!(
            "{shown}: the question was not asked: {}",
            problems.join("; ")
        ))),
    }
}

/// `<work>/worktrees/<name>/triage-<date>`.
fn worktree_path(r: &Run, repo: &Repository) -> Result<PathBuf> {
    Ok(r.config
        .work
        .join("worktrees")
        .join(&repo.name)
        .join(format!("triage-{}", date(r)?)))
}

/// A fresh worktree of `clone` at `path`, detached at `rad/<target>`,
/// replacing one an interrupted run left.
fn add_worktree(clone: &Path, path: &Path, target: &str) -> Result<()> {
    remove_worktree(clone, path)?;
    git(
        clone,
        &[
            "worktree".as_ref(),
            "add".as_ref(),
            "--quiet".as_ref(),
            "--detach".as_ref(),
            path.as_os_str(),
            format!("rad/{target}").as_ref(),
        ],
    )
}

/// Removes the worktree at `path`, when there is one, with whatever the
/// worker left in it.
pub(super) fn remove_worktree(clone: &Path, path: &Path) -> Result<()> {
    if path.exists() {
        let removed = git(
            clone,
            &[
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                path.as_os_str(),
            ],
        );
        if removed.is_err() && path.exists() {
            fs::remove_dir_all(path).context(|| format!("cannot remove {}", path.display()))?;
        }
    }
    git(clone, &["worktree".as_ref(), "prune".as_ref()])
}

pub(super) fn git(clone: &Path, args: &[&std::ffi::OsStr]) -> Result<()> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null()),
        process::LOCAL,
    )
    .context(|| format!("cannot run git in {}", clone.display()))?;
    if !output.status.success() {
        let words: Vec<_> = args.iter().map(|word| word.to_string_lossy()).collect();
        return Err(Error::new(format!(
            "git {} in {} failed ({}): {}",
            words.join(" "),
            clone.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

pub(super) fn date(r: &Run) -> Result<String> {
    r.date
        .format(DATE_FORMAT)
        .map_err(|error| Error::new(error.to_string()))
}

/// The first seven characters of an id, as the briefing shows it.
pub(crate) fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}
