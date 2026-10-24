//! The run: the lock, the journal, the fixed cycle with its resume, the
//! deadline and the quiet-night briefing, through the `docket` binary.

mod support;

use docket::forge::Rad;
use docket::ledger::Ledger;
use docket::ledger::git::LedgerGit;
use docket::ledger::records::{
    Completion, DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, RunJournal, Stage,
    StageResult,
};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use support::{World, text};
use time::format_description::well_known::Rfc3339;
use time::macros::date;
use time::{Date, OffsetDateTime};

/// A date long past, whose deadline has long passed.
const LONG_AGO: &str = "2020-01-01";

fn journal_file(world: &World, date: &str) -> Value {
    let path = world.ledger().join("runs").join(format!("{date}.json"));
    serde_json::from_slice(&fs::read(&path).expect("the journal is written"))
        .expect("the journal is JSON")
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        text(&output.stderr)
    );
    text(&output.stdout).trim().to_string()
}

fn briefing(world: &World, date: &str) -> String {
    fs::read_to_string(world.ledger().join("briefings").join(format!("{date}.md")))
        .expect("the briefing is written")
}

fn stage_names(journal: &Value) -> Vec<&str> {
    journal["stages"]
        .as_array()
        .expect("stages are a list")
        .iter()
        .map(|stage| stage["stage"].as_str().expect("a stage has a name"))
        .collect()
}

#[test]
fn a_run_over_a_repository_with_no_issues_leaves_a_journal_and_a_briefing() {
    let world = World::new();
    let today = world.today();

    let output = world.run(&today);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let journal = journal_file(&world, &today);
    assert_eq!(journal["complete"], true);
    assert_eq!(
        stage_names(&journal),
        ["sync", "reconcile", "triage", "execute", "brief"]
    );
    let briefing = briefing(&world, &today);
    for heading in [
        "## 1. Routine changes completed",
        "## 2. Escalations",
        "## 3. Deferrals that came due",
        "## 4. Unfinished work",
        "## 5. Audit sample",
        "## 6. Measurements",
    ] {
        assert!(
            briefing.contains(heading),
            "{heading} is missing:\n{briefing}"
        );
    }
    assert!(briefing.contains("None."), "{briefing}");
    let index = fs::read_to_string(world.ledger().join("index.md")).expect("the index is written");
    assert!(index.contains(&format!("briefings/{today}.md")), "{index}");

    let head = git(&world.ledger(), &["rev-parse", "HEAD"]);
    let remote = git(&world.ledger(), &["ls-remote", "rad", "refs/heads/main"]);
    assert_eq!(remote.split_whitespace().next(), Some(head.as_str()));
    assert_eq!(git(&world.ledger(), &["status", "--porcelain"]), "");

    let calls = world.rad_calls();
    let announced = |rid: &str| {
        calls
            .iter()
            .any(|call| call == &["sync", "--announce", rid])
    };
    assert!(announced(world.weforge_rid()), "{calls:?}");
    assert!(
        calls
            .iter()
            .filter(|call| call[..2] == ["sync", "--announce"])
            .count()
            == 2,
        "{calls:?}"
    );
}

#[test]
fn the_sync_stage_clones_the_repository_arms_it_and_notes_its_open_issues() {
    let world = World::new();
    let id = world.forge.open_issue(
        world.weforge_rid(),
        support::DID,
        "A bug",
        "It breaks.",
        1_791_000_000_000,
    );
    // The triage worker defers the issue, so the run leaves nothing unfinished.
    world.plan(json!({"triage": [[{
        "call": "file_triage",
        "arguments": {
            "issue": id,
            "outcome": {
                "kind": "defer",
                "reason": "It waits on the release.",
                "revisit": {"type": "after", "date": "2099-01-01"}
            },
            "evidence": "Read the issue."
        }
    }]]}));
    let today = world.today();

    let output = world.run(&today);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let journal = journal_file(&world, &today);
    assert_eq!(
        journal["stages"][0]["notes"][0],
        format!("weforge: open issues {id}")
    );
    let clone = world.work.join("repos/weforge");
    assert!(clone.join("README.md").is_file());
    assert_eq!(
        git(&clone, &["config", "core.hooksPath"]),
        world.work.join("guards/hooks").to_str().unwrap()
    );
}

