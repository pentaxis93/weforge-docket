//! The morning briefing, the ledger's index and the run's measurements,
//! rendered from the ledger and the forge.

mod support;

use docket::config::Config;
use docket::forge::Rad;
use docket::ledger::Ledger;
use docket::ledger::git::LedgerGit;
use docket::ledger::index::render_index;
use docket::ledger::records::{
    Completion, DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, IssueWrite,
    Measurements, Outcome, RecordStatus, Revisit, RunJournal, Stage, StageResult, TriageRecord,
    WriteKind,
};
use docket::run::brief::{render, rerender};
use docket::run::measure::{measure, measurements_line};
use std::fs;
use support::{OPERATOR_DID, WEFORGE_RID, World, text};
use time::macros::{date, datetime};
use time::{Date, Duration, OffsetDateTime};

const PATCH: &str = "0e3878c703bde7fe620ec1eed4c75095421d7798";
const COMMIT: &str = "5f1d3a7c9e2b4d6f8a0c1e3b5d7f9a1c3e5b7d9f";
const ISSUE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";

/// A world whose ledger is founded, with the loop's `rad` over its forge.
struct Setup {
    world: World,
    config: Config,
    rad: Rad,
    ledger: Ledger,
}

fn setup() -> Setup {
    let world = World::new();
    let config = docket::config::load(&world.config).expect("the world loads");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    let (_, ledger) = LedgerGit::open_or_create(&config, &rad).expect("the ledger is founded");
    Setup {
        world,
        config,
        rad,
        ledger,
    }
}

/// A run of `date` that began at 01:00 UTC and finished every stage, having
/// listed three open issues of `weforge`.
fn journal(date: Date) -> RunJournal {
    let started_at = date.with_hms(1, 0, 0).expect("a time of day").assume_utc();
    RunJournal {
        format_version: FORMAT_VERSION,
        date,
        started_at,
        deadline_at: started_at + Duration::hours(5),
        stages: vec![StageResult {
            stage: Stage::Sync,
            completed_at: started_at,
            notes: vec![format!("weforge: open issues {ISSUE} bb cc")],
        }],
        launches: Vec::new(),
        completions: Vec::new(),
        unfinished: Vec::new(),
        due_deferrals: Vec::new(),
        unknown_answers: Vec::new(),
        notices: Vec::new(),
        environment: Vec::new(),
        measurements: None,
        complete: true,
        folded_into: None,
    }
}

fn record(issue: &str, judged_at: OffsetDateTime, outcome: Option<Outcome>) -> TriageRecord {
    TriageRecord {
        format_version: FORMAT_VERSION,
        rid: WEFORGE_RID.to_string(),
        issue: issue.to_string(),
        title: "A title".to_string(),
        author: OPERATOR_DID.to_string(),
        judged_at,
        history_head: "head".to_string(),
        status: if outcome.is_some() {
            RecordStatus::Open
        } else {
            RecordStatus::Untriaged
        },
        outcome,
        evidence: String::new(),
        prior: Vec::new(),
        writes: Vec::new(),
        execution: None,
        follow_ups: Vec::new(),
        standing_listed: None,
    }
}

fn routine() -> Outcome {
    Outcome::Routine {
        acceptance: "it works".to_string(),
    }
}

fn deferral(after: Date) -> Outcome {
    Outcome::Defer {
        reason: "later".to_string(),
        revisit: Revisit::After { date: after },
    }
}

fn escalation(id: &str, raised: Date, status: EscalationStatus) -> Escalation {
    Escalation {
        format_version: FORMAT_VERSION,
        id: id.to_string(),
        rid: WEFORGE_RID.to_string(),
        issue: Some(ISSUE.to_string()),
        raised,
        decision: format!("Decide {id}"),
        options: vec!["do it".to_string(), "leave it".to_string()],
        evidence: "The issue asks for it.".to_string(),
        patch: None,
        status,
    }
}

fn completion(issue: &str, audited: bool) -> Completion {
    Completion {
        rid: WEFORGE_RID.to_string(),
        issue: issue.to_string(),
        patch: PATCH.to_string(),
        commit: COMMIT.to_string(),
        delivery: "merged, no delivery procedure".to_string(),
        audited,
    }
}

/// The text of one section of a briefing, from its heading to the next.
fn section<'a>(briefing: &'a str, heading: &str) -> &'a str {
    let start = briefing
        .find(&format!("\n## {heading}\n"))
        .unwrap_or_else(|| panic!("{heading} is missing:\n{briefing}"));
    let rest = &briefing[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |end| end + 3);
    &rest[..end]
}

