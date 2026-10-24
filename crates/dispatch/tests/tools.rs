//! The tool server as a worker's harness speaks to it, `dispatch tools
//! --session <dir>` over stdio, and the write bound every write to an issue
//! passes through.

mod support;

use dispatch::catalog::Role;
use dispatch::forge::{IssueHistory, Op, Rad};
use dispatch::ledger::Ledger;
use dispatch::ledger::records::{
    Escalation, EscalationStatus, FORMAT_VERSION, Invalidation, IssueWrite, Outcome, PriorOutcome,
    RecordStatus, TriageRecord, WriteKind,
};
use dispatch::tools::args::ResolveIssue;
use dispatch::tools::bound::{self, Permit};
use dispatch::tools::session::{self, Session};
use dispatch::tools::{self as tools, WorkOutcome};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use support::{DID, OPERATOR_DID, WEFORGE_RID, World};
use time::macros::{date, datetime};
use time::{Date, OffsetDateTime};

const RID: &str = "rad:z3ndq6bqb61mu7hUwfwFjZDZNJEJb";
const ISSUE: &str = "1111111111111111111111111111111111111111";
const OTHER_ISSUE: &str = "2222222222222222222222222222222222222222";
const OUTSIDE: &str = "9999999999999999999999999999999999999999";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PATCH: &str = "0e3878c703bde7fe620ec1eed4c75095421d7798";
const COMMIT: &str = "5f1d3a7c9e2b4d6f8a0c1e3b5d7f9a1c3e5b7d9f";
const TODAY: Date = date!(2026 - 10 - 24);

/// A session directory and the ledger it writes into.
struct Staged {
    _dir: tempfile::TempDir,
    session: PathBuf,
    ledger: Ledger,
}

/// A triage record as reconcile leaves an issue it has not judged: untriaged,
/// with its title, author and one prior outcome.
fn stub(rid: &str, issue: &str, head: &str) -> TriageRecord {
    TriageRecord {
        format_version: FORMAT_VERSION,
        rid: rid.to_string(),
        issue: issue.to_string(),
        title: "A title".to_string(),
        author: OPERATOR_DID.to_string(),
        judged_at: datetime!(2026-10-20 01:30:00 UTC),
        history_head: head.to_string(),
        outcome: Outcome::Clarify {
            question: "Which reading?".to_string(),
        },
        evidence: "earlier".to_string(),
        prior: vec![PriorOutcome {
            judged_at: datetime!(2026-10-19 01:30:00 UTC),
            outcome: Outcome::Clarify {
                question: "Which reading?".to_string(),
            },
            invalidated_by: Invalidation::OtherIdentity {
                op: "bbbb".to_string(),
            },
        }],
        writes: Vec::new(),
        execution: None,
        follow_ups: Vec::new(),
        status: RecordStatus::Untriaged,
        standing_listed: None,
    }
}

fn stage(role: Role) -> Staged {
    let dir = tempfile::tempdir().expect("the test setup holds");
    let ledger_dir = dir.path().join("ledger");
    fs::create_dir_all(ledger_dir.join(".git")).expect("the test setup holds");
    let ledger = Ledger::open(&ledger_dir).expect("the test setup holds");
    let session_dir = dir.path().join("session");
    fs::create_dir_all(session_dir.join("issues")).expect("the test setup holds");
    for issue in [ISSUE, OTHER_ISSUE] {
        fs::write(
            session_dir.join("issues").join(format!("{issue}.head")),
            format!("{HEAD}\n"),
        )
        .expect("the test setup holds");
        ledger
            .write_triage(&stub(RID, issue, "old-head"))
            .expect("the test setup holds");
    }
    session::write(
        &session_dir,
        &Session {
            format_version: FORMAT_VERSION,
            role,
            ledger: ledger_dir,
            rid: RID.to_string(),
            repository: "weforge".to_string(),
            date: TODAY,
            issues: vec![ISSUE.to_string(), OTHER_ISSUE.to_string()],
            tools: session::tools_for(role),
            did: DID.to_string(),
            rad_bin: PathBuf::from("/nonexistent/rad"),
            rad_home: dir.path().join("radicle"),
        },
    )
    .expect("the test setup holds");
    Staged {
        _dir: dir,
        session: session_dir,
        ledger,
    }
}

