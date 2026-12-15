//! The Execute stage: a routine issue carried from the implementation worker
//! through static routing, the ship worker's review, the project's checks and
//! the works' own merge to the closing write, with one repair after a
//! rejection or a failed check, one rebase after a moved target, and resume
//! from what the forge shows, through the `docket` binary.

mod support;

use docket::forge::{IssueState, PatchStatus, Rad};
use docket::ledger::Ledger;
use docket::ledger::git::LedgerGit;
use docket::ledger::records::{
    DATE_FORMAT, Escalation, FORMAT_VERSION, Invalidation, Outcome, RecordStatus, RunJournal,
    Stage, Step, TriageRecord, WriteKind,
};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;
use support::{DID, OPERATOR_DID, WEFORGE_RID, World, text};
use time::{Date, Duration};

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

/// A triage launch that files every issue routine, in order.
fn triage_routine(issues: &[&str]) -> Value {
    Value::Array(
        issues
            .iter()
            .map(|issue| {
                json!({
                    "call": "file_triage",
                    "arguments": {
                        "issue": issue,
                        "outcome": {"kind": "routine", "acceptance": "The README names the loop."},
                        "evidence": "Read the issue and the repository."
                    }
                })
            })
            .collect(),
    )
}

/// `record_outcome` for `issue` with `result`.
fn outcome(issue: &str, result: &Value) -> Value {
    json!({"call": "record_outcome", "arguments": {"issue": issue, "result": result}})
}

fn commit(path: &str, content: &str) -> Value {
    json!({"commit": {"path": path, "content": content}, "message": format!("Change {path}")})
}

/// An implementation launch that commits `path` and opens a patch for
/// `issue`.
fn implement(issue: &str, path: &str) -> Value {
    json!([
        commit(path, "The loop is called docket.\n"),
        {"push_patch": {
            "title": "Name the loop in the README",
            "description": format!("Resolves issue {issue}.\n\nThe README names the loop.")
        }},
        outcome(issue, &json!({"kind": "patch", "patch": "$PATCH", "head": "0".repeat(40)})),
    ])
}

/// A repair launch that commits `path` and publishes it as a new revision.
fn repair(issue: &str, path: &str) -> Value {
    json!([
        commit(path, "Repaired.\n"),
        {"push_revision": "$PATCH"},
        outcome(issue, &json!({"kind": "patch", "patch": "$PATCH", "head": "0".repeat(40)})),
    ])
}

/// The review and report a ship launch makes.
fn review(issue: &str, verdict: &str, message: &str) -> Vec<Value> {
    let reported = if verdict == "accept" {
        "accepted"
    } else {
        "rejected"
    };
    vec![
        json!({"review": verdict, "message": message}),
        outcome(
            issue,
            &json!({
                "kind": "reviewed", "patch": "$PATCH", "revision": "r", "head": "h",
                "verdict": reported, "message": message
            }),
        ),
    ]
}

fn accept(issue: &str) -> Value {
    Value::Array(review(issue, "accept", "The change resolves the issue."))
}

fn reject(issue: &str, message: &str) -> Value {
    Value::Array(review(issue, "reject", message))
}

/// A ship launch that rebases the patch onto the target, publishes it and
/// accepts it.
fn rebase_and_accept(issue: &str) -> Value {
    let mut actions = vec![
        json!({"git": ["fetch", "--quiet", "rad"]}),
        json!({"git": [
            "-c", "user.name=Docket", "-c", "user.email=docket@weforge.build",
            "-c", "commit.gpgsign=false", "rebase", "--quiet", "rad/main"
        ]}),
        json!({"push_revision": "$PATCH"}),
    ];
    actions.extend(review(
        issue,
        "accept",
        "The rebased change resolves the issue.",
    ));
    Value::Array(actions)
}

impl Setup {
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

    fn record(&self, issue: &str) -> TriageRecord {
        self.ledger
            .triage(WEFORGE_RID, issue)
            .expect("the record reads")
            .expect("the record exists")
    }

    fn execution_step(&self, issue: &str) -> Step {
        self.record(issue).execution.expect("an execution").step
    }

    fn patch(&self, issue: &str) -> String {
        self.record(issue)
            .execution
            .expect("an execution")
            .patch
            .expect("a patch")
    }

    fn escalation(&self, issue: &str) -> Escalation {
        let Some(Outcome::Escalate { escalation, .. }) = self.record(issue).outcome else {
            panic!("issue {issue} is not escalated");
        };
        self.ledger
            .escalation(&escalation)
            .expect("the escalation reads")
            .expect("the escalation exists")
    }

    fn journal(&self, date: Date) -> RunJournal {
        self.ledger
            .journal(date)
            .expect("the journal reads")
            .expect("the journal exists")
    }

    fn execute_notes(&self, date: Date) -> String {
        self.journal(date)
            .stages
            .into_iter()
            .find(|stage| stage.stage == Stage::Execute)
            .expect("execute finished")
            .notes
            .join("\n")
    }

