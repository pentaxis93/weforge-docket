//! The Execute stage: each routine issue carried from the implementation
//! worker through static routing, the ship worker's review, the project's
//! checks and the works' own merge to the single closing write. Every step is
//! written to the issue's record before the next begins, so a later run
//! resumes at the step the record shows, after reading the forge.

use super::checks::{self, CheckFailure};
use super::merge::{self, Pushed};
use super::triage::{date, git, opened_before, remove_worktree, short};
use super::{Run, sync};
use crate::catalog::Role;
use crate::config::{Delivery, Repository};
use crate::doctrine;
use crate::error::{Context, Error, Result};
use crate::forge::{Issue, PatchState, PatchStatus, Review, Revision, Verdict};
use crate::json;
use crate::launch::{Finished, Launch};
use crate::ledger::records::{
    Completion, Escalation, EscalationStatus, Execution, FORMAT_VERSION, Invalidation, Outcome,
    PriorOutcome, RecordStatus, ShipLaunch, Stage, Step, TriageRecord, WriteKind,
};
use crate::process;
use crate::routing::{self, Routing};
use crate::tools::args::{ResolveIssue, WorkResult};
use crate::tools::session::{self, Session};
use crate::tools::{self, WorkOutcome};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use time::OffsetDateTime;

/// The instruction files a repository keeps at its root, in the order the
/// workers are pointed at them.
const INSTRUCTIONS: [&str; 3] = ["AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md"];

/// What the briefing says of a merged change when the repository names no
/// delivery procedure.
const NO_DELIVERY: &str = "merged, no delivery procedure";

/// Carries the routine issues of every served repository forward: those
/// whose execution a run left unfinished first, then those not yet begun,
/// each group oldest judgment first, up to the configured cap. A record's
/// steps go on past the deadline, but no worker is launched; a stage that
/// begins past it carries only the records at the merge or the closing
/// write, which launch nothing.
///
/// # Errors
///
/// Returns a signal received, or the failure to read or write the ledger.
/// What one issue could not do is listed as unfinished and the stage goes
/// on.
pub fn run(r: &mut Run) -> Result<()> {
    let mut notes = Vec::new();
    let late = r.past_deadline();
    if late {
        let missed = super::deadline_missed(Stage::Execute);
        r.journal.unfinished.push(missed.clone());
        notes.push(missed);
    }
    let (chosen, waiting) = choose(r, late)?;
    if chosen.is_empty() && !late {
        notes.push("no routine issue awaits execution".to_string());
    }
    for (repo, mut record) in chosen {
        r.check_interrupt()?;
        let shown = shown(&repo, &record);
        match step(r, &repo, &mut record) {
            Ok(()) => notes.push(format!("{shown}: {}", standing(&record))),
            Err(error) => {
                if r.interrupt.received().is_some() {
                    return Err(error);
                }
                let at = record
                    .execution
                    .as_ref()
                    .map_or("its start", |execution| step_name(execution.step));
                let line = format!("{shown}: the execution stopped at {at}: {error}");
                r.journal.unfinished.push(line.clone());
                notes.push(line);
            }
        }
    }
    if waiting > 0 {
        notes.push(format!(
            "{waiting} more routine issues wait for a later run, past the cap of {}",
            r.config.run.execution_cap
        ));
    }
    r.finish_stage(Stage::Execute, notes)
}

/// The records this run carries forward, and how many routine records the
/// cap leaves waiting. A record whose merge stands and awaits only its
/// closing write is always carried forward; any other unfinished execution
/// only while its issue is open and judged routine. When `late`, only the
/// records at the merge or the closing write are.
fn choose(r: &Run, late: bool) -> Result<(Vec<(Repository, TriageRecord)>, usize)> {
    let mut resuming = Vec::new();
    let mut fresh = Vec::new();
    for repo in &r.config.repositories {
        let sub_issues = sync::noted_sub_issues(&r.journal, &repo.name).unwrap_or_default();
        for record in r.ledger.triages(&repo.rid)? {
            if sub_issues.contains(&record.issue) {
                continue;
            }
            let routine = record.status == RecordStatus::Open
                && matches!(record.outcome, Some(Outcome::Routine { .. }));
            match record.execution.as_ref().map(|execution| execution.step) {
                Some(Step::Resolve) => resuming.push((repo.clone(), record)),
                Some(Step::Merge) if routine => resuming.push((repo.clone(), record)),
                _ if late => {}
                None | Some(Step::Done | Step::Escalated | Step::Ended) if routine => {
                    fresh.push((repo.clone(), record));
                }
                Some(_) if routine => resuming.push((repo.clone(), record)),
                _ => {}
            }
        }
    }
    resuming.sort_by_key(|(_, record)| record.judged_at);
    fresh.sort_by_key(|(_, record)| record.judged_at);
    let cap = usize::try_from(r.config.run.execution_cap).unwrap_or(usize::MAX);
    let all: Vec<_> = resuming.into_iter().chain(fresh).collect();
    let waiting = all.len().saturating_sub(cap);
    Ok((all.into_iter().take(cap).collect(), waiting))
}

/// Whether a step leaves the record for the next step now or for a later
/// run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Go,
    Wait,
}