/// A harness's side of the connection: `dispatch tools --session <dir>`,
/// spoken to one JSON line at a time.
struct Client {
    child: Child,
    reader: BufReader<ChildStdout>,
    writer: ChildStdin,
    next_id: u64,
}

impl Client {
    fn start(session: &Path) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dispatch"))
            .arg("tools")
            .arg("--session")
            .arg(session)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the test setup holds");
        let writer = child.stdin.take().expect("the test setup holds");
        let reader = BufReader::new(child.stdout.take().expect("the test setup holds"));
        Client {
            child,
            reader,
            writer,
            next_id: 0,
        }
    }

    /// Started and initialized, as a harness does before its first call.
    fn initialized(session: &Path) -> Client {
        let mut client = Client::start(session);
        client.initialize();
        client
    }

    fn initialize(&mut self) -> Value {
        let result = self.request(
            "initialize",
            &json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
        );
        writeln!(
            self.writer,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .expect("the test setup holds");
        result
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.writer, "{message}").expect("the test setup holds");
        self.writer.flush().expect("the test setup holds");
        let mut line = String::new();
        loop {
            line.clear();
            assert!(
                self.reader
                    .read_line(&mut line)
                    .expect("the test setup holds")
                    > 0,
                "the tool server closed before answering {method}"
            );
            let reply: Value = serde_json::from_str(&line).expect("the test setup holds");
            if reply["id"] == json!(id) {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }

    /// Calls a tool and returns whether it refused, and its text.
    fn call(&mut self, name: &str, arguments: &Value) -> (bool, String) {
        let result = self.request("tools/call", &json!({"name": name, "arguments": arguments}));
        (
            result["isError"].as_bool().expect("the test setup holds"),
            result["content"][0]["text"]
                .as_str()
                .expect("the test setup holds")
                .to_string(),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn routine(issue: &str) -> Value {
    json!({
        "issue": issue,
        "outcome": {"kind": "routine", "acceptance": "the guide names the flag"},
        "evidence": "README.md omits the flag",
    })
}

fn defer_until(date: &str) -> Value {
    json!({
        "issue": ISSUE,
        "outcome": {"kind": "defer", "reason": "waits for the release", "revisit": {"type": "after", "date": date}},
        "evidence": "the release is next week",
    })
}

#[test]
fn initialize_then_tools_list_names_only_the_roles_tools() {
    let staged = stage(Role::Triage);
    assert!(!tools::started(&staged.session));
    let mut client = Client::start(&staged.session);
    let initialized = client.initialize();
    assert_eq!(initialized["serverInfo"]["name"], "dispatch");
    let listed = client.request("tools/list", &json!({}));
    let tools = listed["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["file_triage", "file_escalation"]);
    for tool in tools {
        assert!(!tool["description"].as_str().unwrap().is_empty(), "{tool}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    let (refused, text) = client.call("record_outcome", &json!({}));
    assert!(refused);
    assert_eq!(text, "no tool named record_outcome in this session");
    assert!(tools::started(&staged.session));
}

#[test]
fn file_triage_writes_the_record_and_answers_its_path() {
    let staged = stage(Role::Triage);
    let mut client = Client::initialized(&staged.session);
    let before = OffsetDateTime::now_utc();
    let (refused, text) = client.call("file_triage", &routine(ISSUE));
    assert!(!refused, "{text}");
    assert_eq!(
        text,
        format!("filed issues/z3ndq6bqb61mu7hUwfwFjZDZNJEJb/{ISSUE}.json")
    );
    let record = staged.ledger.triage(RID, ISSUE).unwrap().unwrap();
    let earlier = stub(RID, ISSUE, "old-head");
    assert_eq!(
        record.outcome,
        Outcome::Routine {
            acceptance: "the guide names the flag".to_string()
        }
    );
    assert_eq!(record.evidence, "README.md omits the flag");
    assert_eq!(record.history_head, HEAD);
    assert_eq!(record.status, RecordStatus::Open);
    assert!(record.judged_at >= before.replace_nanosecond(0).unwrap());
    assert_eq!(record.title, earlier.title);
    assert_eq!(record.author, earlier.author);
    assert_eq!(record.prior, earlier.prior);
    assert!(record.writes.is_empty());
}

#[test]
fn file_triage_outside_the_sessions_scope_lists_every_problem() {
    let staged = stage(Role::Triage);
    let mut client = Client::initialized(&staged.session);
    let (refused, text) = client.call(
        "file_triage",
        &json!({
            "issue": OUTSIDE,
            "outcome": {"kind": "route", "destination": "github.com/x", "title": "T", "description": "D"},
            "evidence": " ",
        }),
    );
    assert!(refused);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        [
            format!("issue {OUTSIDE} is not in this session's scope").as_str(),
            "destination must be a repository RID or loop:<name>",
            "evidence must not be empty",
        ]
    );
    assert_eq!(staged.ledger.triage(RID, OUTSIDE).unwrap(), None);
}

#[test]
fn a_defer_whose_date_is_not_after_today_is_refused() {
    let staged = stage(Role::Triage);
    let mut client = Client::initialized(&staged.session);
    for date in ["2026-10-24", "2026-10-01"] {
        let (refused, text) = client.call("file_triage", &defer_until(date));
        assert!(refused);
        assert_eq!(text, format!("revisit after {date} is not after today"));
    }
    assert_eq!(
        staged.ledger.triage(RID, ISSUE).unwrap().unwrap().status,
        RecordStatus::Untriaged
    );
    let (refused, text) = client.call("file_triage", &defer_until("2026-10-25"));
    assert!(!refused, "{text}");
    assert!(matches!(
        staged.ledger.triage(RID, ISSUE).unwrap().unwrap().outcome,
        Outcome::Defer { .. }
    ));
}

#[test]
fn an_escalate_outcome_allocates_an_identifier_and_writes_the_escalation() {
    let staged = stage(Role::Triage);
    let mut client = Client::initialized(&staged.session);
    let (refused, text) = client.call(
        "file_triage",
        &json!({
            "issue": ISSUE,
            "outcome": {"kind": "escalate", "decision": "Whether to change the contract", "options": ["change it", "leave it"]},
            "evidence": "contracts/ is named",
        }),
    );
    assert!(!refused, "{text}");
    assert!(text.ends_with(" and raised esc-20261024-1"), "{text}");
    let escalation = staged.ledger.escalation("esc-20261024-1").unwrap().unwrap();
    assert_eq!(
        escalation,
        Escalation {
            format_version: FORMAT_VERSION,
            id: "esc-20261024-1".to_string(),
            rid: RID.to_string(),
            issue: Some(ISSUE.to_string()),
            raised: TODAY,
            decision: "Whether to change the contract".to_string(),
            options: vec!["change it".to_string(), "leave it".to_string()],
            evidence: "contracts/ is named".to_string(),
            patch: None,
            status: EscalationStatus::Standing,
        }
    );
    assert_eq!(
        staged.ledger.triage(RID, ISSUE).unwrap().unwrap().outcome,
        Outcome::Escalate {
            decision: "Whether to change the contract".to_string(),
            options: vec!["change it".to_string(), "leave it".to_string()],
            escalation: "esc-20261024-1".to_string(),
        }
    );
    let (refused, text) = client.call(
        "file_escalation",
        &json!({"patch": PATCH, "decision": "Whether to merge", "options": [], "evidence": "the review disagrees"}),
    );
    assert!(!refused, "{text}");
    assert_eq!(text, "raised esc-20261024-2");
    let second = staged.ledger.escalation("esc-20261024-2").unwrap().unwrap();
    assert_eq!(second.issue, None);
    assert_eq!(second.patch.as_deref(), Some(PATCH));
}

#[test]
fn a_second_filing_of_the_same_issue_is_refused_and_the_first_stands() {
    let staged = stage(Role::Triage);
    let mut client = Client::initialized(&staged.session);
    assert!(!client.call("file_triage", &routine(ISSUE)).0);
    let clarify = json!({
        "issue": ISSUE,
        "outcome": {"kind": "clarify", "question": "Which flag?"},
        "evidence": "two flags fit",
    });
    let refused = format!("issue {ISSUE} is already filed this session; the first filing stands");
    assert_eq!(
        client.call("file_triage", &clarify),
        (true, refused.clone())
    );
    drop(client);
    // A server restarted on the same session keeps the filing.
    let mut client = Client::initialized(&staged.session);
    assert_eq!(client.call("file_triage", &clarify), (true, refused));
    assert!(matches!(
        staged.ledger.triage(RID, ISSUE).unwrap().unwrap().outcome,
        Outcome::Routine { .. }
    ));
    assert!(!client.call("file_triage", &routine(OTHER_ISSUE)).0);
}

#[test]
fn record_outcome_with_a_short_patch_id_is_refused() {
    let staged = stage(Role::Implement);
    let mut client = Client::initialized(&staged.session);
    let outcome = staged.session.join(format!("outcome-{ISSUE}.json"));
    let (refused, text) = client.call(
        "record_outcome",
        &json!({"issue": ISSUE, "result": {"kind": "patch", "patch": "0e3878c", "head": COMMIT}}),
    );
    assert!(refused);
    assert_eq!(text, "patch must be a full patch ID");
    assert!(!outcome.exists());
    let (refused, text) = client.call(
        "record_outcome",
        &json!({
            "issue": ISSUE,
            "result": {"kind": "patch", "patch": PATCH, "head": COMMIT},
            "follow_ups": [{"title": "Document the flag", "description": "The guide omits it."}],
        }),
    );
    assert!(!refused, "{text}");
    let recorded: WorkOutcome = dispatch::json::read(&outcome).unwrap();
    assert_eq!(recorded.issue, ISSUE);
    assert_eq!(
        recorded.result,
        dispatch::tools::args::WorkResult::Patch {
            patch: PATCH.to_string(),
            head: COMMIT.to_string()
        }
    );
    let record = staged.ledger.triage(RID, ISSUE).unwrap().unwrap();
    assert_eq!(record.follow_ups.len(), 1);
    assert_eq!(record.follow_ups[0].title, "Document the flag");
    assert_eq!(record.follow_ups[0].opened_as, None);
}

fn op(id: &str, author: &str) -> Op {
    Op {
        id: id.to_string(),
        author: author.to_string(),
        timestamp: datetime!(2026-10-24 03:00:00 UTC),
        actions: vec!["comment".to_string()],
    }
}

fn history(ops: &[(&str, &str)]) -> IssueHistory {
    IssueHistory {
        ops: ops.iter().map(|(id, author)| op(id, author)).collect(),
    }
}

/// A record whose one write, a closing write at 03:00 on `TODAY`, left the
/// issue at head `h2`.
fn written() -> TriageRecord {
    let mut record = stub(RID, ISSUE, "h2");
    record.writes.push(IssueWrite {
        kind: WriteKind::Resolved {
            patch: PATCH.to_string(),
            commit: COMMIT.to_string(),
        },
        at: datetime!(2026-10-24 03:00:00 UTC),
        history_head_after: "h2".to_string(),
    });
    record
}

fn answered(issue: &str, applied: Date) -> Escalation {
    Escalation {
        format_version: FORMAT_VERSION,
        id: "esc-20261020-1".to_string(),
        rid: RID.to_string(),
        issue: Some(issue.to_string()),
        raised: date!(2026 - 10 - 20),
        decision: "Whether".to_string(),
        options: Vec::new(),
        evidence: "e".to_string(),
        patch: None,
        status: EscalationStatus::Answered {
            file: "answer-a.md".to_string(),
            applied,
        },
    }
}

#[test]
fn the_write_bound_allows_a_first_write() {
    let record = stub(RID, ISSUE, "h1");
    let history = history(&[("h1", OPERATOR_DID)]);
    assert_eq!(
        bound::may_write(&record, &history, DID, None),
        Permit::Allowed
    );
}

#[test]
fn the_write_bound_refuses_a_second_write_while_nobody_else_wrote() {
    let record = written();
    let expected = Permit::Refused(format!(
        "the loop already wrote to issue {ISSUE} on 2026-10-24 (resolved); no other identity \
         has written to it since and no answer names it"
    ));
    let unchanged = history(&[("h1", OPERATOR_DID), ("h2", DID)]);
    assert_eq!(bound::may_write(&record, &unchanged, DID, None), expected);
    let only_mine = history(&[("h1", OPERATOR_DID), ("h2", DID), ("h3", DID)]);
    assert_eq!(bound::may_write(&record, &only_mine, DID, None), expected);
    // The operator's earlier operation is before the write and does not count.
    let earlier = history(&[("h0", OPERATOR_DID), ("h2", DID)]);
    assert_eq!(bound::may_write(&record, &earlier, DID, None), expected);
}

#[test]
fn the_write_bound_refuses_when_its_last_write_is_not_in_the_history() {
    let record = written();
    let elsewhere = history(&[("h1", OPERATOR_DID), ("h9", OPERATOR_DID)]);
    let Permit::Refused(reason) = bound::may_write(&record, &elsewhere, DID, None) else {
        panic!("a write the history does not hold must not open the bound");
    };
    assert!(reason.contains("is not in the issue's history"), "{reason}");
}

#[test]
fn the_write_bound_allows_a_write_after_another_identitys_operation() {
    let record = written();
    let replied = history(&[("h1", OPERATOR_DID), ("h2", DID), ("h3", OPERATOR_DID)]);
    assert_eq!(
        bound::may_write(&record, &replied, DID, None),
        Permit::Allowed
    );
}

#[test]
fn the_write_bound_allows_a_write_after_an_operator_answer() {
    let record = written();
    let unchanged = history(&[("h1", OPERATOR_DID), ("h2", DID)]);
    let next_day = [answered(ISSUE, date!(2026 - 10 - 25))];
    let since = bound::answered_since(&next_day, RID, ISSUE);
    assert_eq!(since, Some(datetime!(2026-10-25 00:00:00 UTC)));
    assert_eq!(
        bound::may_write(&record, &unchanged, DID, since),
        Permit::Allowed
    );
    // An answer applied the day of the write was applied before it.
    let same_day = [answered(ISSUE, TODAY)];
    let since = bound::answered_since(&same_day, RID, ISSUE);
    assert!(matches!(
        bound::may_write(&record, &unchanged, DID, since),
        Permit::Refused(_)
    ));
    // Only answers naming this issue count, and only answered escalations.
    let mut standing = answered(ISSUE, date!(2026 - 10 - 25));
    standing.status = EscalationStatus::Standing;
    let unrelated = [answered(OTHER_ISSUE, date!(2026 - 10 - 26)), standing];
    assert_eq!(bound::answered_since(&unrelated, RID, ISSUE), None);
    let latest = [
        answered(ISSUE, date!(2026 - 10 - 22)),
        answered(ISSUE, date!(2026 - 10 - 26)),
    ];
    assert_eq!(
        bound::answered_since(&latest, RID, ISSUE),
        Some(datetime!(2026-10-26 00:00:00 UTC))
    );
}

/// A world with one open issue by the operator and its untriaged record in a
/// ledger, and the loop's `rad` over the world's forge.
fn resolvable(world: &World) -> (String, Ledger, Rad) {
    let issue = world.forge.open_issue(
        WEFORGE_RID,
        OPERATOR_DID,
        "Document the flag",
        "The guide omits it.",
        1_790_000_000_000,
    );
    let root = world.root().join("ledger-checkout");
    fs::create_dir_all(root.join(".git")).expect("the test setup holds");
    let ledger = Ledger::open(&root).expect("the test setup holds");
    ledger
        .write_triage(&stub(WEFORGE_RID, &issue, &issue))
        .expect("the test setup holds");
    let config = dispatch::config::load(&world.config).expect("the test setup holds");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    (issue, ledger, rad)
}

fn resolve(issue: &str) -> ResolveIssue {
    ResolveIssue {
        issue: issue.to_string(),
        patch: PATCH.to_string(),
        commit: COMMIT.to_string(),
    }
}

/// `rad` that runs the shell `prelude` (which sees the arguments and may stop
/// early) and then passes the call to the world's fake. The world's `PATH`
/// holds no coreutils, so a prelude uses only shell builtins and `$RAD`.
///
/// The script is the checked-in `tests/fixtures/rad-scripted`, with the
/// prelude passed in its environment. A script written by the test would
/// fail now and then with `Text file busy`: a process another test thread
/// forks while the file is open for writing holds that descriptor until it
/// execs, and Linux refuses to execute a file open for writing.
fn scripted_rad(world: &World, rad: &Rad, prelude: &str) -> Rad {
    let mut env = rad.env.clone();
    env.push(("DISPATCH_TEST_RAD".into(), world.bin.join("rad").into()));
    env.push(("DISPATCH_TEST_PRELUDE".into(), prelude.into()));
    Rad {
        bin: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted"),
        rad_home: rad.rad_home.clone(),
        env,
    }
}

/// `rad` that refuses `refused` (such as `issue state`) and passes everything
/// else to the world's fake.
fn refusing_rad(world: &World, rad: &Rad, refused: &str) -> Rad {
    scripted_rad(
        world,
        rad,
        &format!(
            "case \"$1 $2\" in \"{refused}\") echo \"✗ Error: refused for the test\"; exit 1;; esac"
        ),
    )
}

/// The loop's closing comments on `issue`, and the operations that changed
/// its state.
fn closing_writes(rad: &Rad, issue: &str) -> (usize, usize) {
    let body = format!("Resolved by patch {PATCH}, merged as {COMMIT}.");
    let shown = rad.issue(WEFORGE_RID, issue).expect("the issue reads");
    let comments = shown
        .comments
        .iter()
        .filter(|comment| comment.author == DID && comment.body == body)
        .count();
    let states = rad
        .issue_history(WEFORGE_RID, issue)
        .expect("the history reads")
        .ops
        .iter()
        .filter(|op| op.actions.iter().any(|action| action == "lifecycle"))
        .count();
    (comments, states)
}

#[test]
fn resolve_issue_comments_marks_solved_and_records_the_new_head() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let text =
        tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert_eq!(
        text,
        format!("resolved issue {issue}: comment and state solved")
    );

    let shown = rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.state, dispatch::forge::IssueState::Solved);
    assert_eq!(shown.comments.len(), 1);
    assert_eq!(shown.comments[0].author, DID);
    assert_eq!(
        shown.comments[0].body,
        format!("Resolved by patch {PATCH}, merged as {COMMIT}.")
    );

    let history = rad.issue_history(WEFORGE_RID, &issue).unwrap();
    let record = ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap();
    assert_eq!(record.writes.len(), 1);
    assert_eq!(history.head(), record.writes[0].history_head_after);
    assert_eq!(record.history_head, history.head());
    assert_eq!(record.writes[0].at, now);
    assert_eq!(
        record.writes[0].kind,
        WriteKind::Resolved {
            patch: PATCH.to_string(),
            commit: COMMIT.to_string()
        }
    );
    assert_eq!(record.status, RecordStatus::Resolved);

    // The bound now refuses a second closing write.
    let calls = world.rad_calls().len();
    let refused =
        tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap_err();
    assert!(
        refused[0].starts_with("the loop already wrote to issue"),
        "{refused:?}"
    );
    let writes = world.rad_calls()[calls..]
        .iter()
        .filter(|argv| argv[0] == "issue")
        .count();
    assert_eq!(writes, 0);

    // An operation by another identity opens it again.
    world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "comment", "body": "Reopening.", "replyTo": issue})],
    );
    tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert_eq!(
        ledger
            .triage(WEFORGE_RID, &issue)
            .unwrap()
            .unwrap()
            .writes
            .len(),
        2
    );
}