#[test]
fn a_claude_launch_that_names_no_served_model_is_listed_without_failing_the_run() {
    let world = World::new();
    let id = world.forge.open_issue(
        world.weforge_rid(),
        support::DID,
        "A bug",
        "It breaks.",
        1_791_000_000_000,
    );
    world.plan(json!({"triage": [[
        {"served_model": ""},
        {
            "call": "file_triage",
            "arguments": {
                "issue": id,
                "outcome": {
                    "kind": "defer",
                    "reason": "It waits on the release.",
                    "revisit": {"type": "after", "date": "2099-01-01"}
                },
                "evidence": "Read the issue."
            }
        }
    ]]}));
    let today = world.today();

    let output = world.run(&today);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let journal = journal_file(&world, &today);
    let notices = journal["notices"].as_array().expect("a list of notices");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let notice = notices[0].as_str().expect("a notice");
    assert!(
        notice.starts_with("the triage launch named no served model, so the ")
            && notice.contains(" model its tier asks for is unconfirmed"),
        "{notice}"
    );
    assert_eq!(journal["unfinished"], json!([]));
    let briefing = briefing(&world, &today);
    let unfinished = &briefing[briefing.find("## 4. Unfinished work").expect("section 4")..];
    assert!(unfinished.contains(notice), "{briefing}");
    assert!(briefing.contains("completed every stage"), "{briefing}");
}

#[test]
fn a_second_firing_while_the_lock_is_held_does_nothing() {
    let world = World::new();
    fs::create_dir_all(&world.work).expect("the work area");
    let lock = File::options()
        .create(true)
        .append(true)
        .open(world.work.join(".docket.lock"))
        .expect("the lock file");
    lock.try_lock().expect("the test takes the lock");

    let output = world.run(&world.today());

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout).trim(),
        format!(
            "a docket run holds {}/.docket.lock; this firing does nothing",
            world.work.display()
        )
    );
    assert!(!world.ledger().exists());
    assert!(world.rad_calls().is_empty());
}

#[test]
fn a_firing_that_finds_the_lock_held_for_a_day_exits_1_naming_the_lock_and_its_age() {
    let world = World::new();
    fs::create_dir_all(&world.work).expect("the work area");
    let mut lock = File::options()
        .create(true)
        .append(true)
        .open(world.work.join(".docket.lock"))
        .expect("the lock file");
    let began = (OffsetDateTime::now_utc() - time::Duration::hours(21))
        .format(&Rfc3339)
        .expect("an instant formats");
    writeln!(lock, "{began}").expect("the lock names its run's start");
    lock.try_lock().expect("the test takes the lock");

    let output = world.run(&world.today());

    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stderr).trim(),
        format!(
            "docket: {}/.docket.lock has been held for 21 hours by a run that began at {began}; \
             that run may be hung: stop it, then run its day again",
            world.work.display()
        )
    );
    assert!(!world.ledger().exists());
    assert!(world.rad_calls().is_empty());
}

#[test]
fn a_run_writes_its_start_into_the_lock() {
    let world = World::new();
    let before = OffsetDateTime::now_utc();

    assert_eq!(world.run(&world.today()).status.code(), Some(0));

    let written = fs::read_to_string(world.work.join(".docket.lock")).expect("the lock file");
    let began = OffsetDateTime::parse(written.trim(), &Rfc3339).expect("an instant");
    assert!(began >= before - time::Duration::seconds(1), "{written}");
}

/// The world's ledger, founded as a first run founds it.
fn founded_ledger(world: &World) -> Ledger {
    let config = docket::config::load(&world.config).expect("the world loads");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    LedgerGit::open_or_create(&config, &rad)
        .expect("the ledger is founded")
        .1
}

/// A run of `date` with no stage finished.
fn bare_journal(date: Date, complete: bool) -> RunJournal {
    let started = date.with_hms(1, 0, 0).expect("a time of day").assume_utc();
    RunJournal {
        format_version: FORMAT_VERSION,
        date,
        started_at: started,
        deadline_at: started + time::Duration::hours(5),
        stages: Vec::new(),
        launches: Vec::new(),
        completions: Vec::new(),
        unfinished: Vec::new(),
        due_deferrals: Vec::new(),
        unknown_answers: Vec::new(),
        notices: Vec::new(),
        environment: Vec::new(),
        measurements: None,
        complete,
        folded_into: None,
    }
}

