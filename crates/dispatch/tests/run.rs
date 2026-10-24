//! The run: the lock, the journal, the fixed cycle with its resume, the
//! deadline and the quiet-night briefing, through the `dispatch` binary.

mod support;

use dispatch::forge::Rad;
use dispatch::ledger::git::LedgerGit;
use dispatch::ledger::records::{FORMAT_VERSION, RunJournal, Stage, StageResult};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use support::{World, text};
use time::OffsetDateTime;
use time::macros::date;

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
        "## Routine changes completed",
        "## Escalations",
        "## Deferrals that came due",
        "## Work the loop could not finish",
        "## Audit sample",
        "## Measurements",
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
fn a_second_firing_while_the_lock_is_held_does_nothing() {
    let world = World::new();
    fs::create_dir_all(&world.work).expect("the work area");
    let lock = File::options()
        .create(true)
        .append(true)
        .open(world.work.join(".dispatch.lock"))
        .expect("the lock file");
    lock.try_lock().expect("the test takes the lock");

    let output = world.run(&world.today());

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout).trim(),
        format!(
            "a dispatch run holds {}/.dispatch.lock; this firing does nothing",
            world.work.display()
        )
    );
    assert!(!world.ledger().exists());
    assert!(world.rad_calls().is_empty());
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
            .dispatch()
            .env("DISPATCH_TEST_RAD", world.bin.join("rad"))
            .env("DISPATCH_TEST_PRELUDE", prelude)
            .args(["run", "--config"])
            .arg(&config)
            .args(["--date", &today])
            .output()
            .expect("dispatch runs")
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
    let config = dispatch::config::load(&world.config).expect("the world loads");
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
            measurements: None,
            complete: false,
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
    let mut command = world.dispatch();
    command
        .env("DISPATCH_TEST_RAD", world.bin.join("rad"))
        .env(
            "DISPATCH_TEST_PRELUDE",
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
        .expect("dispatch runs");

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
        .dispatch()
        .env("DISPATCH_TEST_RAD", world.bin.join("rad"))
        .env(
            "DISPATCH_TEST_PRELUDE",
            format!(
                "[ \"$1\" = sync ] && [ \"$2\" = --fetch ] && [ \"$3\" = {} ] && {{ echo 'no seed reachable'; exit 1; }}",
                world.weforge_rid()
            ),
        )
        .args(["run", "--config"])
        .arg(&config)
        .args(["--date", &today])
        .output()
        .expect("dispatch runs");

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
    let mut rad = Rad::new(&dispatch::config::load(&world.config).expect("the world loads"));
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
        .dispatch()
        .args(["inspect", "--config"])
        .arg(&world.config)
        .output()
        .expect("dispatch runs");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout);
    let mut rad = Rad::new(&dispatch::config::load(&world.config).expect("the world loads"));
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