/// Advances the record's execution step by step until it is done, escalated
/// or stopped, or a step leaves it for a later run, writing the record after
/// every step. A record with no execution, or whose last one ended, begins
/// a fresh one in a new worktree and branch.
///
/// # Errors
///
/// Returns a signal received, or the failure of Git, the forge, a launch or
/// the ledger; the record keeps the step it had reached.
pub fn step(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<()> {
    prepare(r, repo, record)?;
    loop {
        r.check_interrupt()?;
        let next = match execution(record)?.step {
            Step::Implement => implement(r, repo, record)?,
            Step::Routing => route(r, repo, record)?,
            Step::Ship => ship(r, repo, record)?,
            Step::Checks => check(r, repo, record)?,
            Step::Merge => merge(r, repo, record)?,
            Step::Resolve => resolve(r, repo, record)?,
            Step::Done | Step::Escalated | Step::Stopped | Step::Ended => return Ok(()),
        };
        if next == Next::Wait {
            return Ok(());
        }
    }
}

/// Begins a fresh execution, or readies one a run left: a stopped worker's
/// execution continues from its patch, or from the implementation when it
/// has none, and the target may move once more in this run.
fn prepare(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<()> {
    match record.execution.as_mut() {
        Some(execution)
            if !matches!(execution.step, Step::Done | Step::Escalated | Step::Ended) =>
        {
            let mut changed = false;
            if execution.step == Step::Stopped {
                execution.step = if execution.patch.is_some() {
                    Step::Routing
                } else {
                    Step::Implement
                };
                changed = true;
            }
            if execution.run != r.date {
                execution.run = r.date;
                execution.target_moves = 0;
                changed = true;
            }
            if changed {
                r.ledger.write_triage(record)?;
            }
        }
        _ => {
            let clone = sync::clone_path(&r.config, repo);
            let worktree = worktree_path(r, repo, &record.issue);
            discard(&clone, &worktree, &branch(&record.issue))?;
            record.execution = Some(Execution {
                worktree,
                step: Step::Implement,
                patch: None,
                reviewed_revision: None,
                merged_commit: None,
                review_rejections: 0,
                check_failures: 0,
                target_moves: 0,
                run: r.date,
                ship_launch: None,
            });
            r.ledger.write_triage(record)?;
        }
    }
    Ok(())
}

/// Step 1: the implementation worker opens the patch, or repairs the open
/// one with the brief a rejection or a failed check left. A patch the loop
/// already opened for the issue, as by a worker that died after pushing it,
/// is continued without a launch, and one a launch opened without reporting
/// it is named in what follows.
fn implement(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let shown = shown(repo, record);
    let under_repair = execution(record)?.patch.clone();
    if under_repair.is_none()
        && let Some(patch) = open_patch_for(r, repo, record)?
    {
        let execution = execution_mut(record)?;
        execution.patch = Some(patch);
        execution.step = Step::Routing;
        r.ledger.write_triage(record)?;
        return Ok(Next::Go);
    }
    if r.past_deadline() {
        return Ok(late(r, "the implementation", &shown));
    }
    let clone = sync::clone_path(&r.config, repo);
    sync::fetch_remote(r, &clone)?;
    let worktree = execution(record)?.worktree.clone();
    let start = format!("rad/{}", repo.target);
    ensure_worktree(&clone, &worktree, &branch(&record.issue), &start)?;
    let issue = r.rad.issue(&repo.rid, &record.issue)?;
    let session = stage(r, repo, record, Role::Implement, &issue)?;
    let corrections = r.ledger.corrections_text()?;
    let corrections = if corrections.trim().is_empty() {
        "No corrections are recorded."
    } else {
        corrections.trim_end()
    };
    let mut prompt = implement_prompt(repo, &issue, record, &worktree, &session, corrections);
    if let Some(patch) = &under_repair {
        let brief = fs::read_to_string(brief_path(&worktree)).unwrap_or_else(|_| {
            "The patch was sent back for a repair, but what came back with it was lost. Read the \
             patch's latest reviews with `rad patch show` and address them."
                .to_string()
        });
        prompt = repair_prompt(&prompt, patch, &brief);
    }
    // A ship launch's review counts only until the implementation worker,
    // which holds the same key, runs again.
    execution_mut(record)?.ship_launch = None;
    r.ledger.write_triage(record)?;
    let finished = launch_implementer(r, repo, record, &session, prompt, under_repair.is_none())?;
    let reported = reported(&session, &record.issue)?;
    let patch = match &reported {
        Some(WorkResult::Patch { patch, .. }) => Some(patch.clone()),
        _ if under_repair.is_some() => under_repair.clone(),
        _ => {
            // A patch the launch pushed without reporting it is the
            // execution's, so an escalation names it and no later execution
            // takes it up.
            let found = open_patch_for(r, repo, record)?;
            if found.is_some() {
                execution_mut(record)?.patch.clone_from(&found);
                r.ledger.write_triage(record)?;
            }
            found
        }
    };
    open_follow_ups(r, repo, record, patch.as_deref())?;
    match finished {
        Finished::Stopped { after } => return stopped(r, record, &shown, "implementation", after),
        Finished::Unsettled { reason } => {
            let left = if under_repair.is_none() { patch } else { None };
            return implementation_unsettled(r, record, &shown, left, &reason);
        }
        Finished::Failed { reason } => {
            let raise = Raise::failed(
                record,
                &format!("the implementation worker failed: {reason}"),
            );
            return escalate(r, repo, record, raise);
        }
        Finished::Done { .. } => {}
    }
    let raise = match reported {
        Some(WorkResult::Patch { patch, .. }) => match &under_repair {
            Some(repaired) if *repaired != patch => Raise::failed(
                record,
                &format!("the repair of patch {repaired} reported patch {patch} instead"),
            ),
            _ => {
                let execution = execution_mut(record)?;
                execution.patch = Some(patch);
                execution.step = Step::Routing;
                remove_file(&brief_path(&worktree))?;
                r.ledger.write_triage(record)?;
                return Ok(Next::Go);
            }
        },
        Some(WorkResult::NotRoutine { reason }) => Raise::not_routine(record, &reason),
        Some(WorkResult::Failed { reason }) => Raise::failed(record, &reason),
        Some(WorkResult::Reviewed { .. }) => Raise::failed(
            record,
            "the implementation worker reported a review instead of a patch",
        ),
        None => Raise::failed(record, "the implementation worker reported no outcome"),
    };
    escalate(r, repo, record, raise)
}

/// Launches the implementation worker. When a signal ends it, a patch it
/// pushed for the issue is recorded first, while the judgment it worked
/// under still names it, and the execution goes on from that patch.
fn launch_implementer(
    r: &mut Run,
    repo: &Repository,
    record: &mut TriageRecord,
    session: &Path,
    prompt: String,
    adopt: bool,
) -> Result<Finished> {
    let worktree = execution(record)?.worktree.clone();
    let issue = record.issue.clone();
    let error = match launch_worker(r, Role::Implement, session, &worktree, prompt, &issue) {
        Ok(finished) => return Ok(finished),
        Err(error) => error,
    };
    if adopt && let Ok(Some(patch)) = open_patch_for(r, repo, record) {
        let execution = execution_mut(record)?;
        execution.patch = Some(patch);
        execution.step = Step::Routing;
        r.ledger.write_triage(record)?;
    }
    Err(error)
}

/// Keeps the record at the implementation after a launch that came to no
/// result of its own. A patch it `left` is the execution's, and the next
/// launch repairs it, told why this one came to nothing.
fn implementation_unsettled(
    r: &mut Run,
    record: &mut TriageRecord,
    shown: &str,
    left: Option<String>,
    reason: &str,
) -> Result<Next> {
    if let Some(left) = left {
        let brief = format!(
            "The launch that published patch {left} came to no result of its own: {reason}. \
             Check the patch against the issue and its acceptance as if it were new, and repair \
             whatever it needs."
        );
        let execution = execution_mut(record)?;
        json::write_text_atomic(&brief_path(&execution.worktree), &brief)?;
        execution.patch = Some(left);
        r.ledger.write_triage(record)?;
    }
    Ok(unsettled(r, record, shown, "implementation", reason))
}

/// Step 2: static routing on the patch's latest revision.
fn route(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let patch = patch_of(record)?;
    let state = r.rad.patch(&repo.rid, &patch)?;
    if let Some(raise) = unusable(r, record, &state) {
        return escalate(r, repo, record, raise);
    }
    let clone = sync::clone_path(&r.config, repo);
    sync::fetch_remote(r, &clone)?;
    if let Some(raise) = routed(r, repo, record, &clone, &patch, state.latest())? {
        return escalate(r, repo, record, raise);
    }
    execution_mut(record)?.step = Step::Ship;
    r.ledger.write_triage(record)?;
    Ok(Next::Go)
}

/// Step 3: the ship worker reshapes and reviews the patch, or, when a moved
/// target sent the reviewed patch back, rebases it and reviews it again;
/// then the works reads the review from the forge. Only a review the ship
/// launch recorded in the execution made counts; one an earlier launch made
/// on the latest revision is read without another launch.
fn ship(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let shown = shown(repo, record);
    let patch = patch_of(record)?;
    let me = r.config.identity.did.clone();
    // Set while the target moved after the review: the revision reviewed
    // then, which this launch replaces with a rebased one.
    let rebasing = execution(record)?.reviewed_revision.clone();
    let state = r.rad.patch(&repo.rid, &patch)?;
    if let Some(commit) = merged_as_reviewed(record, &state)? {
        return merged(r, repo, record, commit);
    }
    if let Some(raise) = unusable(r, record, &state) {
        return escalate(r, repo, record, raise);
    }
    let latest = state.latest().clone();
    if rebasing.as_deref() != Some(latest.id.as_str())
        && let Some(review) = launched_review(execution(record)?, &state, &me)
    {
        let review = review.clone();
        return reviewed(r, repo, record, &patch, &latest, &review);
    }
    if r.past_deadline() {
        return Ok(late(r, "the review", &shown));
    }
    let clone = sync::clone_path(&r.config, repo);
    sync::fetch_remote(r, &clone)?;
    let worktree = execution(record)?.worktree.clone();
    ensure_worktree(&clone, &worktree, &branch(&record.issue), &latest.head)?;
    let issue = r.rad.issue(&repo.rid, &record.issue)?;
    let session = stage(r, repo, record, Role::Ship, &issue)?;
    let mut prompt = ship_prompt(
        repo,
        &record.issue,
        &patch,
        &worktree,
        &session,
        &r.config.harnesses.method_checkout,
    );
    let already_reviewed = review_by(&latest, &me).is_some();
    if rebasing.is_some() {
        prompt = rebase_prompt(&prompt, &patch, &repo.target);
    } else if already_reviewed {
        prompt = again_prompt(&prompt, &patch, &latest.id, &repo.target);
    }
    execution_mut(record)?.ship_launch = Some(ShipLaunch {
        revision: latest.id.clone(),
        already_reviewed,
    });
    r.ledger.write_triage(record)?;
    let finished = launch_worker(r, Role::Ship, &session, &worktree, prompt, &record.issue)?;
    let reported = reported(&session, &record.issue)?;
    open_follow_ups(r, repo, record, Some(&patch))?;
    match finished {
        Finished::Stopped { after } => return stopped(r, record, &shown, "ship", after),
        Finished::Unsettled { reason } => {
            // What the launch recorded on the patch is not its review.
            execution_mut(record)?.ship_launch = None;
            r.ledger.write_triage(record)?;
            return Ok(unsettled(r, record, &shown, "ship", &reason));
        }
        Finished::Done { .. } | Finished::Failed { .. } => {}
    }
    let state = r.rad.patch(&repo.rid, &patch)?;
    let latest = state.latest().clone();
    if let Some(review) = launched_review(execution(record)?, &state, &me) {
        let review = review.clone();
        return reviewed(r, repo, record, &patch, &latest, &review);
    }
    let why = match (finished, reported) {
        (Finished::Failed { reason }, _) => format!("the ship worker failed: {reason}"),
        _ if review_by(&latest, &me).is_some() => format!(
            "revision {} of patch {patch} carries a review by the loop's key that no ship launch made, so it cannot be reviewed independently",
            latest.id
        ),
        (_, Some(WorkResult::Failed { reason } | WorkResult::NotRoutine { reason })) => {
            format!("the ship worker recorded no review: {reason}")
        }
        _ if rebasing.is_some() => {
            format!("the ship worker published no rebased revision of patch {patch}")
        }
        _ => format!(
            "the ship worker recorded no review of revision {} of patch {patch}",
            latest.id
        ),
    };
    let raise = Raise::failed(record, &why);
    escalate(r, repo, record, raise)
}

/// Acts on the loop's review of `revision`: an acceptance sends the patch to
/// the checks; a first rejection sends it back to the implementation worker
/// with the review as its brief, and a second escalates.
fn reviewed(
    r: &mut Run,
    repo: &Repository,
    record: &mut TriageRecord,
    patch: &str,
    revision: &Revision,
    review: &Review,
) -> Result<Next> {
    let execution = execution_mut(record)?;
    if review.verdict == Some(Verdict::Accept) {
        execution.reviewed_revision = Some(revision.id.clone());
        execution.step = Step::Checks;
        r.ledger.write_triage(record)?;
        return Ok(Next::Go);
    }
    execution.review_rejections = execution.review_rejections.saturating_add(1);
    execution.reviewed_revision = None;
    if execution.review_rejections >= 2 {
        let raise = Raise::rejected(record, patch, revision, &review.summary);
        return escalate(r, repo, record, raise);
    }
    let brief = format!(
        "The ship worker's review rejected revision {} of the patch, which points at {}:\n\n{}",
        revision.id,
        revision.head,
        review.summary.trim_end()
    );
    json::write_text_atomic(&brief_path(&execution.worktree), &brief)?;
    execution.step = Step::Implement;
    r.ledger.write_triage(record)?;
    Ok(Next::Go)
}

/// Step 4: static routing again on the reviewed head, then the project's
/// checks on it. A first failure sends the patch back to the implementation
/// worker with the end of the check's output; a second escalates.
fn check(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let patch = patch_of(record)?;
    let state = r.rad.patch(&repo.rid, &patch)?;
    if let Some(commit) = merged_as_reviewed(record, &state)? {
        return merged(r, repo, record, commit);
    }
    if let Some(raise) = unusable(r, record, &state) {
        return escalate(r, repo, record, raise);
    }
    let latest = state.latest().clone();
    if !reviewed_is_latest(record, &state)? {
        return back_to_ship(r, record);
    }
    let clone = sync::clone_path(&r.config, repo);
    sync::fetch_remote(r, &clone)?;
    if let Some(raise) = routed(r, repo, record, &clone, &patch, &latest)? {
        return escalate(r, repo, record, raise);
    }
    let worktree = execution(record)?.worktree.clone();
    let branch = branch(&record.issue);
    ensure_worktree(&clone, &worktree, &branch, &latest.head)?;
    check_out(&worktree, &branch, &latest.head)?;
    let timeout = Duration::from_secs(u64::from(r.config.run.worker_timeout_minutes) * 60);
    let failure = match checks::run_all(repo, &worktree, timeout)? {
        Ok(()) => {
            execution_mut(record)?.step = Step::Merge;
            r.ledger.write_triage(record)?;
            return Ok(Next::Go);
        }
        Err(failure) => failure,
    };
    let execution = execution_mut(record)?;
    execution.check_failures = execution.check_failures.saturating_add(1);
    execution.reviewed_revision = None;
    if execution.check_failures >= 2 {
        let raise = Raise::checks_failed(record, &patch, &latest, &failure);
        return escalate(r, repo, record, raise);
    }
    let brief = format!(
        "The project's check `{}` failed with status {} on the patch's head {}. The end of its \
         output:\n\n```\n{}\n```",
        failure.argv.join(" "),
        failure.status,
        latest.head,
        failure.tail
    );
    json::write_text_atomic(&brief_path(&worktree), &brief)?;
    execution.step = Step::Implement;
    r.ledger.write_triage(record)?;
    Ok(Next::Go)
}

/// Step 5: the works fast-forwards the target to the reviewed head and reads
/// the forge back. A target that moved sends the patch back to the ship
/// worker for a rebase once in a run; a second move leaves it for the next.
/// A reviewed head the target already holds, as after a push whose merge the
/// forge did not yet confirm, goes to the closing write with no push.
fn merge(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let shown = shown(repo, record);
    let patch = patch_of(record)?;
    let state = r.rad.patch(&repo.rid, &patch)?;
    // A patch already merged is one this step pushed before it could record
    // the merge; the push is skipped and the merge confirmed.
    if !matches!(state.status, PatchStatus::Merged { .. })
        && let Some(raise) = unusable(r, record, &state)
    {
        return escalate(r, repo, record, raise);
    }
    if !reviewed_is_latest(record, &state)? {
        return back_to_ship(r, record);
    }
    let head = state.latest().head.clone();
    let clone = sync::clone_path(&r.config, repo);
    if merged_as_reviewed(record, &state)?.as_deref() == Some(head.as_str())
        && merge::landed(&r.rad, &clone, &head, &repo.target)?
    {
        return merged(r, repo, record, head);
    }
    match merge::fast_forward(&r.rad, &clone, &head, &repo.target)? {
        Pushed::TargetMoved { target_head } => {
            let execution = execution_mut(record)?;
            execution.target_moves = execution.target_moves.saturating_add(1);
            if execution.target_moves >= 2 {
                r.ledger.write_triage(record)?;
                r.journal.unfinished.push(format!(
                    "{shown}: {} moved again, to {target_head}, before patch {patch} could \
                     merge; the patch is left open for the next run",
                    repo.target
                ));
                return Ok(Next::Wait);
            }
            execution.step = Step::Ship;
            r.ledger.write_triage(record)?;
            Ok(Next::Go)
        }
        Pushed::Refused(reason) => {
            r.journal.unfinished.push(format!(
                "{shown}: the merge of patch {patch} into {} was refused: {reason}",
                repo.target
            ));
            Ok(Next::Wait)
        }
        Pushed::Done => {
            if !merge::confirmed(&r.rad, &clone, &repo.rid, &patch, &head, &repo.target)? {
                r.journal.unfinished.push(format!(
                    "{shown}: patch {patch} was pushed to {}, but the merge is not confirmed by \
                     the forge; the next run reads it again",
                    repo.target
                ));
                return Ok(Next::Wait);
            }
            merged(r, repo, record, head)
        }
    }
}

/// Records the merge of the reviewed head as `commit` and sends the record
/// to the closing write.
fn merged(
    r: &mut Run,
    repo: &Repository,
    record: &mut TriageRecord,
    commit: String,
) -> Result<Next> {
    let execution = execution_mut(record)?;
    execution.merged_commit = Some(commit);
    execution.step = Step::Resolve;
    r.ledger.write_triage(record)?;
    let clone = sync::clone_path(&r.config, repo);
    if let Err(error) = sync::fetch_remote(r, &clone) {
        r.journal.unfinished.push(format!(
            "{}: the clone was not brought up to the merge: {error}",
            shown(repo, record)
        ));
    }
    Ok(Next::Go)
}

/// The commit the patch was merged as, when that is the head of the revision
/// the loop's review accepted: the works' own merge, which a run recorded
/// before the forge confirmed it.
pub(super) fn merged_as_reviewed(
    record: &TriageRecord,
    state: &PatchState,
) -> Result<Option<String>> {
    let PatchStatus::Merged { commit, .. } = &state.status else {
        return Ok(None);
    };
    let Some(reviewed) = execution(record)?.reviewed_revision.as_deref() else {
        return Ok(None);
    };
    Ok(state
        .revisions
        .iter()
        .find(|revision| revision.id == reviewed)
        .filter(|revision| revision.head == *commit)
        .map(|revision| revision.head.clone()))
}

/// Step 6: the single closing write, the completion in the journal, and the
/// worktree and branch discarded. A closing write the bound refuses or the
/// forge fails leaves the merge standing and the record at this step.
fn resolve(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<Next> {
    let shown = shown(repo, record);
    let patch = patch_of(record)?;
    let Some(commit) = execution(record)?.merged_commit.clone() else {
        execution_mut(record)?.step = Step::Merge;
        r.ledger.write_triage(record)?;
        return Ok(Next::Go);
    };
    let closing = WriteKind::Resolved {
        patch: patch.clone(),
        commit: commit.clone(),
    };
    if !record.writes.iter().any(|write| write.kind == closing) {
        let args = ResolveIssue {
            issue: record.issue.clone(),
            patch: patch.clone(),
            commit: commit.clone(),
        };
        let now = OffsetDateTime::now_utc();
        let did = r.config.identity.did.clone();
        if let Err(problems) = tools::resolve_issue(&r.ledger, &r.rad, &did, &repo.rid, &args, now)
        {
            r.journal.unfinished.push(format!(
                "{shown}: patch {patch} is merged as {commit}, but the closing write was not \
                 made: {}; the next run makes it",
                problems.join("; ")
            ));
            return Ok(Next::Wait);
        }
        *record = r
            .ledger
            .triage(&repo.rid, &record.issue)?
            .ok_or_else(|| Error::new(format!("issue {} lost its record", record.issue)))?;
    }
    let done = |completion: &Completion| {
        completion.rid == repo.rid
            && completion.issue == record.issue
            && completion.commit == commit
    };
    if !r.journal.completions.iter().any(done) {
        let delivery = match repo.delivery {
            Delivery::None => NO_DELIVERY,
        };
        r.journal.completions.push(Completion {
            rid: repo.rid.clone(),
            issue: record.issue.clone(),
            patch: patch.clone(),
            commit: commit.clone(),
            delivery: delivery.to_string(),
            audited: audited(&commit, r.config.run.audit_one_in),
        });
        r.ledger.write_journal(&r.journal)?;
    }
    let execution = execution_mut(record)?;
    execution.step = Step::Done;
    let worktree = execution.worktree.clone();
    record.status = RecordStatus::Resolved;
    r.ledger.write_triage(record)?;
    let clone = sync::clone_path(&r.config, repo);
    if let Err(error) = discard(&clone, &worktree, &branch(&record.issue)) {
        r.journal
            .unfinished
            .push(format!("{shown}: the worktree was left: {error}"));
    }
    Ok(Next::Go)
}

/// Whether the merged commit is listed for the operator's audit: every
/// completion whose commit, its first eight hexadecimal digits read as a
/// number, `one_in` divides. A commit that does not read is listed.
fn audited(commit: &str, one_in: u32) -> bool {
    commit
        .get(..8)
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .is_none_or(|number| number % one_in.max(1) == 0)
}

/// An escalation the execution raises, and the failure it records against
/// the routine judgment it replaces.
struct Raise {
    failure: String,
    decision: String,
    evidence: String,
    /// Whether a patch is left open with it.
    patch: Option<String>,
}

impl Raise {
    fn failed(record: &TriageRecord, reason: &str) -> Raise {
        let patch = open_patch(record);
        Raise {
            failure: format!("routine attempt failed: {reason}"),
            decision: match &patch {
                Some(patch) => format!(
                    "How issue {} should proceed, since its routine attempt failed with patch \
                     {patch} open.",
                    record.issue
                ),
                None => format!(
                    "How issue {} should proceed, since its routine attempt failed.",
                    record.issue
                ),
            },
            evidence: format!("routine attempt failed: {reason}"),
            patch,
        }
    }

    fn not_routine(record: &TriageRecord, reason: &str) -> Raise {
        Raise {
            failure: format!("the implementation found the issue not routine: {reason}"),
            decision: format!(
                "How issue {} should proceed, since its implementation found it is not routine.",
                record.issue
            ),
            evidence: format!("The implementation worker found the issue not routine: {reason}"),
            patch: open_patch(record),
        }
    }

    fn routed(
        record: &TriageRecord,
        patch: &str,
        revision: &Revision,
        base: &str,
        verdict: &routing::Verdict,
        size_bound: u32,
    ) -> Raise {
        let found = match verdict {
            routing::Verdict::Hit { paths } => format!(
                "changes paths whose change always goes to the operator: {}",
                paths.join(", ")
            ),
            routing::Verdict::TooLarge { changed_lines } => {
                format!("changes {changed_lines} lines, more than the bound of {size_bound}")
            }
            routing::Verdict::Clear { changed_lines } => {
                format!("changes {changed_lines} lines")
            }
        };
        Raise {
            failure: format!("static routing: patch {patch} {found}"),
            decision: format!(
                "Whether patch {patch} for issue {}, which static routing refuses to merge, \
                 should land.",
                record.issue
            ),
            evidence: format!(
                "Static routing of revision {} of patch {patch}, from its merge base with the \
                 target ({base}) to its head ({}), found that it {found}. The works merges no \
                 such patch; it is left open.",
                revision.id, revision.head
            ),
            patch: Some(patch.to_string()),
        }
    }

    fn rejected(record: &TriageRecord, patch: &str, revision: &Revision, message: &str) -> Raise {
        Raise {
            failure: format!("the review rejected patch {patch} twice"),
            decision: format!(
                "How issue {} should proceed, since the review rejected its patch {patch} twice.",
                record.issue
            ),
            evidence: format!(
                "The second rejecting review, of revision {} of patch {patch}: {}",
                revision.id,
                message.trim_end()
            ),
            patch: Some(patch.to_string()),
        }
    }

    fn checks_failed(
        record: &TriageRecord,
        patch: &str,
        revision: &Revision,
        failure: &CheckFailure,
    ) -> Raise {
        let shown = failure.argv.join(" ");
        Raise {
            failure: format!("the check `{shown}` failed twice on patch {patch}"),
            decision: format!(
                "How issue {} should proceed, since the project's check `{shown}` failed twice \
                 on its patch {patch}.",
                record.issue
            ),
            evidence: format!(
                "The check `{shown}` exited with status {} on revision {} of patch {patch} ({}). \
                 The end of its output:\n\n{}",
                failure.status, revision.id, revision.head, failure.tail
            ),
            patch: Some(patch.to_string()),
        }
    }
}

/// The patch the record's execution has open, if any.
fn open_patch(record: &TriageRecord) -> Option<String> {
    record
        .execution
        .as_ref()
        .and_then(|execution| execution.patch.clone())
}

/// Escalates the issue, naming the patch left open when there is one: the
/// routine judgment gives way to the escalation, the execution ends
/// escalated, and its worktree and branch are discarded, the patch staying
/// on the forge as it is.
fn escalate(
    r: &mut Run,
    repo: &Repository,
    record: &mut TriageRecord,
    raise: Raise,
) -> Result<Next> {
    let shown = shown(repo, record);
    let options = match &raise.patch {
        Some(patch) => vec![
            format!("Review patch {patch} yourself, merge it if it should land, and answer close."),
            "Answer defer or route to set the issue aside; the patch stays open until you delete it."
                .to_string(),
            "Withdraw the escalation to have the issue triaged afresh.".to_string(),
        ],
        None => vec![
            "Answer routine to have the loop try the issue again.".to_string(),
            "Answer defer, route or close to settle the issue another way.".to_string(),
            "Withdraw the escalation to have the issue triaged afresh.".to_string(),
        ],
    };
    let id = r.ledger.next_escalation_id(r.date)?;
    r.ledger.write_escalation(&Escalation {
        format_version: FORMAT_VERSION,
        id: id.clone(),
        rid: repo.rid.clone(),
        issue: Some(record.issue.clone()),
        raised: r.date,
        decision: raise.decision.clone(),
        options: options.clone(),
        evidence: raise.evidence.clone(),
        patch: raise.patch.clone(),
        status: EscalationStatus::Standing,
    })?;
    if let Some(outcome) = record.outcome.take() {
        record.prior.push(PriorOutcome {
            judged_at: record.judged_at,
            outcome,
            invalidated_by: Invalidation::Failure {
                reason: raise.failure.clone(),
            },
        });
    }
    record.outcome = Some(Outcome::Escalate {
        decision: raise.decision,
        options,
        escalation: id.clone(),
    });
    record.judged_at = OffsetDateTime::now_utc();
    record.evidence = raise.evidence;
    let execution = execution_mut(record)?;
    execution.step = Step::Escalated;
    let worktree = execution.worktree.clone();
    r.ledger.write_triage(record)?;
    if let Some(patch) = &raise.patch {
        r.journal.unfinished.push(format!(
            "{shown}: patch {patch} is left open and escalated as {id}: {}",
            raise.failure
        ));
    }
    let clone = sync::clone_path(&r.config, repo);
    if let Err(error) = discard(&clone, &worktree, &branch(&record.issue)) {
        r.journal
            .unfinished
            .push(format!("{shown}: the worktree was left: {error}"));
    }
    Ok(Next::Wait)
}

/// Why the patch cannot go on: it was not opened by the loop, or it is no
/// longer open.
fn unusable(r: &Run, record: &TriageRecord, state: &PatchState) -> Option<Raise> {
    let problem = if state.author == r.config.identity.did {
        match &state.status {
            PatchStatus::Open | PatchStatus::Draft => return None,
            PatchStatus::Merged { commit, .. } => format!(
                "patch {} was merged as {commit} by someone other than the works",
                state.id
            ),
            PatchStatus::Archived => format!("patch {} was archived", state.id),
        }
    } else {
        format!(
            "patch {} was opened by {}, not by the loop",
            state.id, state.author
        )
    };
    Some(Raise::failed(record, &problem))
}

/// Static routing of `revision`, or `None` when it is clear.
fn routed(
    r: &Run,
    repo: &Repository,
    record: &TriageRecord,
    clone: &Path,
    patch: &str,
    revision: &Revision,
) -> Result<Option<Raise>> {
    let size_bound = r.config.run.size_bound;
    // What a fast-forward lands: everything from the head's merge base with
    // the target, whatever base the revision declares.
    let base = merge_base(clone, &format!("rad/{}", repo.target), &revision.head)?;
    let verdict = Routing::from(repo, size_bound).check(clone, &base, &revision.head)?;
    Ok(match verdict {
        routing::Verdict::Clear { .. } => None,
        verdict => Some(Raise::routed(
            record, patch, revision, &base, &verdict, size_bound,
        )),
    })
}

/// Whether the revision the loop accepted is still the patch's latest.
fn reviewed_is_latest(record: &TriageRecord, state: &PatchState) -> Result<bool> {
    Ok(execution(record)?.reviewed_revision.as_deref() == Some(state.latest().id.as_str()))
}

/// Sends the patch back to review: the revision accepted is gone or another
/// came after it.
fn back_to_ship(r: &mut Run, record: &mut TriageRecord) -> Result<Next> {
    let execution = execution_mut(record)?;
    execution.reviewed_revision = None;
    execution.step = Step::Ship;
    r.ledger.write_triage(record)?;
    Ok(Next::Go)
}

/// The loop's own review of `revision` that carries a verdict.
fn review_by<'a>(revision: &'a Revision, me: &str) -> Option<&'a Review> {
    revision
        .reviews
        .iter()
        .find(|review| review.author == me && review.verdict.is_some())
}

/// The loop's review of the patch's latest revision, when the ship launch the
/// execution records made it: the revision is the one the launch started
/// from, unreviewed then, or one published after it. The implementation
/// worker holds the same key, so no other review by it counts.
fn launched_review<'a>(
    execution: &Execution,
    state: &'a PatchState,
    me: &str,
) -> Option<&'a Review> {
    let launch = execution.ship_launch.as_ref()?;
    let from = state
        .revisions
        .iter()
        .position(|revision| revision.id == launch.revision)?;
    let latest = state.revisions.len().checked_sub(1)?;
    if latest < from || (latest == from && launch.already_reviewed) {
        return None;
    }
    review_by(state.latest(), me)
}