fn day(date: Date) -> String {
    date.format(DATE_FORMAT).expect("a date formats")
}

#[test]
fn a_run_after_an_interrupted_one_briefs_what_that_run_recorded_once() {
    let world = World::new();
    let ledger = founded_ledger(&world);
    let today = Date::parse(&world.today(), DATE_FORMAT).expect("a date");
    let yesterday = today - time::Duration::days(1);
    ledger
        .write_journal(&bare_journal(today - time::Duration::days(2), true))
        .expect("the journal is written");
    let mut interrupted = bare_journal(yesterday, false);
    interrupted.completions = vec![Completion {
        rid: world.weforge_rid().to_string(),
        issue: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_string(),
        patch: "0e3878c703bde7fe620ec1eed4c75095421d7798".to_string(),
        commit: "5f1d3a7c9e2b4d6f8a0c1e3b5d7f9a1c3e5b7d9f".to_string(),
        delivery: "merged, no delivery procedure".to_string(),
        audited: true,
    }];
    interrupted.unfinished = vec!["weforge a1b2c3d: the closing write was not made".to_string()];
    ledger
        .write_journal(&interrupted)
        .expect("the journal is written");
    ledger
        .write_escalation(&Escalation {
            format_version: FORMAT_VERSION,
            id: "esc-raised-in-the-interrupted-run".to_string(),
            rid: world.weforge_rid().to_string(),
            issue: None,
            raised: yesterday,
            decision: "Whether the interrupted run's question stands.".to_string(),
            options: Vec::new(),
            evidence: "Raised before the run stopped.".to_string(),
            patch: None,
            status: EscalationStatus::Standing,
        })
        .expect("the escalation is written");

    let output = world.run(&day(today));

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let shown = briefing(&world, &day(today));
    let block = format!("### From the interrupted run of {}", day(yesterday));
    assert_eq!(shown.matches(&block).count(), 3, "{shown}");
    for line in [
        "- weforge a1b2c3d: patch 0e3878c, merged as 5f1d3a7; merged, no delivery procedure.",
        &format!(
            "- The run of {} stopped before it briefed; what it recorded is listed here.",
            day(yesterday)
        ),
        "- weforge a1b2c3d: the closing write was not made",
        "- glance: weforge a1b2c3d, patch 0e3878c, commit 5f1d3a7",
    ] {
        assert!(shown.contains(line), "{line} is missing:\n{shown}");
    }
    let new = &shown[shown.find("### New this run").expect("new escalations")
        ..shown.find("### Standing").expect("standing escalations")];
    assert!(
        new.contains("esc-raised-in-the-interrupted-run"),
        "the interrupted run does not bound what is new:\n{shown}"
    );
    assert_eq!(
        journal_file(&world, &day(yesterday))["folded_into"],
        day(today)
    );

    let tomorrow = today + time::Duration::days(1);
    assert_eq!(world.run(&day(tomorrow)).status.code(), Some(0));
    let later = briefing(&world, &day(tomorrow));
    assert!(!later.contains("From the interrupted run"), "{later}");
}

/// A run of `date` that stopped before it briefed, having merged one patch
/// of the issue `issue`.
fn interrupted_journal(world: &World, date: Date, issue: &str) -> RunJournal {
    let mut journal = bare_journal(date, false);
    journal.completions = vec![Completion {
        rid: world.weforge_rid().to_string(),
        issue: issue.to_string(),
        patch: "0e3878c703bde7fe620ec1eed4c75095421d7798".to_string(),
        commit: "5f1d3a7c9e2b4d6f8a0c1e3b5d7f9a1c3e5b7d9f".to_string(),
        delivery: "merged, no delivery procedure".to_string(),
        audited: false,
    }];
    journal
}

