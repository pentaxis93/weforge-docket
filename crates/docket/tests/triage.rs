//! The Triage stage: the triage worker launched over every issue awaiting
//! triage with each issue staged as a file, one repair launch for issues it
//! left unfiled, and the route and clarify writes the works makes from what
//! it filed, through the `docket` binary.

mod support;

use docket::forge::{IssueState, Rad};
use docket::ledger::Ledger;
use docket::ledger::git::LedgerGit;
use docket::ledger::records::{
    DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, Invalidation, IssueWrite, Outcome,
    PriorOutcome, RecordStatus, RunJournal, Stage, TriageRecord, WriteKind,
};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::Output;
use support::{DID, OPERATOR_DID, WEFORGE_RID, World, text};
use time::macros::datetime;
use time::{Date, Duration};

/// A repository on the forge that the loop does not serve.
const OTHER_RID: &str = "rad:z3xKqvJ6m8hJ1bF4cQd2nW7yTgR5";
/// An identity that is neither the loop, the operator nor a delegate.
const OUTSIDE_DID: &str = "did:key:z6MkOutsideFixtureIdentity";
/// A delegate of the served repository other than the loop.
const DELEGATE_DID: &str = "did:key:z6MkDelegateFixtureIdentity";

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

/// A launch that files `outcome` for `issue`.
fn file(issue: &str, outcome: &Value) -> Value {
    json!({
        "call": "file_triage",
        "arguments": {"issue": issue, "outcome": outcome, "evidence": "Read the issue and the repository."}
    })
}

impl Setup {
    fn today(&self) -> Date {
        Date::parse(&self.world.today(), DATE_FORMAT).expect("the world's day is a date")
    }