    /// `docket run` for `date` with `config`, which must exit with `code`.
    fn run_with(&self, config: &Path, date: Date, code: i32) -> Output {
        let output = self
            .world
            .docket()
            .args(["run", "--config"])
            .arg(config)
            .args(["--date", &day(date)])
            .output()
            .expect("docket runs");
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

    fn run(&self, date: Date, code: i32) -> Output {
        self.run_with(&self.world.config, date, code)
    }

    /// `docket run` for `date` with the world's `rad` behind the checked-in
    /// `rad-scripted`, which runs `prelude` before each call; it must exit
    /// with `code`.
    fn run_scripted(&self, prelude: &str, date: Date, code: i32) -> Output {
        let scripted = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted");
        let config = self.world.config_with(|table| {
            table["harnesses"]["rad_bin"] = scripted.to_str().expect("a UTF-8 path").into();
        });
        let output = self
            .world
            .docket()
            .env("DOCKET_TEST_RAD", self.world.bin.join("rad"))
            .env("DOCKET_TEST_PRELUDE", prelude)
            .args(["run", "--config"])
            .arg(&config)
            .args(["--date", &day(date)])
            .output()
            .expect("docket runs");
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

    /// `docket run` for `date` with `config`, sent SIGTERM once `ready`
    /// holds; `then` runs after the signal. Returns what the run printed and
    /// its exit status.
    fn run_signalled(
        &self,
        config: &Path,
        date: Date,
        ready: impl Fn() -> bool,
        then: impl FnOnce(),
    ) -> Output {
        let mut child = self
            .world
            .docket()
            .args(["run", "--config"])
            .arg(config)
            .args(["--date", &day(date)])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("docket starts");
        let deadline = Instant::now() + std::time::Duration::from_secs(120);
        while !ready() {
            assert!(
                child
                    .try_wait()
                    .expect("docket can be waited for")
                    .is_none(),
                "docket ended before the signal"
            );
            assert!(Instant::now() < deadline, "the run never became ready");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let signalled = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(signalled.success());
        then();
        child.wait_with_output().expect("docket ends")
    }

    /// Runs `date` until the routine issue's patch has passed its review and
    /// checks, and stops it there with SIGTERM, leaving the record at the
    /// merge. Returns the configuration whose check held the run.
    fn stop_before_the_merge(&self, issue: &str, date: Date) -> PathBuf {
        let config =
            self.with_checks(
                &["test -e \"$STATE/checked\" || { : > \"$STATE/checking\"; \
             while [ ! -e \"$STATE/go\" ]; do :; done; : > \"$STATE/checked\"; }"],
            );
        self.world.plan(json!({
            "triage": [triage_routine(&[issue])],
            "implement": [implement(issue, "docs/loop.md")],
            "ship": [accept(issue)],
        }));
        let state = self.world.state.clone();
        let output = self.run_signalled(
            &config,
            date,
            || state.join("checking").exists(),
            || fs::write(state.join("go"), "").expect("the check is released"),
        );
        assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
        let execution = self.record(issue).execution.expect("an execution");
        assert_eq!(execution.step, Step::Merge);
        assert!(execution.reviewed_revision.is_some());
        config
    }

    /// A comment on `issue` by the operator, which changes it.
    fn comment(&self, issue: &str, body: &str) {
        self.world.forge.append_op(
            WEFORGE_RID,
            issue,
            OPERATOR_DID,
            &[json!({"type": "comment", "body": body, "replyTo": issue})],
        );
    }

    /// Puts a new commit on the forge's `main`, as another delegate's merge
    /// does, and returns it.
    fn move_main(&self) -> String {
        let bare = self.world.forge.git_dir(WEFORGE_RID);
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("--git-dir")
                .arg(&bare)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Operator")
                .env("GIT_AUTHOR_EMAIL", "operator@example.org")
                .env("GIT_COMMITTER_NAME", "Operator")
                .env("GIT_COMMITTER_EMAIL", "operator@example.org")
                .output()
                .expect("git runs");
            assert!(output.status.success(), "{}", text(&output.stderr));
            text(&output.stdout).trim().to_string()
        };
        let moved = git(&[
            "commit-tree",
            "-p",
            "refs/heads/main",
            "-m",
            "Merge another change",
            "refs/heads/main^{tree}",
        ]);
        git(&["update-ref", "refs/heads/main", &moved]);
        moved
    }

    /// The prompts of the fake harnesses' launches of `role` so far.
    fn prompts(&self, role: &str) -> Vec<Value> {
        fs::read_to_string(self.world.state.join("journal.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a journal line is JSON"))
            .filter(|launch| {
                launch["prompt"]
                    .as_str()
                    .is_some_and(|prompt| prompt.contains(&format!("- role: {role}\n")))
            })
            .collect()
    }

    /// The commit a branch of the forge's `weforge` repository points at.
    fn forge_branch(&self, branch: &str) -> String {
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(self.world.forge.git_dir(WEFORGE_RID))
            .args(["rev-parse", &format!("refs/heads/{branch}")])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git runs");
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout).trim().to_string()
    }

    fn worktree(&self, issue: &str) -> PathBuf {
        self.world
            .work
            .join("worktrees")
            .join("weforge")
            .join(&issue[..7])
    }

    /// The world's configuration with `checks` as the repository's checks,
    /// run with `sh` on the works' `PATH`.
    fn with_checks(&self, checks: &[&str]) -> PathBuf {
        let sh = fs::canonicalize("/bin/sh").expect("a shell is installed");
        let link = self.world.bin.join("sh");
        if !link.exists() {
            std::os::unix::fs::symlink(sh, link).expect("sh on the private PATH");
        }
        let git_dir = self.world.forge.git_dir(WEFORGE_RID);
        let checks: Vec<String> = checks
            .iter()
            .map(|check| check.replace("{bare}", &git_dir.display().to_string()))
            .collect();
        let state = self.world.state.display().to_string();
        self.world.config_with(|table| {
            let repository = &mut table["repositories"][0];
            repository["checks"] = toml::Value::Array(
                checks
                    .iter()
                    .map(|check| {
                        toml::Value::Array(vec!["sh".into(), "-c".into(), check.as_str().into()])
                    })
                    .collect(),
            );
            let mut env = toml::Table::new();
            for name in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
                env.insert(name.to_string(), "Operator".into());
            }
            for name in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
                env.insert(name.to_string(), "operator@example.org".into());
            }
            env.insert("STATE".to_string(), state.as_str().into());
            repository["check_env"] = toml::Value::Table(env);
        })
    }
}

/// A check that puts a new commit on the forge's `main`, once when `once`.
fn moving_check(once: bool) -> String {
    let mv = "c=$(git --git-dir={bare} commit-tree -p refs/heads/main -m 'Move main' \
              'refs/heads/main^{tree}') && git --git-dir={bare} update-ref refs/heads/main \"$c\"";
    if once {
        format!("test -e \"$STATE/moved\" || {{ {mv} && : > \"$STATE/moved\"; }}")
    } else {
        mv.to_string()
    }
}

