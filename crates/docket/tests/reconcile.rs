//! The Reconcile stage: operator answers applied, triages invalidated by
//! another identity's operations, deferral conditions checked, issues solved
//! by others noted and new issues given a record for Triage, through the
//! `docket` binary.

mod support;

use docket::forge::{IssueState, Rad};
use docket::ledger::Ledger;
use docket::ledger::git::LedgerGit;
use docket::ledger::records::{
    DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, FollowUp, Invalidation, IssueWrite,
    Outcome, PriorOutcome, RecordStatus, Revisit, RunJournal, Stage, TriageRecord, WriteKind,
};
use docket::run::answers::{self, Decision};
use docket::run::revisit;
use docket::tools::{self as tools, args::ResolveIssue};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use support::{DID, OPERATOR_DID, WEFORGE_RID, World, text};
use time::macros::{date, datetime};
use time::{Date, Duration, OffsetDateTime};

const PATCH: &str = "0e3878c703bde7fe620ec1eed4c75095421d7798";
const COMMIT: &str = "5f1d3a7c9e2b4d6f8a0c1e3b5d7f9a1c3e5b7d9f";

/// A world whose ledger is founded, with the loop's `rad` over its forge.
struct Setup {
    world: World,
    rad: Rad,
    ledger: Ledger,
}

fn setup() -> Setup {
    let world = World::new();
    let config = docket::config::load(&world.config).expect("the world loads");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    let (_, ledger) = LedgerGit::open_or_create(&config, &rad).expect("the ledger is founded");
    Setup { world, rad, ledger }
}

fn day(date: Date) -> String {
    date.format(DATE_FORMAT).expect("a date formats")
}

/// The implementation launches of a routine record the Execute stage carries
/// on, which these tests do not follow: the worker reaches its tool server
/// and crashes, twice, and the issue is escalated.
fn crashing_implementer() -> Value {
    let crash = json!([{"call": "file_triage", "arguments": {}}, {"exit": 1}]);
    json!([crash, crash])
}

impl Setup {
    /// The UTC date the world was made on.
    fn today(&self) -> Date {
        Date::parse(&self.world.today(), DATE_FORMAT).expect("the world's day is a date")
    }

    /// An open issue by the operator; `n` keeps the ids apart.
    fn issue(&self, n: u64) -> String {
        self.world.forge.open_issue(
            WEFORGE_RID,
            OPERATOR_DID,
            &format!("Issue {n}"),
            &format!("The text of issue {n}."),
            1_790_000_000_000 + n,
        )
    }

    fn head(&self, issue: &str) -> String {
        self.rad
            .issue_history(WEFORGE_RID, issue)
            .expect("the history reads")
            .head()
            .to_string()
    }

    /// The record of an issue judged `outcome` against its current history.
    fn judge(&self, issue: &str, outcome: Outcome) -> TriageRecord {
        let record = TriageRecord {
            format_version: FORMAT_VERSION,
            rid: WEFORGE_RID.to_string(),
            issue: issue.to_string(),
            title: "A title".to_string(),
            author: OPERATOR_DID.to_string(),
            judged_at: datetime!(2026-10-20 01:30:00 UTC),
            history_head: self.head(issue),
            outcome: Some(outcome),
            evidence: "read it".to_string(),
            prior: Vec::new(),
            writes: Vec::new(),
            execution: None,
            follow_ups: vec![FollowUp {
                title: "Later".to_string(),
                description: "Something for later.".to_string(),
                opened_as: None,
            }],
            status: RecordStatus::Open,
            standing_listed: None,
        };
        self.ledger
            .write_triage(&record)
            .expect("the record is written");
        record
    }

    /// An escalation standing on `issue`, with the record that raised it.
    fn escalate(&self, issue: &str, id: &str) -> TriageRecord {
        let record = self.judge(
            issue,
            Outcome::Escalate {
                decision: "Whether to do it".to_string(),
                options: vec!["do it".to_string(), "leave it".to_string()],
                escalation: id.to_string(),
            },
        );
        self.ledger
            .write_escalation(&Escalation {
                format_version: FORMAT_VERSION,
                id: id.to_string(),
                rid: WEFORGE_RID.to_string(),
                issue: Some(issue.to_string()),
                raised: date!(2026 - 10 - 20),
                decision: "Whether to do it".to_string(),
                options: vec!["do it".to_string(), "leave it".to_string()],
                evidence: "The issue asks for it.".to_string(),
                patch: None,
                status: EscalationStatus::Standing,
            })
            .expect("the escalation is written");
        record
    }