impl Setup {
    fn render(&self, journal: &RunJournal, previous: Option<&RunJournal>) -> String {
        render(&self.ledger, &self.config, journal, previous).expect("the briefing renders")
    }

    fn write(&self, record: &TriageRecord) {
        self.ledger
            .write_triage(record)
            .expect("a record is written");
    }

    fn put(&self, escalation: &Escalation) {
        self.ledger
            .write_escalation(escalation)
            .expect("an escalation is written");
    }

    fn triage(&self, issue: &str) -> TriageRecord {
        self.ledger
            .triage(WEFORGE_RID, issue)
            .expect("the record reads")
            .expect("the record exists")
    }
}

#[test]
fn a_quiet_night_prints_the_counts_and_none_under_every_section() {
    let s = setup();
    s.write(&record(
        ISSUE,
        datetime!(2026-10-24 01:30 UTC),
        Some(routine()),
    ));
    let mut quiet = journal(date!(2026 - 10 - 24));
    quiet.measurements = Some(Measurements {
        open_issues: Some(3),
        triaged_within_one_run: None,
        filed_this_run: Some(1),
        stale_untriaged: Some(0),
        open_escalations: 0,
        oldest_escalation_days: None,
        median_escalation_answer_hours: None,
        median_filing_to_first_triage_hours: Some(2.0),
        median_filing_to_solved_days: None,
        routine_completions: 0,
        corrections: 0,
        wrong_call_rate: None,
        incomplete_runs: 0,
    });

    let briefing = s.render(&quiet, None);

    assert_eq!(
        briefing,
        "\
# Docket briefing, 2026-10-24

Served: weforge (3 open issues, 1 triaged this run, 0 deferred). Run began 01:00 UTC and completed every stage.

## 1. Routine changes completed

None.

## 2. Escalations

### New this run

None.

### Standing

None.

## 3. Deferrals that came due

None.

## 4. Unfinished work

None.

## 5. Audit sample

None.

## 6. Measurements

open_issues=3 triaged_within_one_run=- filed_this_run=1 stale_untriaged=0 open_escalations=0 \
oldest_escalation_days=- median_escalation_answer_hours=- \
median_filing_to_first_triage_hours=2.0 median_filing_to_solved_days=- routine_completions=0 \
corrections=0 wrong_call_rate=- incomplete_runs=0
"
    );
}

#[test]
fn a_night_that_did_not_finish_says_why_in_the_header() {
    let s = setup();
    let mut night = journal(date!(2026 - 10 - 24));
    night.unfinished = vec![
        "the deadline passed before execute; no launches were made".to_string(),
        "weforge 1234567: the execution stopped\nat checks".to_string(),
    ];

    let briefing = s.render(&night, None);

    assert!(
        briefing.contains(
            "Run began 01:00 UTC and did not complete every stage: the deadline passed before \
             execute; no launches were made; weforge 1234567: the execution stopped at checks."
        ),
        "{briefing}"
    );
    assert!(
        section(&briefing, "4. Unfinished work")
            .contains("- weforge 1234567: the execution stopped\n  at checks\n"),
        "{briefing}"
    );
}

#[test]
fn completed_changes_name_issue_patch_commit_and_delivery() {
    let s = setup();
    s.write(&record(
        ISSUE,
        datetime!(2026-10-24 01:30 UTC),
        Some(routine()),
    ));
    let mut night = journal(date!(2026 - 10 - 24));
    night.completions = vec![completion(ISSUE, false)];

    let briefing = s.render(&night, None);

    assert_eq!(
        section(&briefing, "1. Routine changes completed"),
        "## 1. Routine changes completed\n\n- weforge a1b2c3d A title: patch 0e3878c, merged as \
         5f1d3a7; merged, no delivery procedure.\n"
    );
}

