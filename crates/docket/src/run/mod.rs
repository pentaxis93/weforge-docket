//! The night's run: the fixed cycle of five stages under a lock, recorded in
//! a journal that lets an interrupted run resume at the first stage it had
//! not finished.

pub mod answers;
pub mod brief;
pub mod checks;
pub mod clock;
pub mod execute;
pub mod lock;
pub mod measure;
pub mod merge;
pub mod reconcile;
pub mod revisit;
pub mod sync;
pub mod triage;

use crate::catalog::{Catalog, Harness};
use crate::config::{self, Config};
use crate::error::{Context, Error, Result};
use crate::forge::Rad;
use crate::launch::guards::{self, Guards};
use crate::launch::{self, Finished, Launch};
use crate::ledger::git::LedgerGit;
use crate::ledger::records::{
    DATE_FORMAT, FORMAT_VERSION, RunJournal, ServedModel, Stage, StageResult,
};
use crate::ledger::store::Ledger;
use agent_launch::Interrupt;
use std::path::{Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime};

/// The stages in the order every run touches them.
const CYCLE: [Stage; 5] = [
    Stage::Sync,
    Stage::Reconcile,
    Stage::Triage,
    Stage::Execute,
    Stage::Brief,
];

/// The exit code of a run that finished every stage with nothing unfinished.
const COMPLETE: u8 = 0;
/// The exit code of a run that finished every stage with work unfinished.
const UNFINISHED: u8 = 1;
/// The exit code of a run whose briefing could not be put on the network.
const NOT_PUBLISHED: u8 = 3;

/// A lock held longer than this belongs to a run that is taken to be hung.
const STALE_LOCK_HOURS: i64 = 20;

/// One night's run in progress.
pub struct Run {
    pub config: Config,
    pub catalog: Catalog,
    pub date: Date,
    pub journal: RunJournal,
    pub ledger: Ledger,
    pub ledger_git: LedgerGit,
    pub rad: Rad,
    pub guards: Guards,
    pub interrupt: Interrupt,
    /// This executable, which workers launch as their tool server.
    pub docket_bin: PathBuf,
}

/// Runs or resumes the cycle for `date` (today in UTC when `None`) and
/// returns the command's exit code: 0 when every stage finished with nothing
/// unfinished, 1 when work or launches were left, 3 when the briefing could
/// not be put on the network. A run that finds another holding the work
/// area's lock does nothing and returns 0, or 1 when that run began more than
/// twenty hours ago.
///
/// # Errors
///
/// Returns a configuration or command failure, that `rad` holds another
/// identity than the configuration names, or the failure of a stage.
pub fn run(config_path: &Path, date: Option<Date>) -> Result<u8> {
    let config = config::load(config_path)?;
    let catalog = Catalog::compiled()?;
    catalog.require_harnesses(&std::env::var_os("PATH").unwrap_or_default())?;
    let _lock = match lock::take(&config.work)? {
        lock::Taken::Lock(lock) => lock,
        lock::Taken::Held { since } => return Ok(held(&config.work, since)),
    };
    // Before any thread or child process: a file written while another thread
    // forks makes the later exec of it fail as busy.
    let guards = guards::install(&config.work, &config.harnesses.rad_bin)?;
    let interrupt =
        Interrupt::register().context(|| "cannot watch for SIGTERM and SIGINT".to_string())?;
    let rad = Rad::new(&config);
    same_identity(&config, &rad)?;
    let (ledger_git, ledger) = LedgerGit::open_or_create(&config, &rad)?;
    let date = date.unwrap_or_else(clock::today_utc);
    let journal = match ledger.journal(date)? {
        Some(journal) if journal.complete => {
            // A rerun of a finished day renders nothing; it only repeats the
            // network steps, so a briefing that never reached the network
            // does after the operator reruns the day.
            return Ok(match brief::deliver(&rad, &ledger_git, &config) {
                Some(reason) => {
                    eprintln!("docket: {reason}");
                    NOT_PUBLISHED
                }
                None => exit_code(&journal),
            });
        }
        Some(journal) => journal,
        None => {
            fold_interrupted(&ledger, date)?;
            begin(&config, date)
        }
    };
    let docket_bin =
        std::env::current_exe().context(|| "cannot find the docket executable".to_string())?;
    let mut run = Run {
        config,
        catalog,
        date,
        journal,
        ledger,
        ledger_git,
        rad,
        guards,
        interrupt,
        docket_bin,
    };
    run.cycle()
}