    fn answer(&self, id: &str, name: &str, text: &str) {
        let directory = self.ledger.root().join("escalations").join(id);
        fs::create_dir_all(&directory).expect("the escalation's directory");
        fs::write(directory.join(name), text).expect("the answer is written");
    }

    fn record(&self, issue: &str) -> TriageRecord {
        self.ledger
            .triage(WEFORGE_RID, issue)
            .expect("the record reads")
            .expect("the record exists")
    }

    /// The record of `issue` as the Reconcile stage of `date` committed it,
    /// before the Execute stage carries a routine record further.
    fn reconciled(&self, issue: &str, date: Date) -> TriageRecord {
        let ledger = self.ledger.root();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(ledger)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .expect("git runs");
            assert!(output.status.success(), "{}", text(&output.stderr));
            text(&output.stdout)
        };
        let subject = format!("Record the reconcile stage of {}", day(date));
        let commit = git(&["log", "--format=%H", "--fixed-strings", "--grep", &subject]);
        let commit = commit.lines().next().expect("the stage was committed");
        let path = self
            .ledger
            .triage_path(WEFORGE_RID, issue)
            .expect("the record has a path");
        let relative = path
            .strip_prefix(ledger)
            .expect("the record is in the ledger");
        let shown = git(&["show", &format!("{commit}:{}", relative.display())]);
        serde_json::from_str(&shown).expect("the record parses")
    }

    fn escalation(&self, id: &str) -> Escalation {
        self.ledger
            .escalation(id)
            .expect("the escalation reads")
            .expect("the escalation exists")
    }

    fn journal(&self, date: Date) -> RunJournal {
        self.ledger
            .journal(date)
            .expect("the journal reads")
            .expect("the journal exists")
    }

    /// `docket run` for `date`, which must finish every stage with nothing
    /// unfinished.
    fn run(&self, date: Date) -> Output {
        let output = self.world.run(&day(date));
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}\n{:?}",
            text(&output.stderr),
            self.ledger
                .journal(date)
                .ok()
                .flatten()
                .map(|j| j.unfinished)
        );
        output
    }

    /// `docket run` for `date` with a triage worker that files nothing, so
    /// the issues Reconcile returned to triage stay as it left them. The run
    /// must leave nothing unfinished but those issues' triage.
    fn run_leaving_untriaged(&self, date: Date) -> Output {
        self.world
            .plan(json!({"triage": [[], []], "implement": crashing_implementer()}));
        let output = self.world.run(&day(date));
        let unfinished = self.journal(date).unfinished;
        assert_eq!(
            output.status.code(),
            Some(1),
            "{}\n{unfinished:?}",
            text(&output.stderr)
        );
        assert!(
            unfinished
                .iter()
                .all(|line| line.starts_with("triage of ") && line.ends_with(" was not filed")),
            "{unfinished:?}"
        );
        output
    }

    /// `docket run` for `date` with `rad` behind the scripted fixture
    /// running `prelude` first.
    fn run_scripted(&self, date: Date, prelude: &str) -> Output {
        let scripted = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
        let config = self.world.config_with(|table| {
            table["harnesses"]["rad_bin"] = scripted.to_str().expect("a UTF-8 path").into();
        });
        self.world
            .docket()
            .env("DOCKET_TEST_RAD", self.world.bin.join("rad"))
            .env("DOCKET_TEST_PRELUDE", prelude)
            .args(["run", "--config"])
            .arg(&config)
            .args(["--date", &day(date)])
            .output()
            .expect("docket runs")
    }

    fn reconcile_notes(&self, date: Date) -> Vec<String> {
        self.journal(date)
            .stages
            .into_iter()
            .find(|stage| stage.stage == Stage::Reconcile)
            .expect("reconcile finished")
            .notes
    }

    fn solve(&self, issue: &str, by: &str) {
        self.world.forge.append_op(
            WEFORGE_RID,
            issue,
            by,
            &[json!({"type": "lifecycle", "state": {"status": "closed", "reason": "solved"}})],
        );
    }

    fn comment(&self, issue: &str, by: &str, body: &str) -> String {
        self.world.forge.append_op(
            WEFORGE_RID,
            issue,
            by,
            &[json!({"type": "comment", "body": body, "replyTo": issue})],
        )
    }

    /// Commits `content` to `path` on the forge's `main` and returns the
    /// commit; with `tag`, tags it too.
    fn commit(&self, path: &str, content: &str, tag: Option<&str>) -> String {
        let scratch = self
            .world
            .root()
            .join(format!("scratch-{}", path.replace('/', "-")));
        let bare = self.world.forge.git_dir(WEFORGE_RID);
        git(
            self.world.root(),
            &[
                "clone",
                "--quiet",
                bare.to_str().expect("a UTF-8 path"),
                scratch.to_str().expect("a UTF-8 path"),
            ],
        );
        let file = scratch.join(path);
        fs::create_dir_all(file.parent().expect("a file has a directory"))
            .expect("the directory is made");
        fs::write(&file, content).expect("the file is written");
        git(&scratch, &["add", "."]);
        git(&scratch, &["commit", "--quiet", "-m", "Change a file"]);
        if let Some(tag) = tag {
            git(&scratch, &["tag", tag]);
            git(&scratch, &["push", "--quiet", "origin", tag]);
        }
        git(&scratch, &["push", "--quiet", "origin", "main"]);
        git(&scratch, &["rev-parse", "HEAD"])
    }

    fn main_head(&self) -> String {
        git(
            &self.world.forge.git_dir(WEFORGE_RID),
            &["rev-parse", "main"],
        )
    }
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.org")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.org")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        text(&output.stderr)
    );
    text(&output.stdout).trim().to_string()
}