/// The open patch the loop opened for the record's issue since the issue was
/// judged routine, that no escalation names, as a worker leaves when it dies
/// after pushing its patch. A patch of an earlier execution is never taken up.
fn open_patch_for(r: &Run, repo: &Repository, record: &TriageRecord) -> Result<Option<String>> {
    let issue = &record.issue;
    let escalated: Vec<String> = r
        .ledger
        .escalations()?
        .into_iter()
        .filter(|escalation| escalation.rid == repo.rid)
        .filter_map(|escalation| escalation.patch)
        .collect();
    for id in r.rad.patch_ids(&repo.rid)? {
        if escalated.contains(&id) {
            continue;
        }
        let state = r.rad.patch(&repo.rid, &id)?;
        let opened = state.revisions.first().map(|revision| revision.timestamp);
        if state.author == r.config.identity.did
            && matches!(state.status, PatchStatus::Open | PatchStatus::Draft)
            && opened.is_some_and(|opened| opened >= record.judged_at)
            && state.resolves().iter().any(|resolved| resolved == issue)
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Records the stop of a worker at its timeout; the next run continues from
/// what the forge shows.
fn stopped(
    r: &mut Run,
    record: &mut TriageRecord,
    shown: &str,
    worker: &str,
    after: Duration,
) -> Result<Next> {
    execution_mut(record)?.step = Step::Stopped;
    r.ledger.write_triage(record)?;
    r.journal.unfinished.push(format!(
        "{shown}: the {worker} worker was stopped at its timeout after {} minutes; the next run \
         continues from what it left",
        after.as_secs() / 60
    ));
    Ok(Next::Wait)
}

/// Lists a launch that came to no result the worker owns; the record keeps
/// its step, and the same cause is listed each night it recurs.
fn unsettled(r: &mut Run, record: &TriageRecord, shown: &str, worker: &str, reason: &str) -> Next {
    let at = record
        .execution
        .as_ref()
        .map_or("its start", |execution| step_name(execution.step));
    r.journal.unfinished.push(format!(
        "{shown}: the {worker} launch for issue {} came to no result of its own: {reason}; the \
         issue stays at {at}, and nothing is escalated",
        record.issue
    ));
    Next::Wait
}

/// Lists a launch the deadline prevented; the record keeps its step.
fn late(r: &mut Run, what: &str, shown: &str) -> Next {
    r.journal.unfinished.push(format!(
        "the deadline passed before {what} of {shown}; no launch was made"
    ));
    Next::Wait
}

/// Opens, once each, the follow-ups the workers reported for the record's
/// issue as new issues in its repository, naming the issue and `patch`, and
/// records each one's id before anything else is done. An issue the loop
/// already opened with the same title and description is taken as the
/// follow-up's, so an open whose id went unrecorded is not repeated. One the
/// forge did not open is listed as unfinished and opened after a later
/// launch.
fn open_follow_ups(
    r: &mut Run,
    repo: &Repository,
    record: &mut TriageRecord,
    patch: Option<&str>,
) -> Result<()> {
    // The tool server adds follow-ups to the stored record during a launch.
    if let Some(stored) = r.ledger.triage(&repo.rid, &record.issue)? {
        record.follow_ups = stored.follow_ups;
    }
    let source = match patch {
        Some(patch) => format!(" and its patch {patch}"),
        None => String::new(),
    };
    for index in 0..record.follow_ups.len() {
        if record.follow_ups[index].opened_as.is_some() {
            continue;
        }
        let follow_up = &record.follow_ups[index];
        let description = format!(
            "{}\n\nFound while resolving issue {}{source} of {} ({}).",
            follow_up.description.trim_end(),
            record.issue,
            repo.name,
            repo.rid
        );
        let me = &r.config.identity.did;
        let opened = match opened_before(&r.rad, &repo.rid, me, &follow_up.title, &description) {
            Ok(Some(id)) => Ok(id),
            Ok(None) => r.rad.open_issue(&repo.rid, &follow_up.title, &description),
            Err(error) => Err(error),
        };
        match opened {
            Ok(id) => {
                record.follow_ups[index].opened_as = Some(id);
                r.ledger.write_triage(record)?;
            }
            Err(error) => r.journal.unfinished.push(format!(
                "{}: the follow-up \"{}\" was not opened: {error}",
                shown(repo, record),
                follow_up.title
            )),
        }
    }
    Ok(())
}

/// What the launch in `session` reported for `issue`, if it reported.
fn reported(session: &Path, issue: &str) -> Result<Option<WorkResult>> {
    let path = tools::outcome_path(session, issue);
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(json::read::<WorkOutcome>(&path)?.result))
}

/// Launches a worker of `role` in `worktree` for the session in `session`.
fn launch_worker(
    r: &mut Run,
    role: Role,
    session: &Path,
    worktree: &Path,
    prompt: String,
    issue: &str,
) -> Result<Finished> {
    let launch = Launch {
        role,
        binding: r.catalog.binding(role)?,
        cwd: worktree.to_path_buf(),
        prompt,
        session: session.to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(u64::from(r.config.run.worker_timeout_minutes) * 60),
        issue: Some(issue.to_string()),
        guards: r.guards.clone(),
        ssh_auth_sock: r.config.identity.ssh_auth_sock.clone(),
        deadline: r.journal.deadline_at,
    };
    r.launch(&launch)
}

/// Stages a launch's session in a fresh directory under
/// `<work>/runs/<date>/execute/<name>/<issue short>/`: `tools.json` scoped to
/// the issue, `issue.md` and the triage record as `triage.json`.
fn stage(
    r: &Run,
    repo: &Repository,
    record: &TriageRecord,
    role: Role,
    issue: &Issue,
) -> Result<PathBuf> {
    let base = r
        .config
        .work
        .join("runs")
        .join(date(r)?)
        .join("execute")
        .join(&repo.name)
        .join(short(&record.issue));
    let mut number = 1;
    let dir = loop {
        let dir = base.join(format!("{}-{number}", role.name()));
        if !dir.exists() {
            break dir;
        }
        number += 1;
    };
    fs::create_dir_all(&dir).context(|| format!("cannot create {}", dir.display()))?;
    json::write_text_atomic(&dir.join("issue.md"), &issue.render())?;
    json::write_atomic(&dir.join("triage.json"), record)?;
    session::write(
        &dir,
        &Session {
            format_version: FORMAT_VERSION,
            role,
            ledger: r.ledger.root().to_path_buf(),
            rid: repo.rid.clone(),
            repository: repo.name.clone(),
            date: r.date,
            issues: vec![record.issue.clone()],
            tools: session::tools_for(role),
            did: r.config.identity.did.clone(),
            rad_bin: r.config.harnesses.rad_bin.clone(),
            rad_home: r.config.identity.rad_home.clone(),
        },
    )?;
    Ok(dir)
}

/// The implementation worker's prompt for `issue`, staged in `session`, in
/// `worktree`, with the text of the corrections.
#[must_use]
pub fn implement_prompt(
    repo: &Repository,
    issue: &Issue,
    record: &TriageRecord,
    worktree: &Path,
    session: &Path,
    corrections: &str,
) -> String {
    doctrine::IMPLEMENT
        .replace("{{session}}", &session.display().to_string())
        .replace("{{issue}}", &issue.id)
        .replace("{{repository}}", &repo.name)
        .replace("{{rid}}", &repo.rid)
        .replace("{{worktree}}", &worktree.display().to_string())
        .replace("{{branch}}", &branch(&record.issue))
        .replace("{{target}}", &repo.target)
        .replace(
            "{{issue_file}}",
            &session.join("issue.md").display().to_string(),
        )
        .replace(
            "{{record_file}}",
            &session.join("triage.json").display().to_string(),
        )
        .replace("{{instructions}}", &instructions(worktree))
        .replace("{{corrections}}", corrections.trim_end())
}

/// The prompt of an implementation worker repairing `patch`: the first
/// prompt, then the brief that came back.
fn repair_prompt(first: &str, patch: &str, brief: &str) -> String {
    doctrine::IMPLEMENT_REPAIR
        .replace("{{patch}}", patch)
        .replace("{{brief}}", brief.trim_end())
        .replacen("{{prompt}}", first.trim_end(), 1)
}

/// The ship worker's prompt for `patch` of `issue`, staged in `session`, in
/// `worktree`, beginning with the skills of `method_checkout` it must read.
#[must_use]
pub fn ship_prompt(
    repo: &Repository,
    issue: &str,
    patch: &str,
    worktree: &Path,
    session: &Path,
    method_checkout: &Path,
) -> String {
    let skill = |path: PathBuf| path.join("SKILL.md").display().to_string();
    let weforge = method_checkout.join("weforge").join("skills");
    doctrine::SHIP
        .replace(
            "{{method_skill}}",
            &skill(method_checkout.join("loader").join("skills").join("method")),
        )
        .replace("{{ship_skill}}", &skill(weforge.join("ship")))
        .replace("{{radicle_skill}}", &skill(weforge.join("radicle")))
        .replace("{{reshape_skill}}", &skill(weforge.join("reshape")))
        .replace("{{session}}", &session.display().to_string())
        .replace("{{patch}}", patch)
        .replace("{{issue}}", issue)
        .replace("{{repository}}", &repo.name)
        .replace("{{rid}}", &repo.rid)
        .replace("{{worktree}}", &worktree.display().to_string())
        .replace("{{target}}", &repo.target)
        .replace(
            "{{issue_file}}",
            &session.join("issue.md").display().to_string(),
        )
        .replace(
            "{{record_file}}",
            &session.join("triage.json").display().to_string(),
        )
        .replace("{{instructions}}", &instructions(worktree))
}

/// The prompt of a ship worker rebasing `patch` onto the moved `target`: the
/// ship prompt, then the rebase.
fn rebase_prompt(first: &str, patch: &str, target: &str) -> String {
    doctrine::SHIP_REBASE
        .replace("{{patch}}", patch)
        .replace("{{target}}", target)
        .replacen("{{prompt}}", first.trim_end(), 1)
}

/// The prompt of a ship worker whose patch's latest `revision` already
/// carries a review by the loop's key that does not count: the ship prompt,
/// then a new revision to review.
fn again_prompt(first: &str, patch: &str, revision: &str, target: &str) -> String {
    doctrine::SHIP_AGAIN
        .replace("{{patch}}", patch)
        .replace("{{revision}}", revision)
        .replace("{{target}}", target)
        .replacen("{{prompt}}", first.trim_end(), 1)
}

/// The repository's instruction files at the root of `worktree`, by path.
fn instructions(worktree: &Path) -> String {
    let found: Vec<String> = INSTRUCTIONS
        .iter()
        .map(|name| worktree.join(name))
        .filter(|path| path.is_file())
        .map(|path| path.display().to_string())
        .collect();
    if found.is_empty() {
        "the repository keeps none at its root; read its README and the documents it names"
            .to_string()
    } else {
        found.join(", ")
    }
}

fn execution(record: &TriageRecord) -> Result<&Execution> {
    record
        .execution
        .as_ref()
        .ok_or_else(|| Error::new(format!("issue {} has no execution", record.issue)))
}

fn execution_mut(record: &mut TriageRecord) -> Result<&mut Execution> {
    let issue = record.issue.clone();
    record
        .execution
        .as_mut()
        .ok_or_else(|| Error::new(format!("issue {issue} has no execution")))
}

fn patch_of(record: &TriageRecord) -> Result<String> {
    open_patch(record).ok_or_else(|| Error::new(format!("issue {} has no patch", record.issue)))
}

/// What the record's execution came to, for the stage's notes.
fn standing(record: &TriageRecord) -> String {
    let Some(execution) = &record.execution else {
        return "not begun".to_string();
    };
    match execution.step {
        Step::Done => format!(
            "resolved by patch {}, merged as {}",
            execution.patch.as_deref().unwrap_or_default(),
            execution.merged_commit.as_deref().unwrap_or_default()
        ),
        Step::Escalated => match &record.outcome {
            Some(Outcome::Escalate { escalation, .. }) => format!("escalated as {escalation}"),
            _ => "escalated".to_string(),
        },
        Step::Stopped => "stopped; the next run continues it".to_string(),
        Step::Ended => "ended under a new judgment".to_string(),
        step => format!("left at {} for a later run", step_name(step)),
    }
}

pub(super) fn step_name(step: Step) -> &'static str {
    match step {
        Step::Implement => "the implementation",
        Step::Routing => "static routing",
        Step::Ship => "the review",
        Step::Checks => "the checks",
        Step::Merge => "the merge",
        Step::Resolve => "the closing write",
        Step::Done => "its end",
        Step::Escalated => "its escalation",
        Step::Stopped => "a stopped worker",
        Step::Ended => "its end under a new judgment",
    }
}