    /// An open issue by `author`; `n` keeps the ids apart.
    fn issue_by(&self, author: &str, n: u64) -> String {
        self.world.forge.open_issue(
            WEFORGE_RID,
            author,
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

    fn record(&self, issue: &str) -> TriageRecord {
        self.ledger
            .triage(WEFORGE_RID, issue)
            .expect("the record reads")
            .expect("the record exists")
    }

    /// An untriaged record of `issue` as Reconcile leaves one.
    fn stub(&self, issue: &str) -> TriageRecord {
        let shown = self.rad.issue(WEFORGE_RID, issue).expect("the issue reads");
        TriageRecord {
            format_version: FORMAT_VERSION,
            rid: WEFORGE_RID.to_string(),
            issue: issue.to_string(),
            title: shown.title,
            author: shown.author,
            judged_at: datetime!(2026-10-20 01:30:00 UTC),
            history_head: self.head(issue),
            outcome: None,
            evidence: String::new(),
            prior: Vec::new(),
            writes: Vec::new(),
            execution: None,
            follow_ups: Vec::new(),
            status: RecordStatus::Untriaged,
            standing_listed: None,
        }
    }

    fn journal(&self, date: Date) -> RunJournal {
        self.ledger
            .journal(date)
            .expect("the journal reads")
            .expect("the journal exists")
    }

    fn triage_notes(&self, date: Date) -> Vec<String> {
        self.journal(date)
            .stages
            .into_iter()
            .find(|stage| stage.stage == Stage::Triage)
            .expect("triage finished")
            .notes
    }

    /// `docket run` for `date`, which must exit with `code`.
    fn run(&self, date: Date, code: i32) -> Output {
        let output = self.world.run(&day(date));
        assert_eq!(
            output.status.code(),
            Some(code),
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

    /// `docket run` for `date` with `rad` behind the scripted fixture
    /// running `prelude` first.
    fn run_scripted(&self, date: Date, prelude: &str) -> Output {
        let scripted =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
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

    /// Each launch of the fake harnesses so far, in order.
    fn launches(&self) -> Vec<Value> {
        self.lines("journal.jsonl")
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.world.state.join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a journal line is JSON"))
            .collect()
    }

    /// The tool calls so far, each of which must have been accepted.
    fn accepted_calls(&self) -> Vec<Value> {
        let calls = self.lines("tool-calls.jsonl");
        for call in &calls {
            assert_eq!(call["is_error"], false, "{call}");
        }
        calls
    }

    fn session(&self, date: Date) -> PathBuf {
        self.world
            .work
            .join("runs")
            .join(day(date))
            .join("triage")
            .join("weforge")
    }

    fn worktree(&self, date: Date) -> PathBuf {
        self.world
            .work
            .join("worktrees")
            .join("weforge")
            .join(format!("triage-{}", day(date)))
    }

    fn defer(&self) -> Value {
        json!({
            "kind": "defer",
            "reason": "It waits on the release.",
            "revisit": {"type": "after", "date": day(self.today() + Duration::days(30))}
        })
    }

    fn other_repository(&self) {
        self.world
            .forge
            .create_repository(OTHER_RID, "weforge-other", &[DID])
            .expect("the other repository is created");
    }
}

#[test]
fn the_triage_worker_receives_every_untriaged_issue_as_a_file() {
    let s = setup();
    let first = s.issue_by(OPERATOR_DID, 1);
    let second = s.issue_by(OPERATOR_DID, 2);
    s.world
        .plan(json!({"triage": [[file(&first, &s.defer()), file(&second, &s.defer())]]}));
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    let session = s.session(today);
    let launches = s.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    let prompt = launches[0]["prompt"].as_str().expect("a prompt");
    for issue in [&first, &second] {
        let staged = session.join("issues").join(format!("{issue}.md"));
        let rendered = fs::read_to_string(&staged).expect("the issue is staged");
        assert!(rendered.contains("The text of issue"), "{rendered}");
        assert!(prompt.contains(&staged.display().to_string()), "{prompt}");
        assert_eq!(
            fs::read_to_string(session.join("issues").join(format!("{issue}.head")))
                .expect("the head is staged")
                .trim(),
            s.head(issue)
        );
        let record = s.record(issue);
        assert_eq!(record.status, RecordStatus::Open);
        assert!(matches!(record.outcome, Some(Outcome::Defer { .. })));
    }
    let tools: Value =
        serde_json::from_str(&fs::read_to_string(session.join("tools.json")).unwrap()).unwrap();
    let mut scope: Vec<&str> = tools["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    scope.sort_unstable();
    let mut expected = vec![first.as_str(), second.as_str()];
    expected.sort_unstable();
    assert_eq!(scope, expected);
    assert_eq!(tools["tools"], json!(["file_triage", "file_escalation"]));
    assert!(prompt.contains("- role: triage\n"), "{prompt}");
    assert!(
        prompt.contains(&format!("- session: {}\n", session.display())),
        "{prompt}"
    );
    let worktree = s.worktree(today);
    assert!(
        prompt.contains(&format!(
            "- repository: weforge ({WEFORGE_RID}) at {}\n",
            worktree.display()
        )),
        "{prompt}"
    );
    // The worker ran in a worktree of the clone at the target, removed after
    // the stage.
    assert_eq!(launches[0]["cwd"], worktree.display().to_string());
    assert!(!worktree.exists());
    let journal = s.journal(today);
    assert_eq!(journal.launches.len(), 1);
    assert_eq!(journal.launches[0].role, "triage");
    assert!(journal.unfinished.is_empty(), "{:?}", journal.unfinished);
}

#[test]
fn an_unfiled_issue_triggers_one_repair_launch_then_is_listed_unfinished() {
    let s = setup();
    let filed = s.issue_by(OPERATOR_DID, 1);
    let unfiled = s.issue_by(OPERATOR_DID, 2);
    s.world
        .plan(json!({"triage": [[], [file(&filed, &s.defer())]]}));
    let today = s.today();

    s.run(today, 1);

    s.accepted_calls();
    let launches = s.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    let first = launches[0]["prompt"].as_str().unwrap();
    let repair = launches[1]["prompt"].as_str().unwrap();
    assert!(repair.starts_with(first), "{repair}");
    let added = &repair[first.len()..];
    assert!(
        added.contains(&filed) && added.contains(&unfiled),
        "{added}"
    );
    assert!(matches!(
        s.record(&filed).outcome,
        Some(Outcome::Defer { .. })
    ));
    assert_eq!(s.record(&unfiled).status, RecordStatus::Untriaged);
    let unfinished = s.journal(today).unfinished;
    assert_eq!(
        unfinished,
        [format!("triage of {unfiled} was not filed")],
        "{unfinished:?}"
    );
    assert_eq!(s.journal(today).launches.len(), 2);
}

#[test]
fn a_route_to_a_repository_opens_the_issue_there_and_closes_this_one() {
    let s = setup();
    s.other_repository();
    let issue = s.issue_by(OPERATOR_DID, 1);
    s.world.plan(json!({"triage": [[file(&issue, &json!({
        "kind": "route",
        "destination": OTHER_RID,
        "title": "Accept the new flag",
        "description": "The flag weforge passes must be accepted here."
    }))]]}));
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    let opened = s.rad.issue_ids(OTHER_RID).unwrap();
    assert_eq!(opened.len(), 1, "{opened:?}");
    let new_issue = s.rad.issue(OTHER_RID, &opened[0]).unwrap();
    assert_eq!(new_issue.title, "Accept the new flag");
    assert_eq!(new_issue.author, DID);
    assert!(
        new_issue
            .body
            .starts_with("The flag weforge passes must be accepted here."),
        "{}",
        new_issue.body
    );
    assert!(
        new_issue.body.contains(&issue) && new_issue.body.contains(WEFORGE_RID),
        "{}",
        new_issue.body
    );
    let source = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(source.state, IssueState::Closed);
    assert_eq!(source.comments.len(), 1, "{:?}", source.comments);
    assert_eq!(source.comments[0].author, DID);
    assert!(
        source.comments[0].body.contains(&opened[0]),
        "{}",
        source.comments[0].body
    );
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Closed);
    assert_eq!(record.writes.len(), 1);
    assert_eq!(
        record.writes[0].kind,
        WriteKind::Routed {
            new_issue: opened[0].clone(),
            destination: OTHER_RID.to_string(),
        }
    );
    assert_eq!(record.writes[0].history_head_after, s.head(&issue));
    assert_eq!(record.history_head, s.head(&issue));

    // The next run leaves the closed issue and its record alone.
    s.run(today + Duration::days(1), 0);
    assert_eq!(s.rad.issue_ids(OTHER_RID).unwrap().len(), 1);
    assert_eq!(s.record(&issue), record);
}

#[test]
fn a_route_to_a_loop_opens_nothing_and_is_listed_unfinished() {
    let s = setup();
    let issue = s.issue_by(OPERATOR_DID, 1);
    s.world.plan(json!({"triage": [[file(&issue, &json!({
        "kind": "route",
        "destination": "loop:dependencies",
        "title": "Upgrade the parser",
        "description": "The parser has a newer release."
    }))]]}));
    let today = s.today();

    s.run(today, 1);

    s.accepted_calls();
    assert!(
        !s.world.rad_calls().iter().any(|call| call[0] == "issue"),
        "{:?}",
        s.world.rad_calls()
    );
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Open);
    assert!(record.writes.is_empty());
    assert!(matches!(record.outcome, Some(Outcome::Route { .. })));
    let unfinished = s.journal(today).unfinished;
    assert_eq!(unfinished.len(), 1, "{unfinished:?}");
    assert!(
        unfinished[0].contains(&issue[..7])
            && unfinished[0].ends_with("route to loop:dependencies has no destination repository"),
        "{unfinished:?}"
    );
}

#[test]
fn a_clarify_for_an_outside_author_writes_one_question() {
    let s = setup();
    let issue = s.issue_by(OUTSIDE_DID, 1);
    let question = "Which of the two output formats do you want?";
    s.world.plan(
        json!({"triage": [[file(&issue, &json!({"kind": "clarify", "question": question}))]]}),
    );
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.state, IssueState::Open);
    assert_eq!(shown.comments.len(), 1, "{:?}", shown.comments);
    assert_eq!(shown.comments[0].author, DID);
    assert_eq!(shown.comments[0].body, question);
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Open);
    assert_eq!(
        record.outcome,
        Some(Outcome::Clarify {
            question: question.to_string()
        })
    );
    assert_eq!(record.writes.len(), 1);
    assert_eq!(record.writes[0].kind, WriteKind::Clarified);
    assert_eq!(record.history_head, s.head(&issue));
    assert!(s.ledger.escalations().unwrap().is_empty());

    // Until the author answers, the next run asks nothing more.
    s.run(today + Duration::days(1), 0);
    assert_eq!(s.rad.issue(WEFORGE_RID, &issue).unwrap().comments.len(), 1);
    assert_eq!(s.record(&issue), record);
}

#[test]
fn a_clarify_whose_comment_failed_is_asked_on_the_next_run() {
    let s = setup();
    let issue = s.issue_by(OUTSIDE_DID, 1);
    let question = "Which of the two output formats do you want?";
    s.world.plan(
        json!({"triage": [[file(&issue, &json!({"kind": "clarify", "question": question}))]]}),
    );
    let today = s.today();

    // The forge refuses the comment: nothing is recorded, and the run lists
    // the question as not asked.
    let failed = s.run_scripted(
        today,
        "case \"$1 $2\" in \"issue comment\") echo \"✗ Error: refused for the test\"; exit 1;; esac",
    );
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed.stderr));
    assert!(
        s.rad
            .issue(WEFORGE_RID, &issue)
            .unwrap()
            .comments
            .is_empty()
    );
    assert!(s.record(&issue).writes.is_empty());
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains("the question was not asked")
            && unfinished.contains("refused for the test"),
        "{unfinished}"
    );

    // The next run asks it, once.
    s.run(today + Duration::days(1), 0);
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.comments.len(), 1, "{:?}", shown.comments);
    assert_eq!(shown.comments[0].body, question);
    let record = s.record(&issue);
    assert_eq!(record.writes.len(), 1);
    assert_eq!(record.writes[0].kind, WriteKind::Clarified);
    s.run(today + Duration::days(2), 0);
    assert_eq!(s.rad.issue(WEFORGE_RID, &issue).unwrap().comments.len(), 1);
}