#[test]
fn a_closing_write_that_does_not_complete_records_nothing() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let before = ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap();
    let failing = refusing_rad(&world, &rad, "issue state");
    let now = OffsetDateTime::now_utc();
    let problems = tools::resolve_issue(&ledger, &failing, DID, WEFORGE_RID, &resolve(&issue), now)
        .unwrap_err();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("refused for the test"), "{problems:?}");
    assert!(problems[0].contains("nothing is recorded"), "{problems:?}");
    assert_eq!(ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap(), before);
    assert_eq!(closing_writes(&rad, &issue), (1, 0));
    // The next attempt is not refused by the bound, and it makes only the
    // half the forge does not show.
    tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    let record = ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap();
    assert_eq!(record.writes.len(), 1);
    assert_eq!(record.status, RecordStatus::Resolved);
    assert_eq!(closing_writes(&rad, &issue), (1, 1));
    assert_eq!(
        rad.issue(WEFORGE_RID, &issue).unwrap().state,
        dispatch::forge::IssueState::Solved
    );
}

#[test]
fn a_comment_made_but_reported_as_failed_is_not_repeated() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let lossy = scripted_rad(
        &world,
        &rad,
        "if [ \"$1 $2\" = \"issue comment\" ]; then \"$RAD\" \"$@\" >/dev/null; echo \"✗ Error: the answer was lost\"; exit 1; fi",
    );
    let now = OffsetDateTime::now_utc();
    let problems =
        tools::resolve_issue(&ledger, &lossy, DID, WEFORGE_RID, &resolve(&issue), now).unwrap_err();
    assert!(problems[0].contains("the answer was lost"), "{problems:?}");
    assert!(
        ledger
            .triage(WEFORGE_RID, &issue)
            .unwrap()
            .unwrap()
            .writes
            .is_empty()
    );
    assert_eq!(closing_writes(&rad, &issue), (1, 0));
    tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert_eq!(closing_writes(&rad, &issue), (1, 1));
    assert_eq!(
        ledger
            .triage(WEFORGE_RID, &issue)
            .unwrap()
            .unwrap()
            .writes
            .len(),
        1
    );
}