/// What a firing that finds the lock held exits with: 0, doing nothing, or 1
/// when the run holding it began more than [`STALE_LOCK_HOURS`] ago, saying
/// so.
fn held(work: &Path, since: Option<OffsetDateTime>) -> u8 {
    let lock = lock::path(work);
    let age = since.map(|since| OffsetDateTime::now_utc() - since);
    match age {
        Some(age) if age.whole_hours() >= STALE_LOCK_HOURS => {
            eprintln!(
                "docket: {} has been held for {} hours by a run that began at {}; that run \
                 may be hung: stop it, then run its day again",
                lock.display(),
                age.whole_hours(),
                since
                    .and_then(|since| since.format(&Rfc3339).ok())
                    .unwrap_or_default()
            );
            UNFINISHED
        }
        _ => {
            println!(
                "a docket run holds {}; this firing does nothing",
                lock.display()
            );
            COMPLETE
        }
    }
}

/// Refuses to run as another identity than the configuration names: the
/// loop tells its own patches, reviews and writes apart by `identity.did`.
fn same_identity(config: &Config, rad: &Rad) -> Result<()> {
    let actual = rad.self_did()?;
    if actual != config.identity.did {
        return Err(Error::new(format!(
            "identity.did is {}, but `rad self --did` under {} is {actual}; set identity.did \
             to the loop's own DID",
            config.identity.did,
            config.identity.rad_home.display()
        )));
    }
    Ok(())
}

/// Marks every run before `date` that stopped before it briefed as folded
/// into `date`'s briefing, unless it is folded into a day whose run finished,
/// so the briefing of `date` reports what each recorded. A run folded into a
/// day that was interrupted too is folded again: that day never briefed.
fn fold_interrupted(ledger: &Ledger, date: Date) -> Result<()> {
    let journals = ledger.journals()?;
    let briefed = |day: Date| {
        journals
            .iter()
            .any(|journal| journal.date == day && journal.complete)
    };
    for journal in &journals {
        if journal.date < date
            && !journal.complete
            && journal.folded_into.is_none_or(|into| !briefed(into))
        {
            let mut journal = journal.clone();
            journal.folded_into = Some(date);
            ledger.write_journal(&journal)?;
        }
    }
    Ok(())
}

/// The names of the works' environment variables, sorted.
fn environment_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A journal for a run that has finished no stage.
fn begin(config: &Config, date: Date) -> RunJournal {
    RunJournal {
        format_version: FORMAT_VERSION,
        date,
        started_at: OffsetDateTime::now_utc(),
        deadline_at: clock::deadline(date, &config.run),
        stages: Vec::new(),
        launches: Vec::new(),
        completions: Vec::new(),
        unfinished: Vec::new(),
        due_deferrals: Vec::new(),
        unknown_answers: Vec::new(),
        notices: Vec::new(),
        environment: environment_names(),
        measurements: None,
        complete: false,
        folded_into: None,
    }
}

/// What a finished run exits with: 1 when it left anything unfinished, which
/// includes launches the deadline stopped.
fn exit_code(journal: &RunJournal) -> u8 {
    if journal.unfinished.is_empty() {
        COMPLETE
    } else {
        UNFINISHED
    }
}

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Sync => "sync",
        Stage::Reconcile => "reconcile",
        Stage::Triage => "triage",
        Stage::Execute => "execute",
        Stage::Brief => "brief",
    }
}

/// What a run records of a launching stage the deadline skipped.
fn deadline_missed(stage: Stage) -> String {
    format!(
        "the deadline passed before {}; no launches were made",
        stage_name(stage)
    )
}

impl Run {
    /// Whether the deadline has passed, after which nothing new is launched.
    #[must_use]
    pub fn past_deadline(&self) -> bool {
        OffsetDateTime::now_utc() >= self.journal.deadline_at
    }

    /// Whether the journal records the stage as finished.
    #[must_use]
    pub fn stage_done(&self, stage: Stage) -> bool {
        self.journal.stages.iter().any(|done| done.stage == stage)
    }

    /// Records the stage as finished with `notes`, writes the journal and
    /// commits the ledger.
    ///
    /// # Errors
    ///
    /// Returns the failure to write the journal or commit.
    pub fn finish_stage(&mut self, stage: Stage, notes: Vec<String>) -> Result<()> {
        self.journal.stages.push(StageResult {
            stage,
            completed_at: OffsetDateTime::now_utc(),
            notes,
        });
        self.ledger.write_journal(&self.journal)?;
        let date = self
            .date
            .format(DATE_FORMAT)
            .map_err(|error| Error::new(error.to_string()))?;
        self.ledger_git
            .commit_all(&format!("Record the {} stage of {date}", stage_name(stage)))
            .map(drop)
    }