#[test]
fn new_escalations_come_before_standing_ones_and_standing_text_is_unchanged() {
    let s = setup();
    let first = journal(date!(2026 - 10 - 24));
    let before = journal(date!(2026 - 10 - 23));
    s.put(&escalation(
        "esc-1",
        date!(2026 - 10 - 20),
        EscalationStatus::Standing,
    ));
    s.put(&escalation(
        "esc-2",
        date!(2026 - 10 - 24),
        EscalationStatus::Standing,
    ));
    s.put(&escalation(
        "esc-3",
        date!(2026 - 10 - 21),
        EscalationStatus::Answered {
            file: "answer-1.md".to_string(),
            applied: date!(2026 - 10 - 22),
        },
    ));

    let one = s.render(&first, Some(&before));

    let escalations = section(&one, "2. Escalations");
    assert_eq!(
        escalations,
        "## 2. Escalations\n\n### New this run\n\n- esc-2: Decide esc-2 (weforge a1b2c3d). Options: \
         do it; leave it. Answer: escalations/esc-2/\n\n### Standing\n\n- esc-1 (since \
         2026-10-20): Decide esc-1\n"
    );
    let standing = "- esc-1 (since 2026-10-20): Decide esc-1\n";

    let two = s.render(&journal(date!(2026 - 10 - 25)), Some(&first));

    let escalations = section(&two, "2. Escalations");
    assert!(
        escalations.contains(&format!(
            "### New this run\n\nNone.\n\n### Standing\n\n{standing}"
        )),
        "{escalations}"
    );
    assert!(
        escalations.contains("- esc-2 (since 2026-10-24): Decide esc-2\n"),
        "{escalations}"
    );
    assert!(escalations.find("esc-1").unwrap() < escalations.find("esc-2 (").unwrap());
}

#[test]
fn an_escalation_without_options_has_none_listed_and_a_long_decision_is_one_entry() {
    let s = setup();
    let mut asked = escalation("esc-1", date!(2026 - 10 - 24), EscalationStatus::Standing);
    asked.options = Vec::new();
    asked.decision = "Is the first reading right?\n\nThe second reading is the other.".to_string();
    s.put(&asked);

    let briefing = s.render(&journal(date!(2026 - 10 - 24)), None);

    assert_eq!(
        section(&briefing, "2. Escalations"),
        "## 2. Escalations\n\n### New this run\n\n- esc-1: Is the first reading right?\n\n  The \
         second reading is the other. (weforge a1b2c3d). Answer: escalations/esc-1/\n\n### \
         Standing\n\nNone.\n"
    );
}

#[test]
fn a_standing_deferral_is_listed_once() {
    let s = setup();
    let first = journal(date!(2026 - 10 - 24));
    let judged = datetime!(2026-10-24 01:30 UTC) - Duration::days(91);
    s.write(&record(
        ISSUE,
        judged,
        Some(deferral(date!(2027 - 06 - 01))),
    ));
    let young = "b".repeat(40);
    s.write(&record(
        &young,
        datetime!(2026-10-24 01:30 UTC) - Duration::days(89),
        Some(deferral(date!(2027 - 06 - 01))),
    ));

    let one = s.render(&first, None);

    assert_eq!(
        section(&one, "3. Deferrals that came due"),
        "## 3. Deferrals that came due\n\n- weforge a1b2c3d A title: standing since 2026-07-25; \
         revisit after 2027-06-01\n"
    );
    assert_eq!(s.triage(ISSUE).standing_listed, Some(date!(2026 - 10 - 24)));
    assert_eq!(s.triage(&young).standing_listed, None);

    let two = s.render(&journal(date!(2026 - 10 - 25)), Some(&first));
    assert!(
        section(&two, "3. Deferrals that came due").contains("None."),
        "{two}"
    );

    // The first day's briefing, rendered again, still lists it and writes
    // nothing.
    let again = rerender(&s.ledger, &s.config, &first, None).unwrap();
    assert_eq!(again, one);
    assert_eq!(s.triage(ISSUE).standing_listed, Some(date!(2026 - 10 - 24)));
}

#[test]
fn unreadable_answers_and_unknown_identifiers_appear_under_unfinished() {
    let s = setup();
    s.put(&escalation(
        "esc-1",
        date!(2026 - 10 - 20),
        EscalationStatus::Unreadable {
            file: "answer-1.md".to_string(),
            problem: "the file has no decision: line.".to_string(),
        },
    ));
    let mut night = journal(date!(2026 - 10 - 24));
    night.unknown_answers = vec!["esc-20990101-7".to_string()];

    let briefing = s.render(&night, None);

    assert_eq!(
        section(&briefing, "4. Unfinished work"),
        "## 4. Unfinished work\n\n- esc-1 (weforge a1b2c3d): the answer answer-1.md is \
         unreadable: the file has no decision: line. Correct the answer in escalations/esc-1/.\n\
         - escalations/esc-20990101-7/ holds an answer, but the loop raised no escalation \
         esc-20990101-7.\n"
    );
}