#[test]
fn a_routine_issue_is_implemented_reviewed_merged_and_resolved() {
    let s = setup();
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [accept(&issue)],
    }));
    let today = s.today();

    s.run(today, 0);

    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Resolved);
    let execution = record.execution.clone().expect("an execution");
    assert_eq!(execution.step, Step::Done);
    let patch = execution.patch.expect("a patch");
    let commit = execution.merged_commit.expect("a merged commit");
    let state = s.rad.patch(WEFORGE_RID, &patch).unwrap();
    assert!(
        matches!(&state.status, PatchStatus::Merged { commit: merged, .. } if *merged == commit),
        "{:?}",
        state.status
    );
    assert_eq!(s.forge_branch("main"), commit);
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    assert_eq!(shown.state, IssueState::Solved);
    assert_eq!(
        shown.comments.last().map(|comment| comment.body.as_str()),
        Some(format!("Resolved by patch {patch}, merged as {commit}.").as_str())
    );
    let journal = s.journal(today);
    assert_eq!(journal.completions.len(), 1, "{:?}", journal.completions);
    let completion = &journal.completions[0];
    assert_eq!(
        (
            completion.issue.as_str(),
            completion.patch.as_str(),
            completion.commit.as_str()
        ),
        (issue.as_str(), patch.as_str(), commit.as_str())
    );
    assert_eq!(completion.delivery, "merged, no delivery procedure");
    assert!(completion.audited);
    let roles: Vec<&str> = journal.launches.iter().map(|l| l.role.as_str()).collect();
    assert_eq!(roles, ["triage", "implement", "ship"]);
    assert!(journal.unfinished.is_empty(), "{:?}", journal.unfinished);

    let implemented = s.prompts("implement");
    let prompt = implemented[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("- issue: {issue}\n")), "{prompt}");
    assert!(
        prompt.contains(&format!("Resolves issue {issue}.")),
        "{prompt}"
    );
    assert_eq!(
        implemented[0]["cwd"],
        s.worktree(&issue).display().to_string()
    );
    let ship = s.prompts("ship");
    let prompt = ship[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("- patch: {patch}\n")), "{prompt}");
    let method = s.world.root().join("method");
    for skill in [
        method.join("skills/ship/SKILL.md"),
        method.join("skills/radicle/SKILL.md"),
        method.join("skills/reshape/SKILL.md"),
    ] {
        let line = format!(
            "Before acting, read the following required skill completely from its absolute \
             SKILL.md path and follow it: {}\n",
            skill.display()
        );
        assert!(
            prompt.starts_with("Before acting") && prompt.contains(&line),
            "{prompt}"
        );
    }
    assert_eq!(
        prompt
            .lines()
            .filter(|line| line.starts_with("Before acting, read the following required skill"))
            .count(),
        3,
        "{prompt}",
    );
    assert!(!prompt.contains("{{method_skill}}"), "{prompt}");
    for prompt in [&implemented[0]["prompt"], &ship[0]["prompt"]] {
        let prompt = prompt.as_str().unwrap();
        assert!(!prompt.contains("/var/empty"), "{prompt}");
        assert!(prompt.contains("`rad issue`, `rad id` and `rad cob` writes are refused"));
    }
    assert!(!s.worktree(&issue).exists());
}

#[test]
fn a_patch_touching_a_routed_path_leaves_the_patch_open_and_escalates() {
    let s = setup();
    let issue = s.issue(1);
    let main = s.forge_branch("main");
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "contracts/registry.md")],
    }));
    let today = s.today();

    s.run(today, 1);

    let patch = s.patch(&issue);
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    assert_eq!(
        s.rad.patch(WEFORGE_RID, &patch).unwrap().status,
        PatchStatus::Open
    );
    assert_eq!(s.forge_branch("main"), main);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.issue.as_deref(), Some(issue.as_str()));
    assert_eq!(escalation.patch.as_deref(), Some(patch.as_str()));
    assert!(
        escalation.decision.contains(&patch) && escalation.decision.contains(&issue),
        "{}",
        escalation.decision
    );
    assert!(
        escalation.evidence.contains("contracts/registry.md"),
        "{}",
        escalation.evidence
    );
    let record = s.record(&issue);
    assert_eq!(record.status, RecordStatus::Open);
    let prior = record
        .prior
        .last()
        .expect("the routine judgment moved to prior");
    assert!(matches!(prior.outcome, Outcome::Routine { .. }));
    assert!(matches!(prior.invalidated_by, Invalidation::Failure { .. }));
    assert!(s.prompts("ship").is_empty());
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains(&patch) && unfinished.contains(&escalation.id),
        "{unfinished}"
    );
    assert!(!s.worktree(&issue).exists());
}

#[test]
fn a_rejecting_review_relaunches_the_implementer_once_in_the_same_worktree() {
    let s = setup();
    let issue = s.issue(1);
    let message = "Name the loop in the README's first line.";
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "README.md"), repair(&issue, "README.md")],
        "ship": [reject(&issue, message), accept(&issue)],
    }));
    let today = s.today();

    s.run(today, 0);

    let implemented = s.prompts("implement");
    assert_eq!(implemented.len(), 2, "{implemented:?}");
    assert_eq!(implemented[0]["cwd"], implemented[1]["cwd"]);
    let patch = s.patch(&issue);
    let repair = implemented[1]["prompt"].as_str().unwrap();
    assert!(repair.contains(message), "{repair}");
    assert!(repair.contains(&format!("- patch: {patch}\n")), "{repair}");
    assert_eq!(s.prompts("ship").len(), 2);
    let record = s.record(&issue);
    let execution = record.execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.review_rejections, 1);
    let state = s.rad.patch(WEFORGE_RID, &patch).unwrap();
    assert_eq!(state.revisions.len(), 2);
    assert_eq!(s.forge_branch("main"), state.latest().head);
}

#[test]
fn a_second_rejection_escalates_naming_the_patch_and_the_review() {
    let s = setup();
    let issue = s.issue(1);
    let second = "The README still does not name the loop.";
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "README.md"), repair(&issue, "README.md")],
        "ship": [reject(&issue, "Name the loop."), reject(&issue, second)],
    }));
    let main = s.forge_branch("main");
    let today = s.today();

    s.run(today, 1);

    assert_eq!(s.prompts("implement").len(), 2);
    assert_eq!(s.prompts("ship").len(), 2);
    let patch = s.patch(&issue);
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch.as_deref(), Some(patch.as_str()));
    assert_eq!(escalation.issue.as_deref(), Some(issue.as_str()));
    assert!(
        escalation.evidence.contains(second),
        "{}",
        escalation.evidence
    );
    assert_eq!(
        s.rad.patch(WEFORGE_RID, &patch).unwrap().status,
        PatchStatus::Open
    );
    assert_eq!(s.forge_branch("main"), main);
}

#[test]
fn a_failing_check_gets_one_repair_and_a_second_failure_escalates() {
    // The repair adds the file the check looks for, and the patch merges.
    let s = setup();
    let config = s.with_checks(&["test -f ok"]);
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "README.md"), repair(&issue, "ok")],
        "ship": [accept(&issue), accept(&issue)],
    }));
    let today = s.today();

    s.run_with(&config, today, 0);

    let implemented = s.prompts("implement");
    assert_eq!(implemented.len(), 2);
    let repair_prompt = implemented[1]["prompt"].as_str().unwrap();
    assert!(
        repair_prompt.contains("sh -c test -f ok"),
        "{repair_prompt}"
    );
    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.check_failures, 1);

    // The repair misses it again: the patch is left open and escalated.
    let s = setup();
    let config = s.with_checks(&["test -f fixed"]);
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "README.md"), repair(&issue, "other.md")],
        "ship": [accept(&issue), accept(&issue)],
    }));
    let main = s.forge_branch("main");

    s.run_with(&config, today, 1);

    let patch = s.patch(&issue);
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch.as_deref(), Some(patch.as_str()));
    assert!(
        escalation.decision.contains("sh -c test -f fixed") && escalation.decision.contains(&patch),
        "{}",
        escalation.decision
    );
    assert_eq!(s.forge_branch("main"), main);
    assert_eq!(
        s.rad.patch(WEFORGE_RID, &patch).unwrap().status,
        PatchStatus::Open
    );
}