pub(super) fn shown(repo: &Repository, record: &TriageRecord) -> String {
    format!("{} {}", repo.name, short(&record.issue))
}

/// The branch of an issue's execution: `docket/<issue short>`.
pub(super) fn branch(issue: &str) -> String {
    format!("docket/{}", short(issue))
}

/// `<work>/worktrees/<name>/<issue short>`.
fn worktree_path(r: &Run, repo: &Repository, issue: &str) -> PathBuf {
    r.config
        .work
        .join("worktrees")
        .join(&repo.name)
        .join(short(issue))
}

/// Where a repair's brief waits for the implementation worker: beside the
/// worktree, outside it.
fn brief_path(worktree: &Path) -> PathBuf {
    worktree.with_extension("repair.md")
}

/// The worktree at `path` on `branch`, made from `start` when the branch
/// does not exist, and kept as it is when it does.
fn ensure_worktree(clone: &Path, path: &Path, branch: &str, start: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    git(clone, &["worktree".as_ref(), "prune".as_ref()])?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).context(|| format!("cannot create {}", parent.display()))?;
    }
    if branch_exists(clone, branch)? {
        git(
            clone,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "--quiet".as_ref(),
                path.as_os_str(),
                branch.as_ref(),
            ],
        )
    } else {
        git(
            clone,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "--quiet".as_ref(),
                "-b".as_ref(),
                branch.as_ref(),
                path.as_os_str(),
                start.as_ref(),
            ],
        )
    }
}