#[test]
fn routes_a_skipped_triage_left_unwritten_are_listed_as_waiting() {
    let s = setup();
    let route = || Outcome::Route {
        destination: "rad:zOther".to_string(),
        title: "Moved".to_string(),
        description: "It belongs elsewhere.".to_string(),
    };
    let waiting = "c".repeat(40);
    let routed = "d".repeat(40);
    s.write(&record(
        &waiting,
        datetime!(2026-10-23 01:30 UTC),
        Some(route()),
    ));
    let mut done = record(&routed, datetime!(2026-10-23 01:30 UTC), Some(route()));
    done.writes.push(IssueWrite {
        kind: WriteKind::Routed {
            new_issue: "n".to_string(),
            destination: "rad:zOther".to_string(),
        },
        at: datetime!(2026-10-23 02:00 UTC),
        history_head_after: "head".to_string(),
    });
    s.write(&done);
    let mut skipped = journal(date!(2026 - 10 - 24));
    skipped.unfinished =
        vec!["the deadline passed before triage; no launches were made".to_string()];

    let briefing = s.render(&skipped, None);

    let unfinished = section(&briefing, "4. Unfinished work");
    assert!(
        unfinished.contains("- route of weforge ccccccc waits for the next run\n"),
        "{unfinished}"
    );
    assert!(!unfinished.contains("ddddddd"), "{unfinished}");

    let ran = s.render(&journal(date!(2026 - 10 - 24)), None);
    assert!(!ran.contains("waits for the next run"), "{ran}");
}

#[test]
fn every_completion_is_in_the_audit_sample_when_the_share_is_one() {
    let s = setup();
    let mut night = journal(date!(2026 - 10 - 24));
    night.completions = vec![completion(ISSUE, true), completion(&"e".repeat(40), true)];

    let briefing = s.render(&night, None);

    assert_eq!(
        section(&briefing, "5. Audit sample"),
        "## 5. Audit sample\n\n- glance: weforge a1b2c3d, patch 0e3878c, commit 5f1d3a7\n- \
         glance: weforge eeeeeee, patch 0e3878c, commit 5f1d3a7\n"
    );

    night.completions[1].audited = false;
    let sampled = s.render(&night, None);
    assert!(
        !section(&sampled, "5. Audit sample").contains("eeeeeee"),
        "{sampled}"
    );
}

#[test]
fn the_measurements_line_counts_stale_untriaged_issues_and_incomplete_runs() {
    let s = setup();
    let today = date!(2026 - 10 - 24);
    let forge = &s.world.forge;
    let stale = forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "Old",
        "Waiting.",
        1_700_000_000_000,
    );
    let fresh_ms = 1_792_000_000_000;
    let fresh = forge.open_issue(WEFORGE_RID, OPERATOR_DID, "New", "Recent.", fresh_ms);
    let opened = s.rad.issue(WEFORGE_RID, &fresh).unwrap().opened_at;
    let mut judged = record(&fresh, opened + Duration::hours(2), Some(routine()));
    judged.status = RecordStatus::Resolved;
    judged.writes.push(IssueWrite {
        kind: WriteKind::Resolved {
            patch: PATCH.to_string(),
            commit: COMMIT.to_string(),
        },
        at: opened + Duration::days(3),
        history_head_after: "head".to_string(),
    });
    s.write(&judged);
    s.put(&escalation(
        "esc-1",
        today - Duration::days(4),
        EscalationStatus::Standing,
    ));
    s.put(&escalation(
        "esc-2",
        today - Duration::days(5),
        EscalationStatus::Answered {
            file: "answer-1.md".to_string(),
            applied: today - Duration::days(3),
        },
    ));
    let notes = s.ledger.root().join("corrections");
    fs::create_dir_all(&notes).unwrap();
    fs::write(notes.join("2026-10-20-1.md"), "A wrong call.\n").unwrap();
    let mut earlier = journal(today - Duration::days(1));
    earlier.unfinished = vec!["the triage stage failed".to_string()];
    earlier.started_at = opened - Duration::days(1);
    s.ledger.write_journal(&earlier).unwrap();
    // A deferral that waits is counted but its issue is never read.
    let waiting = forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "Later",
        "Not yet.",
        1_700_000_000_001,
    );
    s.write(&record(
        &waiting,
        datetime!(2020-01-01 00:00 UTC),
        Some(deferral(date!(2027 - 06 - 01))),
    ));
    let mut night = journal(today);
    night.stages[0].notes = vec![format!("weforge: open issues {stale} {fresh} {waiting}")];
    night.completions = vec![completion(&fresh, true)];
    let reads = s.world.rad_calls().len();

    let m = measure(&s.ledger, &s.config, &s.rad, &night, today).unwrap();

    assert!(
        s.world.rad_calls()[reads..]
            .iter()
            .all(|call| !call.contains(&waiting)),
        "the waiting deferral was read"
    );
    assert_eq!(
        measurements_line(&m),
        "open_issues=3 triaged_within_one_run=1 filed_this_run=1 stale_untriaged=1 \
         open_escalations=1 oldest_escalation_days=4 median_escalation_answer_hours=48.0 \
         median_filing_to_first_triage_hours=2.0 median_filing_to_solved_days=3.0 \
         routine_completions=1 corrections=1 wrong_call_rate=1.00 incomplete_runs=1"
    );
}