#[test]
fn a_moved_target_sends_the_patch_back_to_ship_once() {
    let s = setup();
    let config = s.with_checks(&[&moving_check(true)]);
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [accept(&issue), rebase_and_accept(&issue)],
    }));
    let today = s.today();

    s.run_with(&config, today, 0);

    let ship = s.prompts("ship");
    assert_eq!(ship.len(), 2);
    let rebase = ship[1]["prompt"].as_str().unwrap();
    assert!(
        rebase.contains("a rebase onto the moved target"),
        "{rebase}"
    );
    assert!(!ship[0]["prompt"].as_str().unwrap().contains("moved target"));
    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.target_moves, 1);
    let commit = execution.merged_commit.expect("a merged commit");
    assert_eq!(s.forge_branch("main"), commit);
    let state = s
        .rad
        .patch(WEFORGE_RID, &execution.patch.expect("a patch"))
        .unwrap();
    assert_eq!(state.revisions.len(), 2);
    assert_eq!(state.latest().head, commit);
}

#[test]
fn a_second_move_leaves_the_patch_open_for_the_next_run() {
    let s = setup();
    let config = s.with_checks(&[&moving_check(false)]);
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [accept(&issue), rebase_and_accept(&issue)],
    }));
    let today = s.today();

    s.run_with(&config, today, 1);

    assert_eq!(s.prompts("ship").len(), 2);
    let record = s.record(&issue);
    let execution = record.execution.expect("an execution");
    assert_eq!(execution.step, Step::Merge);
    assert_eq!(execution.target_moves, 2);
    let patch = execution.patch.expect("a patch");
    assert_eq!(
        s.rad.patch(WEFORGE_RID, &patch).unwrap().status,
        PatchStatus::Open
    );
    assert_eq!(record.status, RecordStatus::Open);
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains("moved again") && unfinished.contains(&patch),
        "{unfinished}"
    );
}

#[test]
fn the_cap_bounds_executions_per_run_oldest_first() {
    let s = setup();
    let config = s.world.config_with(|table| {
        table["run"]["execution_cap"] = 1.into();
    });
    let older = s.issue(1);
    let newer = s.issue(2);
    s.world.plan(json!({
        "triage": [triage_routine(&[&older, &newer])],
        "implement": [implement(&older, "docs/loop.md")],
        "ship": [accept(&older)],
    }));
    let today = s.today();

    s.run_with(&config, today, 0);

    assert!(s.record(&older).judged_at < s.record(&newer).judged_at);
    assert_eq!(s.execution_step(&older), Step::Done);
    assert_eq!(s.record(&newer).execution, None);
    assert_eq!(s.prompts("implement").len(), 1);
    let notes = s.execute_notes(today);
    assert!(notes.contains("1 more routine issues wait"), "{notes}");
}

#[test]
fn a_stopped_implementer_is_listed_unfinished_and_resumed_from_its_patch() {
    let s = setup();
    let short_timeout = s.world.config_with(|table| {
        table["run"]["worker_timeout_minutes"] = 1.into();
    });
    let issue = s.issue(1);
    let pushed = json!([
        commit("docs/loop.md", "The loop is called docket.\n"),
        {"push_patch": {
            "title": "Name the loop",
            "description": format!("Resolves issue {issue}.\n\nThe README names the loop.")
        }},
        {"wait_for": "release"},
    ]);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [pushed],
    }));
    let today = s.today();

    // The worker pushes its patch and is stopped at its timeout.
    s.run_with(&short_timeout, today, 1);

    assert_eq!(s.execution_step(&issue), Step::Stopped);
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains("stopped at its timeout"),
        "{unfinished}"
    );
    let patches = s.rad.patch_ids(WEFORGE_RID).unwrap();
    assert_eq!(patches.len(), 1);

    // The next run continues from the open patch: no implementation launch.
    s.world.plan(json!({"ship": [accept(&issue)]}));
    s.run(today + Duration::days(1), 0);

    assert_eq!(s.prompts("implement").len(), 1);
    assert_eq!(s.prompts("ship").len(), 1);
    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.patch.as_deref(), Some(patches[0].as_str()));
    assert_eq!(s.rad.patch_ids(WEFORGE_RID).unwrap(), patches);
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Solved
    );
}

#[test]
fn a_not_routine_report_escalates_without_a_patch() {
    let s = setup();
    let issue = s.issue(1);
    let reason = "Naming the loop changes the configuration file format.";
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [[outcome(&issue, &json!({"kind": "not_routine", "reason": reason}))]],
    }));
    let today = s.today();

    s.run(today, 0);

    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch, None);
    assert_eq!(escalation.issue.as_deref(), Some(issue.as_str()));
    assert!(
        escalation.evidence.contains(reason),
        "{}",
        escalation.evidence
    );
    let record = s.record(&issue);
    let prior = record
        .prior
        .last()
        .expect("the routine judgment moved to prior");
    assert!(matches!(prior.outcome, Outcome::Routine { .. }));
    assert!(s.prompts("ship").is_empty());
    assert!(s.rad.patch_ids(WEFORGE_RID).unwrap().is_empty());
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Open
    );
}

#[test]
fn no_launch_begins_past_the_deadline() {
    let s = setup();
    let config = s.world.config_with(|table| {
        table["run"]["deadline_hours"] = 0.into();
    });
    let issue = s.issue(1);
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    let head = s
        .rad
        .issue_history(WEFORGE_RID, &issue)
        .unwrap()
        .head()
        .to_string();
    s.ledger
        .write_triage(&TriageRecord {
            format_version: FORMAT_VERSION,
            rid: WEFORGE_RID.to_string(),
            issue: issue.clone(),
            title: shown.title,
            author: shown.author,
            judged_at: time::OffsetDateTime::now_utc(),
            history_head: head,
            outcome: Some(Outcome::Routine {
                acceptance: "The README names the loop.".to_string(),
            }),
            evidence: "Read the issue.".to_string(),
            prior: Vec::new(),
            writes: Vec::new(),
            execution: None,
            follow_ups: Vec::new(),
            status: RecordStatus::Open,
            standing_listed: None,
        })
        .unwrap();
    s.world
        .plan(json!({"implement": [implement(&issue, "docs/loop.md")]}));
    let today = s.today();

    s.run_with(&config, today, 1);

    assert!(s.prompts("implement").is_empty());
    assert!(s.journal(today).launches.is_empty());
    assert_eq!(s.record(&issue).execution, None);
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains("the deadline passed before execute"),
        "{unfinished}"
    );
}