#[test]
fn a_clarify_for_a_weforge_identity_becomes_an_escalation_and_writes_nothing() {
    let s = setup();
    s.world
        .forge
        .add_delegate(WEFORGE_RID, DELEGATE_DID)
        .expect("the delegate is added");
    let by_operator = s.issue_by(OPERATOR_DID, 1);
    let by_delegate = s.issue_by(DELEGATE_DID, 2);
    let by_loop = s.issue_by(DID, 3);
    let question = |n: u32| format!("Which of the two readings of issue {n} is meant?");
    s.world.plan(json!({"triage": [[
        file(&by_operator, &json!({"kind": "clarify", "question": question(1)})),
        file(&by_delegate, &json!({"kind": "clarify", "question": question(2)})),
        file(&by_loop, &json!({"kind": "clarify", "question": question(3)})),
    ]]}));
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    assert!(
        !s.world.rad_calls().iter().any(|call| call[0] == "issue"),
        "{:?}",
        s.world.rad_calls()
    );
    let escalations = s.ledger.escalations().unwrap();
    assert_eq!(escalations.len(), 3, "{escalations:?}");
    for (n, issue) in [(1, &by_operator), (2, &by_delegate), (3, &by_loop)] {
        let shown = s.rad.issue(WEFORGE_RID, issue).unwrap();
        assert!(shown.comments.is_empty(), "{:?}", shown.comments);
        assert_eq!(shown.state, IssueState::Open);
        let record = s.record(issue);
        assert!(record.writes.is_empty());
        assert_eq!(record.status, RecordStatus::Open);
        let Some(Outcome::Escalate {
            decision,
            options,
            escalation,
        }) = record.outcome
        else {
            panic!("{:?}", record.outcome);
        };
        assert_eq!(decision, question(n));
        assert!(options.is_empty());
        let raised = s.ledger.escalation(&escalation).unwrap().unwrap();
        assert_eq!(raised.issue.as_deref(), Some(issue.as_str()));
        assert_eq!(raised.decision, question(n));
        assert_eq!(raised.status, EscalationStatus::Standing);
        assert_eq!(raised.raised, today);
    }
}