fn deferral(revisit: Revisit) -> Outcome {
    Outcome::Defer {
        reason: "It waits.".to_string(),
        revisit,
    }
}

#[test]
fn an_answer_parses_its_decision_and_prose() {
    let deferred =
        answers::parse("decision: defer\nrevisit: after 2026-12-01\n\nThe release comes first.\n")
            .unwrap();
    assert_eq!(
        deferred.decision,
        Decision::Defer(Revisit::After {
            date: date!(2026 - 12 - 01)
        })
    );
    assert_eq!(deferred.text, "The release comes first.");

    let routine =
        answers::parse("decision: routine\n\nThe flag is documented.\nIn the guide.\n").unwrap();
    assert_eq!(routine.decision, Decision::Routine);
    assert_eq!(routine.text, "The flag is documented.\nIn the guide.");

    let routed = answers::parse(&format!(
        "decision: route\ndestination: {WEFORGE_RID}\n\nIt belongs there.\n"
    ))
    .unwrap();
    assert_eq!(
        routed.decision,
        Decision::Route {
            destination: WEFORGE_RID.to_string()
        }
    );

    let closed = answers::parse("decision: close\r\n\r\nOut of scope.\r\n").unwrap();
    assert_eq!(
        closed.decision,
        Decision::Close {
            reason: "Out of scope.".to_string()
        }
    );
    assert_eq!(
        answers::parse("decision: withdraw\n").unwrap().decision,
        Decision::Withdraw
    );

    for (text, revisit) in [
        (
            "issue-solved rad:z1 abc",
            Revisit::IssueSolved {
                rid: "rad:z1".to_string(),
                issue: "abc".to_string(),
            },
        ),
        (
            "patch-merged rad:z1 def",
            Revisit::PatchMerged {
                rid: "rad:z1".to_string(),
                patch: "def".to_string(),
            },
        ),
        (
            "release-at-least rad:z1 1.4.0",
            Revisit::ReleaseAtLeast {
                rid: "rad:z1".to_string(),
                version: "1.4.0".to_string(),
            },
        ),
        (
            "path-changed rad:z1 docs/a.md c0ffee",
            Revisit::PathChanged {
                rid: "rad:z1".to_string(),
                path: "docs/a.md".to_string(),
                since: "c0ffee".to_string(),
            },
        ),
    ] {
        assert_eq!(revisit::parse_condition(text).unwrap(), revisit);
        assert_eq!(revisit::describe(&revisit), text);
    }
}

#[test]
fn an_answer_without_a_decision_line_is_unreadable() {
    assert_eq!(
        answers::parse("revisit: after 2026-12-01\n\nLater.\n").unwrap_err(),
        "no decision line"
    );
    assert_eq!(
        answers::parse("Just do it.\n").unwrap_err(),
        "header line \"Just do it.\" is not `key: value`"
    );
    assert_eq!(answers::parse("").unwrap_err(), "no decision line");
    assert_eq!(
        answers::parse("decision: defer\n\nLater.\n").unwrap_err(),
        "defer needs a revisit line"
    );
    assert_eq!(
        answers::parse("decision: route\n\nThere.\n").unwrap_err(),
        "route needs a destination line"
    );
    assert!(
        answers::parse("decision: defer\nrevisit: someday\n")
            .unwrap_err()
            .contains("someday")
    );
}