#[test]
fn the_closing_comment_names_the_patch_and_the_merged_commit() {
    let s = setup();
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [accept(&issue)],
    }));
    let today = s.today();

    s.run(today, 0);

    let record = s.record(&issue);
    let execution = record.execution.clone().expect("an execution");
    let patch = execution.patch.expect("a patch");
    let commit = execution.merged_commit.expect("a merged commit");
    let shown = s.rad.issue(WEFORGE_RID, &issue).unwrap();
    let mine: Vec<&str> = shown
        .comments
        .iter()
        .filter(|comment| comment.author == DID)
        .map(|comment| comment.body.as_str())
        .collect();
    assert_eq!(
        mine,
        [format!("Resolved by patch {patch}, merged as {commit}.").as_str()]
    );
    assert_eq!(record.writes.len(), 1);
    assert_eq!(
        record.writes[0].kind,
        WriteKind::Resolved {
            patch: patch.clone(),
            commit: commit.clone()
        }
    );
    let head = s
        .rad
        .issue_history(WEFORGE_RID, &issue)
        .unwrap()
        .head()
        .to_string();
    assert_eq!(record.history_head, head);

    // The next run neither writes again nor takes the closing write for a
    // change to the issue.
    s.run(today + Duration::days(1), 0);
    assert_eq!(s.rad.issue(WEFORGE_RID, &issue).unwrap().comments.len(), 1);
    let again = s.record(&issue);
    assert_eq!(again.writes, record.writes);
    assert_eq!(again.status, RecordStatus::Resolved);
}

#[test]
fn a_follow_up_is_opened_once_as_an_issue_naming_its_source() {
    let s = setup();
    let issue = s.issue(1);
    let mut launch = implement(&issue, "docs/loop.md");
    launch[2]["arguments"]["follow_ups"] = json!([{
        "title": "Document the loop's name in the guide",
        "description": "The guide still calls the loop by its old name."
    }]);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [launch],
        "ship": [accept(&issue)],
    }));
    let today = s.today();

    s.run(today, 0);

    let record = s.record(&issue);
    let patch = s.patch(&issue);
    assert_eq!(record.follow_ups.len(), 1);
    let opened = record.follow_ups[0].opened_as.clone().expect("opened");
    let follow_up = s.rad.issue(WEFORGE_RID, &opened).unwrap();
    assert_eq!(follow_up.title, "Document the loop's name in the guide");
    assert!(
        follow_up.body.contains(&issue) && follow_up.body.contains(&patch),
        "{}",
        follow_up.body
    );
    let issues = s.rad.issue_ids(WEFORGE_RID).unwrap();
    assert_eq!(issues.len(), 2);

    // The next run triages the new issue and opens nothing again.
    s.world.plan(json!({"triage": [[{
        "call": "file_triage",
        "arguments": {
            "issue": opened,
            "outcome": {"kind": "escalate", "decision": "Whether to rename the guide.", "options": []},
            "evidence": "Read the issue."
        }
    }]]}));
    s.run(today + Duration::days(1), 0);
    assert_eq!(s.rad.issue_ids(WEFORGE_RID).unwrap(), issues);
    assert_eq!(s.record(&issue).follow_ups, record.follow_ups);
}

#[test]
fn a_declared_base_cannot_hide_a_routed_change_from_static_routing() {
    let s = setup();
    let issue = s.issue(1);
    let main = s.forge_branch("main");
    // The routed change sits in a commit the patch declares as its base.
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [[
            commit("contracts/registry.md", "A new contract.\n"),
            commit("docs/loop.md", "The loop is called docket.\n"),
            {"push_patch": {
                "title": "Name the loop",
                "description": format!("Resolves issue {issue}."),
                "base": "HEAD~1"
            }},
            outcome(&issue, &json!({"kind": "patch", "patch": "$PATCH", "head": "0".repeat(40)})),
        ]],
    }));
    let today = s.today();

    s.run(today, 1);

    let patch = s.patch(&issue);
    let state = s.rad.patch(WEFORGE_RID, &patch).unwrap();
    assert_ne!(
        state.latest().base,
        main,
        "the declared base is not the target"
    );
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch.as_deref(), Some(patch.as_str()));
    assert!(
        escalation.evidence.contains("contracts/registry.md"),
        "{}",
        escalation.evidence
    );
    assert!(s.prompts("ship").is_empty());
    assert_eq!(s.forge_branch("main"), main);
}

#[test]
fn an_implementers_own_review_does_not_stand_for_the_ship_review() {
    let s = setup();
    let issue = s.issue(1);
    let main = s.forge_branch("main");
    let mut launch = implement(&issue, "docs/loop.md");
    let report = launch[2].clone();
    launch[2] = json!({"review": "accept", "message": "My own change looks right."});
    launch
        .as_array_mut()
        .expect("a launch is a list")
        .push(report);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [launch],
        "ship": [accept(&issue)],
    }));
    let today = s.today();

    s.run(today, 1);

    // The ship worker is launched all the same, and the review it cannot add
    // beside the implementer's leaves nothing to merge.
    assert_eq!(s.prompts("ship").len(), 1);
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert!(
        escalation.evidence.contains("no ship launch made"),
        "{}",
        escalation.evidence
    );
    assert_eq!(escalation.patch.as_deref(), Some(s.patch(&issue).as_str()));
    assert_eq!(s.forge_branch("main"), main);
}