#[test]
fn a_second_route_on_the_same_issue_is_refused_by_the_bound() {
    let s = setup();
    s.other_repository();
    let issue = s.issue_by(OPERATOR_DID, 1);
    // The loop routed the issue once, and no other identity has written to it
    // since.
    let mut stub = s.stub(&issue);
    stub.writes.push(IssueWrite {
        kind: WriteKind::Routed {
            new_issue: "1111111111111111111111111111111111111111".to_string(),
            destination: OTHER_RID.to_string(),
        },
        at: datetime!(2026-10-20 02:00:00 UTC),
        history_head_after: s.head(&issue),
    });
    s.ledger.write_triage(&stub).unwrap();
    s.world.plan(json!({"triage": [[file(&issue, &json!({
        "kind": "route",
        "destination": OTHER_RID,
        "title": "Accept the new flag",
        "description": "The flag weforge passes must be accepted here."
    }))]]}));
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    assert!(s.rad.issue_ids(OTHER_RID).unwrap().is_empty());
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.state, IssueState::Open);
    assert!(shown.comments.is_empty(), "{:?}", shown.comments);
    let record = s.record(&issue);
    assert_eq!(record.writes, stub.writes);
    assert_eq!(record.status, RecordStatus::Open);
    let notes = s.triage_notes(today).join("\n");
    assert!(
        notes.contains(&issue[..7]) && notes.contains("the loop already wrote to issue"),
        "{notes}"
    );
}