/// Puts the worktree's branch at `head` with nothing else in the tree, so
/// the checks run on that head alone.
fn check_out(worktree: &Path, branch: &str, head: &str) -> Result<()> {
    let args: [&OsStr; 6] = [
        "checkout".as_ref(),
        "--quiet".as_ref(),
        "--force".as_ref(),
        "-B".as_ref(),
        branch.as_ref(),
        head.as_ref(),
    ];
    git(worktree, &args)?;
    git(worktree, &["clean".as_ref(), "-ffdq".as_ref()])
}

/// Removes the worktree at `path`, the brief beside it and `branch`.
pub(super) fn discard(clone: &Path, path: &Path, branch: &str) -> Result<()> {
    remove_worktree(clone, path)?;
    remove_file(&brief_path(path))?;
    if branch_exists(clone, branch)? {
        git(
            clone,
            &[
                "branch".as_ref(),
                "--quiet".as_ref(),
                "-D".as_ref(),
                branch.as_ref(),
            ],
        )?;
    }
    Ok(())
}

/// The merge base of two commits in `clone`.
fn merge_base(clone: &Path, one: &str, other: &str) -> Result<String> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["merge-base", one, other])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null()),
        process::LOCAL,
    )
    .context(|| format!("cannot run git in {}", clone.display()))?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "git merge-base {one} {other} in {} failed ({}): {}",
            clone.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn branch_exists(clone: &Path, branch: &str) -> Result<bool> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null()),
        process::LOCAL,
    )
    .context(|| format!("cannot run git in {}", clone.display()))?;
    Ok(output.status.success())
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::new(format!(
            "cannot remove {}: {error}",
            path.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_completion_is_audited_when_the_share_is_one() {
        for commit in ["00000000aa", "ffffffffbb", "1234abcd00"] {
            assert!(audited(commit, 1), "{commit}");
        }
    }

    #[test]
    fn the_audit_takes_commits_whose_leading_digits_the_share_divides() {
        assert!(audited("0000000a11", 5));
        assert!(!audited("0000000b11", 5));
        assert!(audited("not-hex-at-all", 5));
    }
}