#[test]
fn a_patch_a_failed_implementer_pushed_is_named_and_never_taken_up_again() {
    let s = setup();
    let issue = s.issue(1);
    // The worker reaches its tool server, so its crashes are its own.
    let pushed_then_crashed = json!([
        {"call": "file_triage", "arguments": {}},
        commit("docs/loop.md", "The loop is called docket.\n"),
        {"push_patch": {
            "title": "Name the loop",
            "description": format!("Resolves issue {issue}.")
        }},
        {"exit": 1},
    ]);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [pushed_then_crashed, [{"exit": 1}]],
    }));
    let today = s.today();

    s.run(today, 1);

    let first = s.rad.patch_ids(WEFORGE_RID).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(s.patch(&issue), first[0]);
    assert_eq!(s.execution_step(&issue), Step::Escalated);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch.as_deref(), Some(first[0].as_str()));
    assert!(
        escalation.decision.contains(&first[0]),
        "{}",
        escalation.decision
    );

    // The operator withdraws the escalation; the issue, judged routine again,
    // gets a fresh execution and a new patch, and the old one stays open.
    let answers = s.ledger.root().join("escalations").join(&escalation.id);
    fs::create_dir_all(&answers).unwrap();
    fs::write(answers.join("answer-1.md"), "decision: withdraw\n").unwrap();
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/other.md")],
        "ship": [accept(&issue)],
    }));
    s.run(today + Duration::days(1), 0);

    assert_eq!(s.prompts("implement").len(), 3);
    let second = s.patch(&issue);
    assert_ne!(second, first[0]);
    assert_eq!(s.execution_step(&issue), Step::Done);
    assert_eq!(
        s.rad.patch(WEFORGE_RID, &first[0]).unwrap().status,
        PatchStatus::Open
    );
}

#[test]
fn a_merge_left_unconfirmed_reaches_its_closing_write_after_the_target_moves_on() {
    let s = setup();
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [accept(&issue)],
    }));
    let today = s.today();
    let main = s.forge_branch("main");
    let bare = s.world.forge.git_dir(WEFORGE_RID);
    // Once main has moved, the forge cannot be read for patches: the push
    // lands and the read-back that would confirm it fails.
    let busy_after_the_push = format!(
        "[ \"$1 $2\" = \"cob show\" ] && [ \"$6\" = xyz.radicle.patch ] && \
         [ \"$(git --git-dir={} rev-parse refs/heads/main)\" != {main} ] && \
         {{ echo '✗ Error: the forge is busy'; exit 1; }}",
        bare.display()
    );

    s.run_scripted(&busy_after_the_push, today, 1);

    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Merge);
    let reviewed = execution.reviewed_revision.expect("a reviewed revision");
    let patch = execution.patch.expect("a patch");
    let head = s
        .rad
        .patch(WEFORGE_RID, &patch)
        .unwrap()
        .revisions
        .into_iter()
        .find(|revision| revision.id == reviewed)
        .expect("the reviewed revision")
        .head;
    assert_eq!(s.forge_branch("main"), head);
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Open
    );

    // Another delegate merges on top before the next run.
    let moved = s.move_main();
    let tomorrow = today + Duration::days(1);
    s.run(tomorrow, 0);

    let record = s.record(&issue);
    let execution = record.execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.merged_commit.as_deref(), Some(head.as_str()));
    assert_eq!(record.status, RecordStatus::Resolved);
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Solved
    );
    assert_eq!(s.forge_branch("main"), moved);
    assert_eq!(s.prompts("ship").len(), 1);
    assert_eq!(s.journal(tomorrow).completions.len(), 1);
    assert!(
        s.ledger.escalations().unwrap().is_empty(),
        "{:?}",
        s.ledger.escalations()
    );
}

#[test]
fn a_ship_launch_whose_harness_never_started_its_tool_server_leaves_the_issue_at_the_review() {
    let s = setup();
    let issue = s.issue(1);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")],
        "ship": [[{"exit": 1}], [{"exit": 1}]],
    }));
    let today = s.today();
    let main = s.forge_branch("main");

    s.run(today, 1);

    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Ship);
    assert_eq!(execution.ship_launch, None);
    assert!(matches!(
        s.record(&issue).outcome,
        Some(Outcome::Routine { .. })
    ));
    assert!(s.ledger.escalations().unwrap().is_empty());
    let line = format!(
        "weforge {}: the ship launch for issue {issue} came to no result of its own: the worker \
         exited with status 1; the tool server was never initialized; the issue stays at the \
         review, and nothing is escalated",
        &issue[..7]
    );
    assert!(
        s.journal(today).unfinished.contains(&line),
        "{:?}",
        s.journal(today).unfinished
    );
    let briefing = fs::read_to_string(
        s.ledger
            .root()
            .join("briefings")
            .join(format!("{}.md", day(today))),
    )
    .expect("the briefing");
    let unfinished = &briefing[briefing.find("## 4. Unfinished work").expect("section 4")..];
    assert!(unfinished.contains(&line), "{briefing}");
    assert_eq!(s.forge_branch("main"), main);

    // Once the harness starts again, the review goes on.
    s.world.plan(json!({"ship": [accept(&issue)]}));
    s.run(today + Duration::days(1), 0);
    assert_eq!(s.execution_step(&issue), Step::Done);
    assert_eq!(s.prompts("implement").len(), 1);
}

#[test]
fn an_implementation_served_by_another_model_is_repaired_and_not_escalated() {
    let s = setup();
    let issue = s.issue(1);
    let mut served_elsewhere = implement(&issue, "docs/loop.md");
    served_elsewhere
        .as_array_mut()
        .expect("a launch is a list")
        .insert(0, json!({"served_model": "some-other-model"}));
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [served_elsewhere],
    }));
    let today = s.today();

    s.run(today, 1);

    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Implement);
    let patch = execution
        .patch
        .expect("the launch's patch is the execution's");
    assert!(s.ledger.escalations().unwrap().is_empty());
    assert!(s.prompts("ship").is_empty());
    let unfinished = s.journal(today).unfinished.join("\n");
    assert!(
        unfinished.contains("the implementation launch for issue")
            && unfinished.contains("the harness served some-other-model")
            && unfinished.contains("nothing is escalated"),
        "{unfinished}"
    );

    // The next launch, served the right model, repairs the same patch.
    s.world.plan(json!({
        "implement": [repair(&issue, "docs/loop.md")],
        "ship": [accept(&issue)],
    }));
    s.run(today + Duration::days(1), 0);

    let prompts = s.prompts("implement");
    assert_eq!(prompts.len(), 2);
    let repair = prompts[1]["prompt"].as_str().expect("a prompt");
    assert!(
        repair.contains(&format!("- patch: {patch}\n"))
            && repair.contains("came to no result of its own: the harness served some-other-model"),
        "{repair}"
    );
    assert_eq!(s.execution_step(&issue), Step::Done);
    assert_eq!(s.rad.patch_ids(WEFORGE_RID).unwrap(), [patch]);
}