#[test]
fn the_triage_prompt_carries_the_corrections_file_and_prior_records() {
    let s = setup();
    let fresh = s.issue_by(OPERATOR_DID, 1);
    let returned = s.issue_by(OPERATOR_DID, 2);
    let corrections = s.ledger.root().join("corrections");
    fs::create_dir_all(&corrections).unwrap();
    fs::write(
        corrections.join("2026-10-20-1.md"),
        "Issue 9 changed a file format; criterion 2 should have caught it.\n",
    )
    .unwrap();
    // The operator withdrew the escalation the last triage raised.
    let withdrawn = Outcome::Escalate {
        decision: "Whether to change the format".to_string(),
        options: vec!["change it".to_string(), "leave it".to_string()],
        escalation: "esc-20261020-1".to_string(),
    };
    let mut stub = s.stub(&returned);
    stub.prior.push(PriorOutcome {
        judged_at: datetime!(2026-10-20 01:30:00 UTC),
        outcome: withdrawn,
        invalidated_by: Invalidation::Answer {
            escalation: "esc-20261020-1".to_string(),
        },
    });
    s.ledger.write_triage(&stub).unwrap();
    s.ledger
        .write_escalation(&Escalation {
            format_version: FORMAT_VERSION,
            id: "esc-20261020-1".to_string(),
            rid: WEFORGE_RID.to_string(),
            issue: Some(returned.clone()),
            raised: time::macros::date!(2026 - 10 - 20),
            decision: "Whether to change the format".to_string(),
            options: vec!["change it".to_string(), "leave it".to_string()],
            evidence: "The issue asks for it.".to_string(),
            patch: None,
            status: EscalationStatus::Withdrawn,
        })
        .unwrap();
    s.world
        .plan(json!({"triage": [[file(&fresh, &s.defer()), file(&returned, &s.defer())]]}));
    let today = s.today();

    s.run(today, 0);

    s.accepted_calls();
    let session = s.session(today);
    let prompt = s.launches()[0]["prompt"].as_str().unwrap().to_string();
    let notice = "You run in print mode";
    assert!(prompt.starts_with(notice), "{prompt}");
    let staged = session.join("corrections.md");
    assert!(prompt.contains(&staged.display().to_string()), "{prompt}");
    assert!(
        fs::read_to_string(&staged)
            .unwrap()
            .contains("criterion 2 should have caught it"),
    );
    let prior = session.join("prior").join(format!("{returned}.json"));
    assert!(prompt.contains(&prior.display().to_string()), "{prompt}");
    assert!(!session.join("prior").join(format!("{fresh}.json")).exists());
    let staged_prior: Value = serde_json::from_str(&fs::read_to_string(&prior).unwrap()).unwrap();
    assert_eq!(staged_prior["format_version"], 1);
    assert_eq!(staged_prior["issue"], returned.as_str());
    let earlier = &staged_prior["prior"][0];
    assert_eq!(earlier["outcome"]["kind"], "escalate");
    assert_eq!(earlier["invalidated_by"]["cause"], "answer");
    assert_eq!(earlier["escalation_status"], "withdrawn");
    for doctrine in [
        "file a record for every issue listed; the works refuses nothing you file but \
         relaunches you once for any issue left unfiled",
        "`file_triage`",
        "Anything that needs the operator's word to proceed is an escalation",
        "add, remove or upgrade no dependency",
        "`release_at_least`",
        "withdrew",
        "`rad issue`, `rad id` and `rad cob` writes",
        "read its open issues with `rad cob list --repo <rid> --type xyz.radicle.issue` and \
         `rad cob show --repo <rid> --type xyz.radicle.issue --object <id>`",
        "When one of them already asks for the change, file defer instead, with an \
         `issue_solved` revisit on that issue; when you cannot tell whether one asks for it, \
         escalate.",
    ] {
        assert!(prompt.contains(doctrine), "{doctrine}\n{prompt}");
    }
}