#[test]
fn an_answer_with_an_unknown_decision_word_is_unreadable_and_names_it() {
    assert_eq!(
        answers::parse("decision: postpone\n\nNot now.\n").unwrap_err(),
        "decision \"postpone\" is not one of routine, defer, route, close, withdraw"
    );

    // Through a run: the escalation is marked unreadable with the problem, the
    // record is left as it was, and the run finishes.
    let s = setup();
    let issue = s.issue(1);
    let before = s.escalate(&issue, "esc-20261020-1");
    s.answer(
        "esc-20261020-1",
        "answer-1.md",
        "decision: postpone\n\nNot now.\n",
    );
    let today = s.today();
    s.run(today);
    assert_eq!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Unreadable {
            file: "answer-1.md".to_string(),
            problem: "decision \"postpone\" is not one of routine, defer, route, close, withdraw"
                .to_string(),
        }
    );
    assert_eq!(s.record(&issue), before);
    let notes = s.reconcile_notes(today).join("\n");
    assert!(notes.contains("answer-1.md"), "{notes}");

    // A readable answer written beside it later is applied.
    s.answer(
        "esc-20261020-1",
        "answer-2.md",
        "decision: routine\n\nThe guide documents the flag.\n",
    );
    s.world.plan(json!({"implement": crashing_implementer()}));
    s.run(today + Duration::days(1));
    assert!(matches!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Answered { ref file, .. } if file == "answer-2.md"
    ));
}

#[test]
fn a_routine_answer_makes_the_issue_routine_and_marks_the_escalation_answered() {
    let s = setup();
    let issue = s.issue(1);
    let before = s.escalate(&issue, "esc-20261020-1");
    // The operator's comment came after the triage; the answer stands over it.
    s.comment(&issue, OPERATOR_DID, "See the escalation.");
    // The first file is unreadable; the first readable one is applied.
    s.answer("esc-20261020-1", "answer-a.md", "Sounds fine.\n");
    s.answer(
        "esc-20261020-1",
        "answer-b.md",
        "decision: routine\n\nThe guide documents the flag.\n",
    );
    s.answer("esc-20261020-1", "answer-c.md", "decision: close\n\nNo.\n");
    s.world.plan(json!({"implement": crashing_implementer()}));
    let today = s.today();

    s.run(today);

    let record = s.reconciled(&issue, today);
    assert_eq!(
        record.outcome,
        Some(Outcome::Routine {
            acceptance: "The guide documents the flag.".to_string()
        })
    );
    assert_eq!(record.status, RecordStatus::Open);
    assert_eq!(
        record.prior,
        vec![PriorOutcome {
            judged_at: before.judged_at,
            outcome: before.outcome.clone().unwrap(),
            invalidated_by: Invalidation::Answer {
                escalation: "esc-20261020-1".to_string()
            },
        }]
    );
    assert_eq!(record.history_head, s.head(&issue));
    assert_eq!(record.follow_ups, before.follow_ups);
    assert_eq!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Answered {
            file: "answer-b.md".to_string(),
            applied: OffsetDateTime::now_utc().date(),
        }
    );
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Open
    );
}

#[test]
fn an_answer_to_an_answered_escalation_is_ignored() {
    let s = setup();
    let issue = s.issue(1);
    let record = s.judge(
        &issue,
        Outcome::Routine {
            acceptance: "Done when documented.".to_string(),
        },
    );
    let answered = Escalation {
        format_version: FORMAT_VERSION,
        id: "esc-20261020-1".to_string(),
        rid: WEFORGE_RID.to_string(),
        issue: Some(issue.clone()),
        raised: date!(2026 - 10 - 20),
        decision: "Whether to do it".to_string(),
        options: Vec::new(),
        evidence: "It asks.".to_string(),
        patch: None,
        status: EscalationStatus::Answered {
            file: "answer-1.md".to_string(),
            applied: date!(2026 - 10 - 21),
        },
    };
    s.ledger.write_escalation(&answered).unwrap();
    s.answer(
        "esc-20261020-1",
        "answer-1.md",
        "decision: routine\n\nDone when documented.\n",
    );
    s.answer(
        "esc-20261020-1",
        "answer-2.md",
        "decision: close\n\nOn second thought, no.\n",
    );
    s.world.plan(json!({"implement": crashing_implementer()}));

    let today = s.today();
    s.run(today);

    assert_eq!(s.escalation("esc-20261020-1"), answered);
    assert_eq!(s.reconciled(&issue, today), record);
    assert!(
        s.ledger
            .root()
            .join("escalations/esc-20261020-1/answer-2.md")
            .is_file()
    );
    // The close is not applied: nothing comments on the issue or changes
    // its state.
    assert!(
        !s.world
            .rad_calls()
            .iter()
            .any(|call| call[0] == "issue" && (call[1] == "comment" || call[1] == "state")),
        "{:?}",
        s.world.rad_calls()
    );
}