#[test]
fn a_reviewed_patch_goes_back_to_the_review_when_its_issue_changes_and_is_judged_routine_again() {
    let s = setup();
    let issue = s.issue(1);
    let main = s.forge_branch("main");
    let today = s.today();
    let config = s.stop_before_the_merge(&issue, today);
    let patch = s.patch(&issue);
    assert_eq!(s.forge_branch("main"), main);

    s.comment(&issue, "The README must also name the ledger.");
    let reshape_and_accept = {
        let mut actions = vec![
            commit(
                "docs/loop.md",
                "The loop is called docket; its ledger is the ledger.\n",
            ),
            json!({"push_revision": "$PATCH"}),
        ];
        actions.extend(review(
            &issue,
            "accept",
            "The change resolves the issue as it stands.",
        ));
        Value::Array(actions)
    };
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "ship": [reshape_and_accept],
    }));
    let tomorrow = today + Duration::days(1);
    s.run_with(&config, tomorrow, 0);

    let ship = s.prompts("ship");
    assert_eq!(
        ship.len(),
        2,
        "the patch is reviewed again before it merges"
    );
    let again = ship[1]["prompt"].as_str().expect("a prompt");
    assert!(
        again.contains("## This launch: a review on a new revision"),
        "{again}"
    );
    assert!(!again.contains("moved target"), "{again}");
    let record = s.record(&issue);
    assert!(matches!(
        record.prior.last().map(|prior| &prior.invalidated_by),
        Some(Invalidation::OtherIdentity { .. })
    ));
    let execution = record.execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(execution.patch.as_deref(), Some(patch.as_str()));
    let state = s.rad.patch(WEFORGE_RID, &patch).unwrap();
    assert_eq!(state.revisions.len(), 2);
    assert_eq!(s.forge_branch("main"), state.latest().head);
    assert_eq!(execution.merged_commit, Some(state.latest().head.clone()));
}

#[test]
fn an_execution_ends_naming_its_patch_when_its_changed_issue_is_judged_not_routine() {
    let s = setup();
    let issue = s.issue(1);
    let main = s.forge_branch("main");
    let today = s.today();
    let config = s.stop_before_the_merge(&issue, today);
    let patch = s.patch(&issue);

    s.comment(&issue, "This changes the configuration format after all.");
    s.world.plan(json!({"triage": [[{
        "call": "file_triage",
        "arguments": {
            "issue": issue,
            "outcome": {
                "kind": "escalate",
                "decision": "Whether the configuration format may change.",
                "options": ["Answer routine to go ahead."]
            },
            "evidence": "The new comment asks for a format change."
        }
    }]]}));
    let tomorrow = today + Duration::days(1);
    s.run_with(&config, tomorrow, 1);

    assert_eq!(s.execution_step(&issue), Step::Ended);
    let escalation = s.escalation(&issue);
    assert_eq!(escalation.patch.as_deref(), Some(patch.as_str()));
    let line = format!(
        "weforge {}: the issue changed and was escalated as {}, so its execution ended at the \
         review; patch {patch} is left open",
        &issue[..7],
        escalation.id
    );
    assert!(
        s.journal(tomorrow).unfinished.contains(&line),
        "{:?}",
        s.journal(tomorrow).unfinished
    );
    assert_eq!(s.forge_branch("main"), main);
    assert_eq!(s.prompts("ship").len(), 1);
    assert!(!s.worktree(&issue).exists());

    // A routine answer cannot send the old patch on to its merge.
    let answers = s.ledger.root().join("escalations").join(&escalation.id);
    fs::create_dir_all(&answers).unwrap();
    fs::write(
        answers.join("answer-1.md"),
        "decision: routine\n\nThe README names the loop.\n",
    )
    .unwrap();
    s.world.plan(json!({}));
    s.run_with(&config, tomorrow + Duration::days(1), 0);

    assert!(matches!(
        s.ledger.escalation(&escalation.id).unwrap().unwrap().status,
        docket::ledger::records::EscalationStatus::Unreadable { .. }
    ));
    assert_eq!(s.execution_step(&issue), Step::Ended);
    assert_eq!(s.forge_branch("main"), main);
}

#[test]
fn a_patch_pushed_before_a_signal_is_recorded_and_continued_after_a_new_judgment() {
    let s = setup();
    let issue = s.issue(1);
    let pushed_then_held = json!([
        commit("docs/loop.md", "The loop is called docket.\n"),
        {"push_patch": {
            "title": "Name the loop",
            "description": format!("Resolves issue {issue}.\n\nThe README names the loop.")
        }},
        {"wait_for": "release"},
    ]);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [pushed_then_held],
    }));
    let today = s.today();

    let output = s.run_signalled(
        &s.world.config,
        today,
        || !s.rad.patch_ids(WEFORGE_RID).unwrap().is_empty(),
        || {},
    );

    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
    let patches = s.rad.patch_ids(WEFORGE_RID).unwrap();
    assert_eq!(patches.len(), 1);
    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.patch.as_deref(), Some(patches[0].as_str()));
    assert_eq!(execution.step, Step::Routing);

    // The issue changes and is judged routine again: the pushed patch is
    // continued, and no second one is opened.
    s.comment(&issue, "Please keep it short.");
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "ship": [accept(&issue)],
    }));
    s.run(today + Duration::days(1), 0);

    assert_eq!(s.prompts("implement").len(), 1);
    assert_eq!(s.rad.patch_ids(WEFORGE_RID).unwrap(), patches);
    assert_eq!(s.execution_step(&issue), Step::Done);
    assert_eq!(s.patch(&issue), patches[0]);
}

#[test]
fn a_merge_past_the_deadline_still_lands_and_gets_its_closing_write() {
    let s = setup();
    let issue = s.issue(1);
    let today = s.today();
    s.stop_before_the_merge(&issue, today);
    let reviewed = s
        .record(&issue)
        .execution
        .expect("an execution")
        .reviewed_revision
        .expect("a reviewed revision");
    let state = s.rad.patch(WEFORGE_RID, &s.patch(&issue)).unwrap();
    let head = state
        .revisions
        .iter()
        .find(|revision| revision.id == reviewed)
        .expect("the reviewed revision")
        .head
        .clone();

    // A run of a long-past day is past its deadline from the start.
    let long_ago = Date::parse("2020-01-01", DATE_FORMAT).expect("a date");
    s.run(long_ago, 1);

    assert!(s.journal(long_ago).launches.is_empty());
    assert!(
        s.journal(long_ago)
            .unfinished
            .contains(&"the deadline passed before execute; no launches were made".to_string())
    );
    let execution = s.record(&issue).execution.expect("an execution");
    assert_eq!(execution.step, Step::Done);
    assert_eq!(s.forge_branch("main"), head);
    assert_eq!(
        s.rad.issue(WEFORGE_RID, &issue).unwrap().state,
        IssueState::Solved
    );
}