#[test]
fn a_run_after_two_interrupted_ones_in_a_row_briefs_what_both_recorded() {
    let world = World::new();
    let ledger = founded_ledger(&world);
    let today = Date::parse(&world.today(), DATE_FORMAT).expect("a date");
    let first = today - time::Duration::days(2);
    let second = today - time::Duration::days(1);
    ledger
        .write_journal(&bare_journal(today - time::Duration::days(3), true))
        .expect("the journal is written");
    let mut folded = interrupted_journal(&world, first, "1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    folded.folded_into = Some(second);
    ledger
        .write_journal(&folded)
        .expect("the journal is written");
    ledger
        .write_journal(&interrupted_journal(
            &world,
            second,
            "2222222bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ))
        .expect("the journal is written");

    let output = world.run(&day(today));

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let shown = briefing(&world, &day(today));
    for line in [
        format!("### From the interrupted run of {}", day(first)),
        format!("### From the interrupted run of {}", day(second)),
        "- weforge 1111111: patch 0e3878c".to_string(),
        "- weforge 2222222: patch 0e3878c".to_string(),
    ] {
        assert!(shown.contains(&line), "{line} is missing:\n{shown}");
    }
    for date in [first, second] {
        assert_eq!(journal_file(&world, &day(date))["folded_into"], day(today));
    }
}

#[test]
fn a_rerun_of_a_folded_day_names_the_briefing_that_already_reported_it() {
    let world = World::new();
    let ledger = founded_ledger(&world);
    let today = Date::parse(&world.today(), DATE_FORMAT).expect("a date");
    let yesterday = today - time::Duration::days(1);
    ledger
        .write_journal(&interrupted_journal(
            &world,
            yesterday,
            "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
        ))
        .expect("the journal is written");
    assert_eq!(world.run(&day(today)).status.code(), Some(0));

    // Past its deadline, the rerun launches nothing and exits 1.
    let output = world.run(&day(yesterday));

    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let shown = briefing(&world, &day(yesterday));
    let note = format!(
        "The briefing of {} already reported what this run recorded before it was interrupted.",
        day(today)
    );
    assert!(shown.contains(&note), "{note} is missing:\n{shown}");
    assert_eq!(
        journal_file(&world, &day(yesterday))["folded_into"],
        day(today)
    );
}

#[test]
fn a_rerun_of_a_day_folded_into_one_that_never_briefed_briefs_it_alone() {
    let world = World::new();
    let ledger = founded_ledger(&world);
    let today = Date::parse(&world.today(), DATE_FORMAT).expect("a date");
    let first = today - time::Duration::days(2);
    let second = today - time::Duration::days(1);
    let mut folded = interrupted_journal(&world, first, "1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    folded.folded_into = Some(second);
    ledger
        .write_journal(&folded)
        .expect("the journal is written");
    ledger
        .write_journal(&bare_journal(second, false))
        .expect("the journal is written");

    assert_eq!(world.run(&day(first)).status.code(), Some(1));
    assert_eq!(world.run(&day(second)).status.code(), Some(1));

    let alone = briefing(&world, &day(first));
    assert!(!alone.contains("already reported"), "{alone}");
    assert_eq!(
        journal_file(&world, &day(first))["folded_into"],
        Value::Null
    );
    let later = briefing(&world, &day(second));
    assert!(!later.contains("From the interrupted run"), "{later}");
}

#[test]
fn a_run_under_another_identity_than_the_configured_one_is_refused() {
    let world = World::new();
    let other = "did:key:z6MkSomeoneElsesIdentity";
    let config = world.config_with(|table| {
        table["identity"]["did"] = other.into();
    });

    let output = world
        .docket()
        .args(["run", "--config"])
        .arg(&config)
        .args(["--date", &world.today()])
        .output()
        .expect("docket runs");

    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains(&format!("identity.did is {other}"))
            && stderr.contains("`rad self --did` under")
            && stderr.contains(support::DID),
        "{stderr}"
    );
    assert!(!world.ledger().exists());
}

#[test]
fn the_journal_and_briefing_name_the_works_environment_variables_without_their_values() {
    let world = World::new();
    let today = world.today();

    assert_eq!(world.run(&today).status.code(), Some(0));

    let journal = journal_file(&world, &today);
    let names: Vec<&str> = journal["environment"]
        .as_array()
        .expect("a list of names")
        .iter()
        .map(|name| name.as_str().expect("a name"))
        .collect();
    let mut expected = vec![
        "GIT_CONFIG_NOSYSTEM",
        "HOME",
        "PATH",
        "SSH_AUTH_SOCK",
        docket_fakes::FORGE,
        docket_fakes::STATE,
    ];
    expected.sort_unstable();
    assert_eq!(names, expected);
    assert!(
        briefing(&world, &today).contains(&format!(
            "The works ran with these environment variables: {}.",
            expected.join(", ")
        )),
        "{}",
        briefing(&world, &today)
    );
}

#[test]
fn a_rerun_of_a_complete_date_changes_nothing() {
    let world = World::new();
    let today = world.today();
    assert_eq!(world.run(&today).status.code(), Some(0));
    let head = git(&world.ledger(), &["rev-parse", "HEAD"]);
    let journal = journal_file(&world, &today);
    let briefing_before = briefing(&world, &today);

    let output = world.run(&today);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(git(&world.ledger(), &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&world.ledger(), &["status", "--porcelain"]), "");
    assert_eq!(journal_file(&world, &today), journal);
    assert_eq!(briefing(&world, &today), briefing_before);
}

#[test]
fn a_rerun_of_a_complete_date_publishes_what_the_first_run_could_not() {
    let world = World::new();
    let today = world.today();
    let scripted = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
    let config = world.config_with(|table| {
        table["harnesses"]["rad_bin"] = scripted.to_str().expect("a UTF-8 path").into();
    });
    let run = |prelude: &str| {
        world
            .docket()
            .env("DOCKET_TEST_RAD", world.bin.join("rad"))
            .env("DOCKET_TEST_PRELUDE", prelude)
            .args(["run", "--config"])
            .arg(&config)
            .args(["--date", &today])
            .output()
            .expect("docket runs")
    };
    let announces = |rid: &str| {
        world
            .rad_calls()
            .iter()
            .filter(|call| **call == ["sync", "--announce", rid])
            .count()
    };

    let failed = run(&format!(
        "[ \"$1\" = sync ] && [ \"$2\" = --announce ] && [ \"$3\" = {} ] && {{ echo 'no seed reachable'; exit 1; }}",
        world.weforge_rid()
    ));
    assert_eq!(failed.status.code(), Some(3), "{}", text(&failed.stderr));
    assert_eq!(announces(world.weforge_rid()), 0);
    let head = git(&world.ledger(), &["rev-parse", "HEAD"]);

    let still_failing = run(&format!(
        "[ \"$1\" = sync ] && [ \"$2\" = --announce ] && [ \"$3\" = {} ] && {{ echo 'no seed reachable'; exit 1; }}",
        world.weforge_rid()
    ));
    assert_eq!(still_failing.status.code(), Some(3));
    assert!(text(&still_failing.stderr).contains("no seed reachable"));

    let restored = run("");
    assert_eq!(
        restored.status.code(),
        Some(0),
        "{}",
        text(&restored.stderr)
    );
    assert_eq!(announces(world.weforge_rid()), 1);
    assert_eq!(git(&world.ledger(), &["rev-parse", "HEAD"]), head);
}

#[test]
fn a_run_resumes_at_the_first_incomplete_stage() {
    let world = World::new();
    let config = docket::config::load(&world.config).expect("the world loads");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    let (_, ledger) = LedgerGit::open_or_create(&config, &rad).expect("the ledger is founded");
    let started = OffsetDateTime::now_utc();
    ledger
        .write_journal(&RunJournal {
            format_version: FORMAT_VERSION,
            date: date!(2026 - 10 - 24),
            started_at: started,
            deadline_at: started + time::Duration::hours(5),
            stages: vec![StageResult {
                stage: Stage::Sync,
                completed_at: started,
                notes: vec!["weforge: no open issues".to_string()],
            }],
            launches: Vec::new(),
            completions: Vec::new(),
            unfinished: Vec::new(),
            due_deferrals: Vec::new(),
            unknown_answers: Vec::new(),
            notices: Vec::new(),
            environment: Vec::new(),
            measurements: None,
            complete: false,
            folded_into: None,
        })
        .expect("the journal is written");

    let output = world.run("2026-10-24");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let journal = journal_file(&world, "2026-10-24");
    assert_eq!(
        stage_names(&journal),
        ["sync", "reconcile", "triage", "execute", "brief"]
    );
    assert_eq!(
        journal["stages"][0]["notes"][0], "weforge: no open issues",
        "the finished Sync stage is kept as it was"
    );
    assert!(
        !world
            .rad_calls()
            .iter()
            .any(|call| call == &["sync", "--fetch", world.weforge_rid()]),
        "Sync is not repeated"
    );
}

#[test]
fn a_run_started_after_the_deadline_still_briefs() {
    let world = World::new();

    let output = world.run(LONG_AGO);

    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let journal = journal_file(&world, LONG_AGO);
    assert_eq!(journal["complete"], true);
    assert_eq!(
        journal["unfinished"],
        serde_json::json!([
            "the deadline passed before triage; no launches were made",
            "the deadline passed before execute; no launches were made"
        ])
    );
    let briefing = briefing(&world, LONG_AGO);
    assert!(
        briefing.contains("no launches were made"),
        "the briefing says launches were not made:\n{briefing}"
    );
    assert_eq!(world.run(LONG_AGO).status.code(), Some(1));
}

#[test]
fn a_failed_announce_exits_3_naming_the_repository() {
    let world = World::new();
    let scripted = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
    let config = world.config_with(|table| {
        table["harnesses"]["rad_bin"] = scripted.to_str().expect("a UTF-8 path").into();
    });
    let mut command = world.docket();
    command
        .env("DOCKET_TEST_RAD", world.bin.join("rad"))
        .env(
            "DOCKET_TEST_PRELUDE",
            format!(
                "[ \"$1\" = sync ] && [ \"$2\" = --announce ] && [ \"$3\" = {} ] && {{ echo 'no seed reachable'; exit 1; }}",
                world.weforge_rid()
            ),
        );

    let output = command
        .args(["run", "--config"])
        .arg(&config)
        .args(["--date", &world.today()])
        .output()
        .expect("docket runs");

    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    let stderr = text(&output.stderr);
    assert!(stderr.contains(world.weforge_rid()), "{stderr}");
    assert!(stderr.contains("no seed reachable"), "{stderr}");
}

#[test]
fn a_stage_that_fails_is_listed_as_unfinished_and_the_run_still_briefs() {
    let world = World::new();
    let today = world.today();
    let scripted = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
    let config = world.config_with(|table| {
        table["harnesses"]["rad_bin"] = scripted.to_str().expect("a UTF-8 path").into();
    });
    let output = world
        .docket()
        .env("DOCKET_TEST_RAD", world.bin.join("rad"))
        .env(
            "DOCKET_TEST_PRELUDE",
            format!(
                "[ \"$1\" = sync ] && [ \"$2\" = --fetch ] && [ \"$3\" = {} ] && {{ echo 'no seed reachable'; exit 1; }}",
                world.weforge_rid()
            ),
        )
        .args(["run", "--config"])
        .arg(&config)
        .args(["--date", &today])
        .output()
        .expect("docket runs");

    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let journal = journal_file(&world, &today);
    assert_eq!(journal["complete"], true);
    assert_eq!(
        stage_names(&journal),
        ["sync", "reconcile", "triage", "execute", "brief"]
    );
    let note = journal["stages"][0]["notes"][0].as_str().expect("a note");
    assert!(
        note.starts_with("failed: ") && note.contains("no seed reachable"),
        "{note}"
    );
    let unfinished = journal["unfinished"][0].as_str().expect("an entry");
    assert!(
        unfinished.starts_with("the sync stage failed: ")
            && unfinished.contains("no seed reachable"),
        "{unfinished}"
    );
    let mut rad = Rad::new(&docket::config::load(&world.config).expect("the world loads"));
    rad.env.extend(world.fake_env());
    let rid = rad
        .repository_id(&world.ledger())
        .expect("the ledger has a RID");
    let published = git(
        &world.forge.git_dir(&rid),
        &["show", &format!("main:briefings/{today}.md")],
    );
    assert!(published.contains("the sync stage failed"), "{published}");
}

#[test]
fn inspect_names_the_ledger_and_the_last_run() {
    let world = World::new();
    let today = world.today();
    assert_eq!(world.run(&today).status.code(), Some(0));

    let output = world
        .docket()
        .args(["inspect", "--config"])
        .arg(&world.config)
        .output()
        .expect("docket runs");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout);
    let mut rad = Rad::new(&docket::config::load(&world.config).expect("the world loads"));
    rad.env.extend(world.fake_env());
    let rid = rad
        .repository_id(&world.ledger())
        .expect("the ledger has a RID");
    assert!(
        printed.contains(&format!("config: {}", world.config.display())),
        "{printed}"
    );
    assert!(
        printed.contains(&format!("work: {}", world.work.display())),
        "{printed}"
    );
    assert!(printed.contains(&format!("ledger: {rid}")), "{printed}");
    assert!(
        printed.contains(&format!("last run: {today}, complete")),
        "{printed}"
    );
    assert!(printed.contains("lock: free"), "{printed}");
}