#[test]
fn the_worker_cannot_run_rad_issue() {
    let s = setup();
    let issue = s.issue_by(OPERATOR_DID, 1);
    s.world.plan(json!({"triage": [[
        {"rad": ["issue", "list"]},
        file(&issue, &s.defer()),
    ]]}));
    let today = s.today();

    s.run(today, 0);

    let actions = s.lines("actions.jsonl");
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["action"], json!({"rad": ["issue", "list"]}));
    assert_eq!(actions[0]["status"], 125);
    assert!(
        actions[0]["stderr"]
            .as_str()
            .unwrap()
            .contains("'rad issue' is refused in a worker"),
        "{actions:?}"
    );
    assert!(matches!(
        s.record(&issue).outcome,
        Some(Outcome::Defer { .. })
    ));
}

#[test]
fn an_untriaged_record_whose_issue_is_labelled_sub_issue_is_not_triaged() {
    let s = setup();
    let issue = s.issue_by(OPERATOR_DID, 1);
    let before = s.stub(&issue);
    s.ledger.write_triage(&before).unwrap();
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    s.world.plan(json!({"triage": [[], []]}));
    let today = s.today();
    let output = s.world.run(&day(today));
    assert!(s.launches().is_empty());
    assert_eq!(s.record(&issue), before);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
}

#[test]
fn a_sub_issue_with_a_current_route_is_left_to_its_home() {
    let s = setup();
    let issue = s.issue_by(OPERATOR_DID, 1);
    s.other_repository();
    let mut before = s.stub(&issue);
    before.status = RecordStatus::Open;
    before.outcome = Some(Outcome::Route {
        destination: OTHER_RID.to_string(),
        title: "Another change".to_string(),
        description: "It belongs elsewhere.".to_string(),
    });
    s.ledger.write_triage(&before).unwrap();
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    s.run(s.today(), 0);
    assert_eq!(s.record(&issue), before);
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Open
    );
    assert!(s.rad.issue_ids(OTHER_RID).unwrap().is_empty());
}