#[test]
fn a_follow_up_opened_without_a_recorded_id_is_not_opened_again() {
    let s = setup();
    let issue = s.issue(1);
    let mut launch = implement(&issue, "docs/loop.md");
    launch[2]["arguments"]["follow_ups"] = json!([{
        "title": "Document the loop's name in the guide",
        "description": "The guide still calls the loop by its old name."
    }]);
    s.world.plan(json!({
        "triage": [triage_routine(&[&issue])],
        "implement": [launch],
        "ship": [accept(&issue)],
    }));
    let today = s.today();
    // The forge opens each issue but prints no id the works can read.
    let unreadable_open = "[ \"$1 $2\" = \"issue open\" ] && \
                           { \"$RAD\" \"$@\" > /dev/null; echo 'opened'; exit 0; }";

    s.run_scripted(unreadable_open, today, 1);

    let issues = s.rad.issue_ids(WEFORGE_RID).unwrap();
    assert_eq!(issues.len(), 2, "the follow-up is opened once");
    let opened = issues
        .iter()
        .find(|id| **id != issue)
        .expect("the follow-up's issue");
    let record = s.record(&issue);
    assert_eq!(record.follow_ups[0].opened_as.as_ref(), Some(opened));
    assert_eq!(s.execution_step(&issue), Step::Done);
}

/// A routine judgment from the preceding day, before any implementation.
fn routine_record(s: &Setup, issue: &str) -> TriageRecord {
    let shown = s.rad.issue(WEFORGE_RID, issue).expect("the issue reads");
    TriageRecord {
        format_version: FORMAT_VERSION,
        rid: WEFORGE_RID.to_string(),
        issue: issue.to_string(),
        title: shown.title,
        author: shown.author,
        judged_at: time::OffsetDateTime::now_utc() - Duration::days(1),
        history_head: s
            .rad
            .issue_history(WEFORGE_RID, issue)
            .expect("the history reads")
            .head()
            .to_string(),
        outcome: Some(Outcome::Routine {
            acceptance: "The README names the loop.".to_string(),
        }),
        evidence: "Read the issue.".to_string(),
        prior: Vec::new(),
        writes: Vec::new(),
        execution: None,
        follow_ups: Vec::new(),
        status: RecordStatus::Open,
        standing_listed: None,
    }
}

#[test]
fn a_routine_record_whose_issue_is_now_labelled_sub_issue_is_not_executed() {
    let s = setup();
    let issue = s.issue(1);
    let today = s.today();
    let before = routine_record(&s, &issue);
    s.ledger.write_triage(&before).unwrap();
    assert!(matches!(before.outcome, Some(Outcome::Routine { .. })));
    assert_eq!(before.execution, None);
    let op = s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    s.world.plan(json!({"triage": [triage_routine(&[&issue])],
        "implement": [implement(&issue, "docs/loop.md")], "ship": [accept(&issue)]}));
    let tomorrow = today + Duration::days(1);
    let output = s.world.run(&day(tomorrow));
    assert!(s.journal(tomorrow).launches.is_empty());
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let mut expected = before.clone();
    expected.outcome = None;
    expected.status = RecordStatus::Untriaged;
    expected.prior.push(docket::ledger::records::PriorOutcome {
        judged_at: before.judged_at,
        outcome: before.outcome.unwrap(),
        invalidated_by: Invalidation::OtherIdentity { op },
    });
    assert_eq!(s.record(&issue), expected);

    // A label removal is a new outside operation and releases the record.
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": []})],
    );
    let released = tomorrow + Duration::days(1);
    s.world.plan(json!({"triage": [[{
        "call": "file_triage", "arguments": {"issue": issue,
            "outcome": {"kind": "defer", "reason": "Wait for the release.",
                "revisit": {"type": "after", "date": day(released + Duration::days(30))}},
            "evidence": "Read the released issue again."}
    }]]}));
    s.run(released, 0);
    let after = s.record(&issue);
    assert!(matches!(after.outcome, Some(Outcome::Defer { .. })));
    assert_eq!(after.status, RecordStatus::Open);
    assert_eq!(after.prior, expected.prior);
    assert_eq!(
        after.history_head,
        s.rad.issue_history(WEFORGE_RID, &issue).unwrap().head()
    );
    assert_eq!(
        s.journal(released)
            .launches
            .iter()
            .map(|l| l.role.as_str())
            .collect::<Vec<_>>(),
        vec!["triage"]
    );
}

#[test]
fn a_sub_issue_label_added_by_the_loop_blocks_execution_until_another_identity_removes_it() {
    let s = setup();
    let issue = s.issue(1);
    let today = s.today();
    let before = routine_record(&s, &issue);
    s.ledger.write_triage(&before).unwrap();
    s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        DID,
        &[json!({"type": "label", "labels": ["sub-issue"]})],
    );
    s.world
        .plan(json!({"implement": [implement(&issue, "docs/loop.md")], "ship": [accept(&issue)]}));
    let tomorrow = today + Duration::days(1);
    let output = s.world.run(&day(tomorrow));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(s.journal(tomorrow).launches.is_empty());
    assert_eq!(s.record(&issue), before);

    let removed = s.world.forge.append_op(
        WEFORGE_RID,
        &issue,
        OPERATOR_DID,
        &[json!({"type": "label", "labels": []})],
    );
    let released = tomorrow + Duration::days(1);
    s.world.plan(json!({"triage": [[{
        "call": "file_triage", "arguments": {"issue": issue,
            "outcome": {"kind": "defer", "reason": "Wait for the release.",
                "revisit": {"type": "after", "date": day(released + Duration::days(30))}},
            "evidence": "Read the released issue again."}
    }]]}));
    s.run(released, 0);
    let after = s.record(&issue);
    assert!(matches!(after.outcome, Some(Outcome::Defer { .. })));
    assert_eq!(after.prior.len(), 1);
    assert_eq!(after.prior[0].outcome, before.outcome.unwrap());
    assert_eq!(
        after.prior[0].invalidated_by,
        Invalidation::OtherIdentity { op: removed }
    );
    assert_eq!(
        after.history_head,
        s.rad.issue_history(WEFORGE_RID, &issue).unwrap().head()
    );
    assert_eq!(
        s.journal(released)
            .launches
            .iter()
            .map(|l| l.role.as_str())
            .collect::<Vec<_>>(),
        vec!["triage"]
    );
}