#[test]
fn an_answer_under_an_unknown_identifier_is_listed_for_the_briefing() {
    let s = setup();
    s.answer("esc-20990101-7", "answer-1.md", "decision: withdraw\n");
    let today = s.today();

    s.run(today);

    assert_eq!(s.journal(today).unknown_answers, ["esc-20990101-7"]);
    assert!(
        s.reconcile_notes(today)
            .iter()
            .any(|note| note.contains("esc-20990101-7")),
        "{:?}",
        s.reconcile_notes(today)
    );
}

#[test]
fn an_operation_by_another_identity_invalidates_the_triage() {
    let s = setup();
    let changed = s.issue(1);
    let unchanged = s.issue(2);
    let fresh = s.issue(3);
    let routine = Outcome::Routine {
        acceptance: "Done when documented.".to_string(),
    };
    let mut before = s.judge(&changed, routine.clone());
    before.writes.push(IssueWrite {
        kind: WriteKind::Clarified,
        at: datetime!(2026-10-20 02:00:00 UTC),
        history_head_after: before.history_head.clone(),
    });
    s.ledger.write_triage(&before).unwrap();
    let kept = s.judge(&unchanged, routine.clone());
    let op = s.comment(&changed, OPERATOR_DID, "It also needs an example.");
    let today = s.today();

    s.run_leaving_untriaged(today);

    let record = s.record(&changed);
    assert_eq!(record.status, RecordStatus::Untriaged);
    assert_eq!(record.outcome, None);
    assert_eq!(
        record.prior,
        vec![PriorOutcome {
            judged_at: before.judged_at,
            outcome: routine,
            invalidated_by: Invalidation::OtherIdentity { op },
        }]
    );
    assert_eq!(record.writes, before.writes);
    assert_eq!(record.follow_ups, before.follow_ups);
    assert_eq!(s.reconciled(&unchanged, today), kept);

    // An open issue with no record gets one for Triage.
    let stub = s.record(&fresh);
    assert_eq!(stub.status, RecordStatus::Untriaged);
    assert_eq!(stub.outcome, None);
    assert_eq!(stub.title, "Issue 3");
    assert_eq!(stub.author, OPERATOR_DID);
    assert_eq!(stub.history_head, s.head(&fresh));
    assert!(stub.prior.is_empty() && stub.writes.is_empty());
}

#[test]
fn the_loops_own_closing_write_does_not_invalidate_the_record() {
    let s = setup();
    let resolved = s.issue(1);
    let commented = s.issue(2);
    s.judge(
        &resolved,
        Outcome::Routine {
            acceptance: "Done when documented.".to_string(),
        },
    );
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    tools::resolve_issue(
        &s.ledger,
        &s.rad,
        DID,
        WEFORGE_RID,
        &ResolveIssue {
            issue: resolved.clone(),
            patch: PATCH.to_string(),
            commit: COMMIT.to_string(),
        },
        now,
    )
    .unwrap();
    let after_resolve = s.record(&resolved);
    assert_eq!(after_resolve.history_head, s.head(&resolved));
    // An open issue whose recorded head is followed only by the loop's own
    // operation, as when the head after a write could not be read again.
    let mut kept = s.judge(
        &commented,
        Outcome::Clarify {
            question: "Which flag?".to_string(),
        },
    );
    kept.writes.push(IssueWrite {
        kind: WriteKind::Clarified,
        at: datetime!(2026-10-20 02:00:00 UTC),
        history_head_after: kept.history_head.clone(),
    });
    s.ledger.write_triage(&kept).unwrap();
    s.comment(&commented, DID, "Which flag?");

    s.run(s.today());

    let record = s.record(&resolved);
    assert_eq!(record.status, RecordStatus::Resolved);
    assert!(record.prior.is_empty());
    assert_eq!(record, after_resolve);
    assert_eq!(s.record(&commented), kept);
}

#[test]
fn a_solved_issue_is_marked_solved_by_others() {
    let s = setup();
    let solved = s.issue(1);
    let closed_by_loop = s.issue(2);
    let mut before = s.judge(
        &solved,
        Outcome::Routine {
            acceptance: "Done when documented.".to_string(),
        },
    );
    s.solve(&solved, OPERATOR_DID);
    let mut closed = s.judge(
        &closed_by_loop,
        Outcome::Clarify {
            question: "Which?".to_string(),
        },
    );
    closed.status = RecordStatus::Closed;
    s.ledger.write_triage(&closed).unwrap();
    s.solve(&closed_by_loop, DID);

    s.run(s.today());

    before.status = RecordStatus::SolvedByOthers;
    assert_eq!(s.record(&solved), before);
    assert_eq!(s.record(&closed_by_loop), closed);
}