#[test]
fn a_closing_write_the_ledger_cannot_record_is_not_repeated() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let records = ledger
        .triage_path(WEFORGE_RID, &issue)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    fs::set_permissions(&records, fs::Permissions::from_mode(0o555)).unwrap();
    let now = OffsetDateTime::now_utc();
    let failed = tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now);
    fs::set_permissions(&records, fs::Permissions::from_mode(0o755)).unwrap();
    let problems = failed.unwrap_err();
    assert!(problems[0].starts_with("cannot write "), "{problems:?}");
    assert!(
        ledger
            .triage(WEFORGE_RID, &issue)
            .unwrap()
            .unwrap()
            .writes
            .is_empty()
    );
    assert_eq!(closing_writes(&rad, &issue), (1, 1));
    tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert_eq!(closing_writes(&rad, &issue), (1, 1));
    let record = ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap();
    assert_eq!(record.writes.len(), 1);
    assert_eq!(record.status, RecordStatus::Resolved);
    let history = rad.issue_history(WEFORGE_RID, &issue).unwrap();
    assert_eq!(record.writes[0].history_head_after, history.head());
}

#[test]
fn a_matching_comment_by_another_identity_is_not_the_loops() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let body = format!("Resolved by patch {PATCH}, merged as {COMMIT}.");
    world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "comment", "body": body, "replyTo": issue})],
    );
    let now = OffsetDateTime::now_utc();
    tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert_eq!(closing_writes(&rad, &issue), (1, 1));
    let shown = rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.comments.len(), 2);
}