#[test]
fn a_run_that_never_briefed_counts_as_incomplete() {
    let s = setup();
    let today = date!(2026 - 10 - 24);
    let mut stopped = journal(today - Duration::days(1));
    stopped.complete = false;
    s.ledger.write_journal(&stopped).unwrap();
    s.ledger
        .write_journal(&journal(today - Duration::days(2)))
        .unwrap();

    let m = measure(&s.ledger, &s.config, &s.rad, &journal(today), today).unwrap();

    assert_eq!(m.incomplete_runs, 1);
}

#[test]
fn a_forge_that_cannot_be_read_leaves_its_measurements_unset() {
    let s = setup();
    let today = date!(2026 - 10 - 24);
    s.world.forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "Old",
        "Waiting.",
        1_700_000_000_000,
    );
    let mut broken = Clone::clone(&s.rad);
    broken.bin = "/nonexistent/rad".into();

    let m = measure(&s.ledger, &s.config, &broken, &journal(today), today).unwrap();

    assert_eq!(
        measurements_line(&m),
        "open_issues=- triaged_within_one_run=- filed_this_run=- stale_untriaged=- \
         open_escalations=0 oldest_escalation_days=- median_escalation_answer_hours=- \
         median_filing_to_first_triage_hours=- median_filing_to_solved_days=- \
         routine_completions=0 corrections=0 wrong_call_rate=- incomplete_runs=0"
    );
}

#[test]
fn the_index_names_what_stands_and_links_the_latest_briefing() {
    let s = setup();
    s.put(&escalation(
        "esc-1",
        date!(2026 - 10 - 20),
        EscalationStatus::Standing,
    ));
    s.put(&escalation(
        "esc-2",
        date!(2026 - 10 - 20),
        EscalationStatus::Answered {
            file: "answer-1.md".to_string(),
            applied: date!(2026 - 10 - 21),
        },
    ));
    s.write(&record(
        ISSUE,
        datetime!(2026-10-24 01:30 UTC),
        Some(deferral(date!(2026 - 12 - 01))),
    ));
    let mut night = journal(date!(2026 - 10 - 24));
    night.unfinished = vec!["a stage failed".to_string()];

    let index = render_index(&s.ledger, &s.config, &night).unwrap();

    assert_eq!(
        index,
        format!(
            "\
# The docket ledger

Last run: 2026-10-24, did not complete every stage. Latest briefing: [2026-10-24](briefings/2026-10-24.md).

## Served repositories

- weforge (`{WEFORGE_RID}`)

## Open escalations

- `esc-1`: Decide esc-1

## Deferred issues

- weforge a1b2c3d A title: after 2026-12-01
"
        )
    );
}