/// Each revisit condition twice, once with the fact that meets it made on
/// the forge and once without, with whether it is met on `today`.
fn revisit_cases(s: &Setup, today: Date) -> Vec<(Revisit, bool)> {
    let base = s.main_head();
    let changed = s.commit("docs/a.md", "A new page.\n", Some("weforge-v1.4.0"));
    let awaited_solved = s.issue(100);
    let awaited_open = s.issue(101);
    s.solve(&awaited_solved, OPERATOR_DID);
    let merged = s.world.forge.open_patch(
        WEFORGE_RID,
        OPERATOR_DID,
        "Merged",
        &base,
        &changed,
        "It merged.",
    );
    let unmerged = s.world.forge.open_patch(
        WEFORGE_RID,
        OPERATOR_DID,
        "Open",
        &base,
        "1234567890123456789012345678901234567890",
        "It waits.",
    );
    let rid = || WEFORGE_RID.to_string();
    vec![
        (Revisit::After { date: today }, true),
        (
            Revisit::After {
                date: today + Duration::days(30),
            },
            false,
        ),
        (
            Revisit::IssueSolved {
                rid: rid(),
                issue: awaited_solved,
            },
            true,
        ),
        (
            Revisit::IssueSolved {
                rid: rid(),
                issue: awaited_open,
            },
            false,
        ),
        (
            Revisit::PatchMerged {
                rid: rid(),
                patch: merged,
            },
            true,
        ),
        (
            Revisit::PatchMerged {
                rid: rid(),
                patch: unmerged,
            },
            false,
        ),
        (
            Revisit::ReleaseAtLeast {
                rid: rid(),
                version: "1.3.9".to_string(),
            },
            true,
        ),
        (
            Revisit::ReleaseAtLeast {
                rid: rid(),
                version: "1.10.0".to_string(),
            },
            false,
        ),
        (
            Revisit::PathChanged {
                rid: rid(),
                path: "docs/a.md".to_string(),
                since: base.clone(),
            },
            true,
        ),
        (
            Revisit::PathChanged {
                rid: rid(),
                path: "README.md".to_string(),
                since: base,
            },
            false,
        ),
    ]
}

#[test]
fn each_revisit_condition_is_met_only_by_its_fact() {
    let s = setup();
    let today = s.today();
    let cases = revisit_cases(&s, today);
    let mut issues = Vec::new();
    for (n, (revisit, _)) in cases.iter().enumerate() {
        let issue = s.issue(u64::try_from(n).unwrap());
        s.judge(&issue, deferral(revisit.clone()));
        issues.push(issue);
    }

    s.run_leaving_untriaged(today);

    for ((revisit, met), issue) in cases.iter().zip(&issues) {
        let record = s.record(issue);
        let status = if *met {
            RecordStatus::Untriaged
        } else {
            RecordStatus::Open
        };
        assert_eq!(record.status, status, "{}", revisit::describe(revisit));
    }
    let due = s.journal(today).due_deferrals;
    assert_eq!(due.len(), 5, "{due:?}");
}

#[test]
fn a_met_deferral_returns_the_issue_to_triage_with_its_record_as_prior() {
    let s = setup();
    let today = s.today();
    let issue = s.issue(1);
    let revisit = Revisit::After { date: today };
    let mut before = s.judge(&issue, deferral(revisit.clone()));
    before.writes.push(IssueWrite {
        kind: WriteKind::Clarified,
        at: datetime!(2026-10-20 02:00:00 UTC),
        history_head_after: before.history_head.clone(),
    });
    s.ledger.write_triage(&before).unwrap();

    s.run_leaving_untriaged(today);

    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Untriaged);
    assert_eq!(record.outcome, None);
    assert_eq!(
        record.prior,
        vec![PriorOutcome {
            judged_at: before.judged_at,
            outcome: deferral(revisit),
            invalidated_by: Invalidation::RevisitMet,
        }]
    );
    assert_eq!(record.writes, before.writes);
    assert_eq!(record.follow_ups, before.follow_ups);
    let due = s.journal(today).due_deferrals;
    assert_eq!(due.len(), 1);
    assert!(due[0].contains(&issue[..7]), "{due:?}");
    assert!(due[0].contains(&format!("after {}", day(today))), "{due:?}");
    let briefing =
        fs::read_to_string(s.ledger.root().join(format!("briefings/{}.md", day(today)))).unwrap();
    assert!(briefing.contains(&due[0]), "{briefing}");
}