#[test]
fn a_closing_write_whose_history_cannot_be_read_again_still_binds() {
    let world = World::new();
    let (issue, ledger, rad) = resolvable(&world);
    let head_before = rad
        .issue_history(WEFORGE_RID, &issue)
        .unwrap()
        .head()
        .to_string();
    // A `rad` whose second `cob log` fails: the first is the bound's read.
    let marker = world.root().join("logged-once");
    let forgetful = scripted_rad(
        &world,
        &rad,
        &format!(
            "if [ \"$1 $2\" = \"cob log\" ]; then\n  if [ -e {m} ]; then echo \"✗ Error: log unavailable\"; exit 1; fi\n  : > {m}\nfi",
            m = marker.display()
        ),
    );
    let now = OffsetDateTime::now_utc();
    let text =
        tools::resolve_issue(&ledger, &forgetful, DID, WEFORGE_RID, &resolve(&issue), now).unwrap();
    assert!(
        text.contains("the head before the writes is recorded"),
        "{text}"
    );
    let record = ledger.triage(WEFORGE_RID, &issue).unwrap().unwrap();
    assert_eq!(record.writes[0].history_head_after, head_before);
    assert_eq!(record.status, RecordStatus::Resolved);
    assert!(
        tools::resolve_issue(&ledger, &rad, DID, WEFORGE_RID, &resolve(&issue), now).is_err(),
        "the loop's own writes after the recorded head must not open the bound"
    );
}