    /// Launches a worker, recording each attempt in the journal. A Claude
    /// attempt that ran to its end with no served model named is listed for
    /// the operator, since the model its tier asks for went unconfirmed.
    ///
    /// # Errors
    ///
    /// Fails when an attempt cannot be prepared or launched, and when a
    /// signal ends the worker.
    pub fn launch(&mut self, launch: &Launch) -> Result<Finished> {
        let first = self.journal.launches.len();
        let finished = launch::run(
            launch,
            &self.docket_bin,
            &self.interrupt,
            &mut self.journal.launches,
        );
        for attempt in &self.journal.launches[first..] {
            if attempt.harness == Harness::Claude.program()
                && attempt.served_model == ServedModel::Unconfirmed
                && attempt.outcome == "done"
            {
                let notice = format!(
                    "the {} launch{} named no served model, so the {} model its tier asks for \
                     is unconfirmed; its output is in {}",
                    attempt.role,
                    attempt
                        .issue
                        .as_deref()
                        .map(|issue| format!(" for issue {issue}"))
                        .unwrap_or_default(),
                    attempt.model,
                    attempt.attempt_dir.display()
                );
                if !self.journal.notices.contains(&notice) {
                    self.journal.notices.push(notice);
                }
            }
        }
        finished
    }

    /// Fails when SIGTERM or SIGINT arrived, so the run stops between steps
    /// and the next firing resumes it.
    ///
    /// # Errors
    ///
    /// Returns the signal received.
    pub fn check_interrupt(&self) -> Result<()> {
        match self.interrupt.received() {
            Some(signal) => Err(Error::new(format!(
                "received signal {signal}; run the day again to resume it"
            ))),
            None => Ok(()),
        }
    }

    /// Runs each stage the journal does not record, in order.
    fn cycle(&mut self) -> Result<u8> {
        for stage in CYCLE {
            if self.stage_done(stage) {
                continue;
            }
            self.check_interrupt()?;
            match stage {
                Stage::Sync => self.guarded(stage, sync::run)?,
                Stage::Reconcile => self.guarded(stage, reconcile::run)?,
                Stage::Triage => {
                    self.guarded(stage, |run| run.launching_stage(stage, triage::run))?;
                }
                Stage::Execute => self.guarded(stage, execute::run)?,
                Stage::Brief => {
                    if let Some(reason) = brief::run(self)? {
                        eprintln!("docket: {reason}");
                        return Ok(NOT_PUBLISHED);
                    }
                }
            }
        }
        Ok(exit_code(&self.journal))
    }

    /// Runs a stage before Brief. A stage that fails is finished as failed and
    /// listed as unfinished, so the cycle still reaches the briefing and a
    /// resume does not repeat it. A signal, or a failure after the stage was
    /// recorded, stops the run: there is nothing sound to brief.
    fn guarded(&mut self, stage: Stage, work: impl FnOnce(&mut Run) -> Result<()>) -> Result<()> {
        let Err(error) = work(self) else {
            return Ok(());
        };
        if self.interrupt.received().is_some() || self.stage_done(stage) {
            return Err(error);
        }
        self.journal
            .unfinished
            .push(format!("the {} stage failed: {error}", stage_name(stage)));
        self.finish_stage(stage, vec![format!("failed: {error}")])
    }

    /// A stage that launches workers: `work` before the deadline, and after
    /// it nothing but saying so.
    fn launching_stage(
        &mut self,
        stage: Stage,
        work: impl FnOnce(&mut Run) -> Result<()>,
    ) -> Result<()> {
        if self.past_deadline() {
            let missed = deadline_missed(stage);
            self.journal.unfinished.push(missed.clone());
            return self.finish_stage(stage, vec![missed]);
        }
        work(self)
    }
}

/// Prints the configuration and work paths, the ledger's RID, the last run
/// and whether a run holds the lock. Reads only; a work area with no ledger
/// yet is reported as such.
///
/// # Errors
///
/// Returns the failure to load the configuration or read the ledger.
pub fn inspect(config_path: &Path) -> Result<()> {
    let config = config::load(config_path)?;
    let checkout = config.work.join("ledger");
    println!("config: {}", config_path.display());
    println!("work: {}", config.work.display());
    if checkout.exists() {
        let rid = Rad::new(&config).repository_id(&checkout)?;
        println!("ledger: {rid}");
        let last = Ledger::open(&checkout)?.journals()?.pop();
        match last {
            Some(journal) => println!(
                "last run: {}, {}",
                journal.date.format(DATE_FORMAT).unwrap_or_default(),
                if journal.complete {
                    "complete"
                } else {
                    "incomplete"
                }
            ),
            None => println!("last run: none"),
        }
    } else {
        let configured = config.ledger.rid.as_deref().unwrap_or("not founded yet");
        println!("ledger: {configured}");
        println!("last run: none");
    }
    println!(
        "lock: {}",
        if lock::held(&config.work)? {
            "held"
        } else {
            "free"
        }
    );
    Ok(())
}