#[test]
fn brief_rerenders_the_same_text_from_the_ledger() {
    let s = setup();
    let today = s.world.today();
    let today_date = Date::parse(&today, DATE_FORMAT).unwrap();
    let issue = s.world.forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "Waiting",
        "Do it later.",
        1_790_000_000_000,
    );
    let history = s.rad.issue_history(WEFORGE_RID, &issue).unwrap();
    let mut old = record(
        &issue,
        OffsetDateTime::now_utc() - Duration::days(120),
        Some(deferral(today_date + Duration::days(30))),
    );
    old.history_head = history.head().to_string();
    s.write(&old);
    s.put(&escalation(
        "esc-1",
        today_date - Duration::days(2),
        EscalationStatus::Standing,
    ));

    s.ledger
        .write_journal(&journal(today_date - Duration::days(1)))
        .unwrap();

    let ran = s.world.run(&today);
    assert_eq!(ran.status.code(), Some(0), "{}", text(&ran.stderr));

    let committed =
        fs::read_to_string(s.world.ledger().join(format!("briefings/{today}.md"))).unwrap();
    assert!(committed.contains("standing since"), "{committed}");
    assert!(committed.contains("- esc-1 (since"), "{committed}");
    let printed = s
        .world
        .docket()
        .args(["brief", "--config"])
        .arg(&s.world.config)
        .args(["--date", &today])
        .output()
        .unwrap();
    assert_eq!(printed.status.code(), Some(0), "{}", text(&printed.stderr));
    assert_eq!(text(&printed.stdout), committed);
    assert_eq!(s.triage(&issue).standing_listed, Some(today_date));

    // With no committed briefing the text is rendered from the ledger, and
    // it is the same text.
    fs::remove_file(s.world.ledger().join(format!("briefings/{today}.md"))).unwrap();
    let rendered = s
        .world
        .docket()
        .args(["brief", "--config"])
        .arg(&s.world.config)
        .args(["--date", &today])
        .output()
        .unwrap();
    assert_eq!(
        rendered.status.code(),
        Some(0),
        "{}",
        text(&rendered.stderr)
    );
    assert_eq!(text(&rendered.stdout), committed);

    let unknown = s
        .world
        .docket()
        .args(["brief", "--config"])
        .arg(&s.world.config)
        .args(["--date", "2020-01-01"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    assert!(
        text(&unknown.stderr).contains("no briefing or run of 2020-01-01"),
        "{}",
        text(&unknown.stderr)
    );
}

#[test]
fn a_single_open_issue_is_counted_in_the_singular() {
    let s = setup();
    let mut night = journal(date!(2026 - 10 - 24));
    night.stages[0].notes = vec![format!("weforge: open issues {ISSUE}")];

    let briefing = s.render(&night, None);

    assert!(
        briefing.contains("Served: weforge (1 open issue, 0 triaged this run, 0 deferred)."),
        "{briefing}"
    );
}

#[test]
fn a_judgment_dated_before_the_filing_counts_as_no_wait() {
    let s = setup();
    let today = date!(2026 - 10 - 24);
    let issue = s.world.forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "New",
        "Recent.",
        1_792_000_000_000,
    );
    let opened = s.rad.issue(WEFORGE_RID, &issue).unwrap().opened_at;
    s.write(&record(
        &issue,
        opened - Duration::hours(5),
        Some(routine()),
    ));
    let mut night = journal(today);
    night.stages[0].notes = vec![format!("weforge: open issues {issue}")];

    let m = measure(&s.ledger, &s.config, &s.rad, &night, today).unwrap();

    assert_eq!(m.median_filing_to_first_triage_hours, Some(0.0));
}

#[test]
fn brief_prints_an_earlier_days_committed_briefing_after_a_later_run_changed_the_ledger() {
    let s = setup();
    let first = Date::parse(&s.world.today(), DATE_FORMAT).unwrap() + Duration::days(1);
    let second = first + Duration::days(1);
    s.put(&escalation("esc-1", first, EscalationStatus::Standing));
    let run = |date: Date| {
        let output = s.world.run(&date.format(DATE_FORMAT).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        fs::read_to_string(s.world.ledger().join(format!(
            "briefings/{}.md",
            date.format(DATE_FORMAT).unwrap()
        )))
        .unwrap()
    };
    let one = run(first);
    assert!(one.contains("### New this run\n\n- esc-1:"), "{one}");

    // The operator's answer cannot be read, which changes the escalation.
    let answer = s.ledger.root().join("escalations/esc-1/answer-1.md");
    fs::write(answer, "no decision here\n").unwrap();
    let two = run(second);
    assert!(
        two.contains("the answer answer-1.md is unreadable"),
        "{two}"
    );

    let printed = s
        .world
        .docket()
        .args(["brief", "--config"])
        .arg(&s.world.config)
        .args(["--date", &first.format(DATE_FORMAT).unwrap()])
        .output()
        .unwrap();
    assert_eq!(printed.status.code(), Some(0), "{}", text(&printed.stderr));
    assert_eq!(text(&printed.stdout), one);
}