#[test]
fn an_unmet_deferral_is_not_read_or_mentioned() {
    let s = setup();
    let today = s.today();
    let issue = s.issue(1);
    let before = s.judge(
        &issue,
        deferral(Revisit::After {
            date: today + Duration::days(30),
        }),
    );
    // Even another identity's comment does not bring it back before its
    // condition holds.
    s.comment(&issue, OPERATOR_DID, "Any news?");
    let setup_calls = s.world.rad_calls().len();

    s.run(today);

    assert_eq!(s.record(&issue), before);
    let touching: Vec<Vec<String>> = s.world.rad_calls()[setup_calls..]
        .iter()
        .filter(|call| call.contains(&issue))
        .cloned()
        .collect();
    // Sync's listing reads each issue once to see whether it is open; nothing
    // else reads this one.
    assert_eq!(touching.len(), 1, "{touching:?}");
    assert_eq!(touching[0][..2], ["cob", "show"]);
    assert!(s.journal(today).due_deferrals.is_empty());
    let notes = s.reconcile_notes(today).join("\n");
    assert!(!notes.contains(&issue[..7]), "{notes}");
    let briefing =
        fs::read_to_string(s.ledger.root().join(format!("briefings/{}.md", day(today)))).unwrap();
    assert!(!briefing.contains(&issue[..7]), "{briefing}");
}

#[test]
fn a_close_answer_comments_the_reason_and_closes_the_issue_once() {
    let s = setup();
    let issue = s.issue(1);
    s.escalate(&issue, "esc-20261020-1");
    s.answer(
        "esc-20261020-1",
        "answer-1.md",
        "decision: close\n\nWeForge does not take this on.\n",
    );
    let today = s.today();

    // The state change fails: the comment is made, nothing is recorded and
    // the escalation stands.
    let failed = s.run_scripted(
        today,
        "case \"$1 $2\" in \"issue state\") echo \"✗ Error: refused for the test\"; exit 1;; esac",
    );
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed.stderr));
    assert_eq!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Standing
    );
    assert!(s.record(&issue).writes.is_empty());
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(unfinished.contains("refused for the test"), "{unfinished}");

    // The next run makes only the half the forge does not show.
    let next = today + Duration::days(1);
    s.run(next);
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.state, IssueState::Closed);
    let comments: Vec<_> = shown
        .comments
        .iter()
        .filter(|comment| comment.author == DID)
        .collect();
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert_eq!(comments[0].body, "WeForge does not take this on.");
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Closed);
    assert_eq!(record.outcome, None);
    assert_eq!(record.writes.len(), 1);
    assert_eq!(
        record.writes[0].kind,
        WriteKind::Closed {
            escalation: "esc-20261020-1".to_string()
        }
    );
    assert_eq!(record.writes[0].history_head_after, s.head(&issue));
    assert_eq!(record.history_head, s.head(&issue));
    assert!(matches!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Answered { .. }
    ));
}

#[test]
fn a_change_to_an_escalated_issue_leaves_its_standing_escalation_alone() {
    let s = setup();
    let standing = s.issue(1);
    let unreadable = s.issue(2);
    let kept = s.escalate(&standing, "esc-20261020-1");
    let kept_unreadable = s.escalate(&unreadable, "esc-20261020-2");
    let mut escalation = s.escalation("esc-20261020-2");
    escalation.status = EscalationStatus::Unreadable {
        file: "answer-1.md".to_string(),
        problem: "no decision line".to_string(),
    };
    s.ledger.write_escalation(&escalation).unwrap();
    // The operator replies on the issues rather than in the ledger.
    s.comment(&standing, OPERATOR_DID, "I will answer in the ledger.");
    s.comment(&unreadable, OPERATOR_DID, "Still thinking.");
    let today = s.today();

    s.run(today);

    assert_eq!(s.record(&standing), kept);
    assert_eq!(s.record(&unreadable), kept_unreadable);
    assert_eq!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Standing
    );
    assert_eq!(s.escalation("esc-20261020-2"), escalation);
}

#[test]
fn a_close_answer_to_an_issue_no_longer_open_writes_nothing_to_it() {
    let s = setup();
    let solved = s.issue(1);
    let closed = s.issue(2);
    s.escalate(&solved, "esc-20261020-1");
    s.escalate(&closed, "esc-20261020-2");
    s.solve(&solved, OPERATOR_DID);
    s.world.forge.append_op(
        WEFORGE_RID,
        &closed,
        OPERATOR_DID,
        &[json!({"type": "lifecycle", "state": {"status": "closed", "reason": "other"}})],
    );
    for id in ["esc-20261020-1", "esc-20261020-2"] {
        s.answer(id, "answer-1.md", "decision: close\n\nNot ours to do.\n");
    }

    s.run(s.today());

    assert!(
        !s.world.rad_calls().iter().any(|call| call[0] == "issue"),
        "{:?}",
        s.world.rad_calls()
    );
    for (issue, state, status) in [
        (&solved, IssueState::Solved, RecordStatus::SolvedByOthers),
        (&closed, IssueState::Closed, RecordStatus::Closed),
    ] {
        let shown = s.rad.issue(WEFORGE_RID, issue).unwrap();
        assert_eq!(shown.state, state);
        assert!(shown.comments.is_empty(), "{:?}", shown.comments);
        let record = s.record(issue);
        assert_eq!(record.status, status);
        assert!(record.writes.is_empty());
        assert_eq!(record.outcome, None);
        assert_eq!(record.prior.len(), 1);
    }
    for id in ["esc-20261020-1", "esc-20261020-2"] {
        assert!(matches!(
            s.escalation(id).status,
            EscalationStatus::Answered { .. }
        ));
    }
}

#[test]
fn a_routine_answer_to_a_patch_escalation_is_unreadable() {
    let s = setup();
    let issue = s.issue(1);
    let before = s.escalate(&issue, "esc-20261020-1");
    let mut escalation = s.escalation("esc-20261020-1");
    escalation.patch = Some(PATCH.to_string());
    s.ledger.write_escalation(&escalation).unwrap();
    s.answer(
        "esc-20261020-1",
        "answer-1.md",
        "decision: routine\n\nThe change is fine.\n",
    );

    s.run(s.today());

    assert_eq!(
        s.escalation("esc-20261020-1").status,
        EscalationStatus::Unreadable {
            file: "answer-1.md".to_string(),
            problem: format!(
                "a routine answer cannot apply to an escalation about patch {PATCH}: the works \
                 never merges a patch it escalated. Merge it yourself and answer close, or \
                 answer defer, route or withdraw."
            ),
        }
    );
    assert_eq!(s.record(&issue), before);
}

#[test]
fn release_deferrals_on_a_clone_without_tags_are_noticed_once() {
    let s = setup();
    let today = s.today();
    let release = |version: &str| {
        deferral(Revisit::ReleaseAtLeast {
            rid: WEFORGE_RID.to_string(),
            version: version.to_string(),
        })
    };
    let first = s.issue(1);
    let second = s.issue(2);
    s.judge(&first, release("1.0.0"));
    s.judge(&second, release("2.0.0"));

    s.run(today);

    assert_eq!(
        s.journal(today).notices,
        [
            "the works' clone of weforge holds no tags on its target branch, so no release-at-least \
          deferral on it can come due; fetch its tags into the clone"
        ]
    );
    assert_eq!(s.record(&first).status, RecordStatus::Open);
    assert_eq!(s.record(&second).status, RecordStatus::Open);
}

#[test]
fn an_issue_labelled_sub_issue_gets_no_record_and_is_noted() {
    let s = setup();
    let issue = s.issue(1);
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    let today = s.today();
    // A misplaced record must not disappear behind a failed triage launch.
    s.world.plan(json!({"triage": [[], []]}));
    let output = s.world.run(&day(today));
    assert!(s.ledger.triage(WEFORGE_RID, &issue).unwrap().is_none());
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let journal = s.journal(today);
    let sync = journal
        .stages
        .iter()
        .find(|stage| stage.stage == Stage::Sync)
        .unwrap();
    assert!(sync.notes.contains(&format!("weforge: sub-issues {issue}")));
    assert_eq!(
        docket::run::sync::noted_open_issues(&journal, "weforge"),
        Some(vec![issue])
    );
}

#[test]
fn an_issue_whose_sub_issue_label_was_removed_gets_a_record_on_the_next_run() {
    let s = setup();
    let issue = s.issue(1);
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    let today = s.today();
    s.world.plan(json!({"triage": [[], []]}));
    let output = s.world.run(&day(today));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(s.ledger.triage(WEFORGE_RID, &issue).unwrap().is_none());
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": []})],
    );
    let tomorrow = today + Duration::days(1);
    s.run_leaving_untriaged(tomorrow);
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Untriaged);
    assert_eq!(record.outcome, None);
    assert_eq!(record.history_head, s.head(&issue));
    let journal = s.journal(tomorrow);
    let sync = journal
        .stages
        .iter()
        .find(|stage| stage.stage == Stage::Sync)
        .unwrap();
    assert!(sync.notes.contains(&"weforge: no sub-issues".to_string()));
}
