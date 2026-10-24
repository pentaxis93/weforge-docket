//! Reading the forge: the real `rad` output captured in `tests/fixtures`
//! through the parsers, and the fake `rad` through the `Rad` wrapper.

mod support;

use docket::forge::{
    Issue, IssueHistory, IssueState, Limits, PatchState, PatchStatus, Rad, Verdict,
};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use support::{DID, World};

const BABBIE: &str = "did:key:z6Mkj8Xj5E73628Jhxv2JgTkhWqPod7LNqZsiw9JP5kC6JBD";
const ISSUE: &str = "2df00e70f4e5c30ed3211890c5b3d179e989b057";
const PATCH: &str = "0e3878c703bde7fe620ec1eed4c75095421d7798";

fn fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .expect("the fixture is readable")
}

fn rad(world: &World) -> Rad {
    let config = docket::config::load(&world.config).expect("the world loads");
    let mut rad = Rad::new(&config);
    rad.env.extend(world.fake_env());
    rad
}

#[test]
fn an_issue_history_parses_the_real_log_oldest_first() {
    let history = IssueHistory::parse(&fixture("issue-log.jsonl")).unwrap();
    assert_eq!(history.ops.len(), 3);
    assert_eq!(history.ops[0].id, ISSUE);
    assert_eq!(history.ops[0].actions, ["comment", "edit"]);
    assert_eq!(history.ops[1].actions, ["comment"]);
    assert_eq!(history.ops[2].actions, ["lifecycle"]);
    assert_eq!(history.head(), "d6a3ec9f2810fcdf1989c1841a2b1146aecd933c");
    assert!(history.ops.iter().all(|op| op.author == BABBIE));
    assert!(history.ops[0].timestamp < history.ops[1].timestamp);
    assert_eq!(history.ops[2].timestamp.unix_timestamp(), 1_791_821_873);
}

#[test]
fn an_empty_issue_log_is_refused() {
    let error = IssueHistory::parse("\n").unwrap_err().to_string();
    assert!(error.contains("no operations"), "{error}");
}

#[test]
fn other_identity_since_ignores_operations_by_me() {
    let log = fixture("issue-log.jsonl");
    let history = IssueHistory::parse(&log).unwrap();
    assert_eq!(history.ops_since(ISSUE).len(), 2);
    assert!(history.ops_since(history.head()).is_empty());
    assert_eq!(history.ops_since("not-an-operation").len(), 3);
    assert_eq!(history.other_identity_since(ISSUE, BABBIE), None);

    // The newest operation, the first line of the log, is by someone else.
    let other = "z6MkOtherIdentity";
    let changed = log.replacen(&BABBIE["did:key:".len()..], other, 1);
    let history = IssueHistory::parse(&changed).unwrap();
    let op = history
        .other_identity_since(&history.ops[1].id, BABBIE)
        .unwrap();
    assert_eq!(op.author, format!("did:key:{other}"));
    assert_eq!(op.id, history.head());
    assert_eq!(history.other_identity_since(history.head(), BABBIE), None);
}

#[test]
fn an_issue_parses_its_description_comments_and_state() {
    let issue = Issue::parse(ISSUE, &fixture("issue-show.json")).unwrap();
    assert_eq!(issue.id, ISSUE);
    assert_eq!(
        issue.title,
        "The seed's release build selects members it does not ship, so their changes would force registry releases"
    );
    assert_eq!(issue.state, IssueState::Solved);
    assert_eq!(issue.author, BABBIE);
    assert_eq!(issue.opened_at.unix_timestamp(), 1_791_814_304);
    assert!(issue.body.starts_with("cargo xtask check-versions freezes"));
    assert_eq!(issue.comments.len(), 1);
    assert_eq!(issue.comments[0].author, BABBIE);
    assert!(
        issue.comments[0]
            .body
            .starts_with("Resolved by patch 43ad085")
    );

    let text = issue.render();
    assert!(
        text.starts_with("# The seed's release build selects"),
        "{text}"
    );
    assert!(text.contains(&format!(
        "- Issue: {ISSUE}\n- State: solved\n- Author: {BABBIE}\n"
    )));
    assert!(text.contains("- Opened: 2026-10-12T14:11:44Z"), "{text}");
    assert!(text.contains("\n## Comment 1 by did:key:z6Mkj8"), "{text}");
}

#[test]
fn a_patch_parses_its_revisions_reviews_and_merge() {
    let patch = PatchState::parse(PATCH, &fixture("patch-show.json")).unwrap();
    assert_eq!(patch.id, PATCH);
    assert_eq!(
        patch.title,
        "Name the commit a build came from in every program's version"
    );
    assert_eq!(patch.target, "delegates");
    assert_eq!(
        patch.author,
        "did:key:z6Mkj8Xj5E73628Jhxv2JgTkhWqPod7LNqZsiw9JP5kC6JBD"
    );
    let merged = "cef2119a74c2d305928a1f82bab61bfb189c7483";
    let commit = "19141ed3137f538fad74fa9e8b4f41846525f917";
    assert_eq!(
        patch.status,
        PatchStatus::Merged {
            revision: merged.to_string(),
            commit: commit.to_string()
        }
    );

    let ids: Vec<_> = patch.revisions.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, [PATCH, merged]);
    assert!(patch.revisions[0].reviews.is_empty());
    assert!(
        patch.revisions[0]
            .description
            .starts_with("Every build of weforge")
    );
    assert_eq!(
        patch.revisions[0].description.len(),
        3211,
        "the newest edit"
    );
    assert_eq!(
        patch.revisions[0].head,
        "858337dd286c137d0f9047e2a0fb47bfd60ac75c"
    );
    assert_eq!(
        patch.revisions[0].base,
        "1b7605c69ec770223971786978f7e85225016da1"
    );

    let latest = patch.latest();
    assert_eq!(latest.id, merged);
    assert_eq!(latest.head, commit);
    assert!(latest.description.starts_with("Reshaped:"));
    assert_eq!(latest.reviews.len(), 1);
    assert_eq!(latest.reviews[0].author, BABBIE);
    assert_eq!(latest.reviews[0].verdict, Some(Verdict::Accept));
    assert!(
        latest.reviews[0]
            .summary
            .starts_with("Accepted. A documentation review")
    );

    assert_eq!(
        patch.accepted_by(BABBIE).map(|r| r.id.as_str()),
        Some(merged)
    );
    assert_eq!(patch.rejected_by(BABBIE), None);
    assert_eq!(patch.accepted_by("did:key:z6MkOther"), None);
}

#[test]
fn a_review_without_a_verdict_or_a_summary_parses() {
    let mut value: Value = serde_json::from_str(&fixture("patch-show.json")).unwrap();
    let review = &mut value["revisions"][PATCH]["reviews"]["z6MkOther"];
    *review = serde_json::json!({
        "id": "r", "author": {"id": "did:key:z6MkOther"}, "verdict": null, "summary": null,
    });
    value["revisions"][PATCH]["reviews"]["z6MkReject"] = serde_json::json!({
        "id": "s", "author": {"id": "did:key:z6MkReject"}, "verdict": "reject", "summary": [],
    });
    let patch = PatchState::parse(PATCH, &value.to_string()).unwrap();
    let reviews = &patch.revisions[0].reviews;
    assert_eq!(reviews.len(), 2);
    assert_eq!(
        reviews
            .iter()
            .find(|r| r.author == "did:key:z6MkOther")
            .unwrap()
            .verdict,
        None
    );
    assert_eq!(
        patch
            .rejected_by("did:key:z6MkReject")
            .map(|r| r.id.as_str()),
        Some(PATCH)
    );
}

#[test]
fn resolves_reads_issue_ids_from_the_description() {
    let mut value: Value = serde_json::from_str(&fixture("patch-show.json")).unwrap();
    let merged = "cef2119a74c2d305928a1f82bab61bfb189c7483";
    value["revisions"][merged]["description"][0]["body"] = Value::from(
        "Fix the build.\n\nResolves issue 2521f856fda88db51a1b901db2a434ea0ed1a987.\nThis is not a resolves line: issue 2df00e70f4e5c30ed3211890c5b3d179e989b057.\nResolves issue 152a02a.",
    );
    let patch = PatchState::parse(PATCH, &value.to_string()).unwrap();
    assert_eq!(
        patch.resolves(),
        ["2521f856fda88db51a1b901db2a434ea0ed1a987"]
    );

    let plain = PatchState::parse(PATCH, &fixture("patch-show.json")).unwrap();
    assert!(plain.resolves().is_empty());
}

#[test]
fn a_patch_with_an_unknown_state_is_refused() {
    let json = fixture("patch-show.json").replacen("\"merged\"", "\"stale\"", 1);
    let error = PatchState::parse(PATCH, &json).unwrap_err().to_string();
    assert!(error.contains("unknown state stale"), "{error}");
}

#[test]
fn the_fake_rad_round_trips_an_issue_and_its_history() {
    let world = World::new();
    let rid = world.weforge_rid();
    let rad = rad(&world);
    let id = world.forge.open_issue(
        rid,
        DID,
        "A bug",
        "It breaks.\n\nSteps follow.",
        1_791_000_000_000,
    );
    assert_eq!(rad.issue_ids(rid).unwrap(), std::slice::from_ref(&id));

    let issue = rad.issue(rid, &id).unwrap();
    assert_eq!(issue.title, "A bug");
    assert_eq!(issue.state, IssueState::Open);
    assert_eq!(issue.author, DID);
    assert_eq!(issue.body, "It breaks.\n\nSteps follow.");
    assert!(issue.comments.is_empty());
    assert_eq!(issue.opened_at.unix_timestamp(), 1_791_000_000);

    let history = rad.issue_history(rid, &id).unwrap();
    assert_eq!(history.ops.len(), 1);
    assert_eq!(history.head(), id);
    assert_eq!(history.ops[0].author, DID);

    rad.comment(rid, &id, "- a list item\n- another").unwrap();
    rad.set_state(rid, &id, IssueState::Solved).unwrap();
    let after = rad.issue_history(rid, &id).unwrap();
    assert_eq!(after.ops.len(), 3);
    assert_eq!(after.ops[2].actions, ["lifecycle"]);
    assert_eq!(after.head(), after.ops[2].id);
    assert_eq!(after.ops_since(history.head()).len(), 2);
    assert_eq!(after.other_identity_since(history.head(), DID), None);

    let issue = rad.issue(rid, &id).unwrap();
    assert_eq!(issue.state, IssueState::Solved);
    assert_eq!(issue.comments.len(), 1);
    assert_eq!(issue.comments[0].author, DID);
    assert_eq!(issue.comments[0].body, "- a list item\n- another");

    rad.set_state(rid, &id, IssueState::Open).unwrap();
    assert_eq!(rad.issue(rid, &id).unwrap().state, IssueState::Open);
    rad.set_state(rid, &id, IssueState::Closed).unwrap();
    assert_eq!(rad.issue(rid, &id).unwrap().state, IssueState::Closed);
}

#[test]
fn an_issue_opened_through_rad_is_found_by_the_id_it_printed() {
    let world = World::new();
    let rid = world.weforge_rid();
    let rad = rad(&world);
    let id = rad
        .open_issue(rid, "-Dash title", "- starts with a dash")
        .unwrap();
    assert_eq!(id.len(), 40);
    assert_eq!(rad.issue_ids(rid).unwrap(), std::slice::from_ref(&id));
    let issue = rad.issue(rid, &id).unwrap();
    assert_eq!(issue.title, "-Dash title");
    assert_eq!(issue.body, "- starts with a dash");
    assert_eq!(issue.author, DID);
    let calls = world.rad_calls();
    assert!(
        calls
            .iter()
            .any(|call| call[..2] == ["issue", "open"]
                && call.contains(&"--no-announce".to_string())),
        "{calls:?}"
    );
}

#[test]
fn the_fake_rad_round_trips_a_patch_and_its_reviews() {
    let world = World::new();
    let rid = world.weforge_rid();
    let rad = rad(&world);
    let reviewer = "did:key:z6MkReviewerFixtureIdentity";
    let patch = world.forge.open_patch(
        rid,
        DID,
        "Fix it",
        &"1".repeat(40),
        &"2".repeat(40),
        "Fix it.\n\nResolves issue 2521f856fda88db51a1b901db2a434ea0ed1a987.",
    );
    assert_eq!(rad.patch_ids(rid).unwrap(), std::slice::from_ref(&patch));
    world
        .forge
        .review(rid, &patch, &patch, reviewer, Some("reject"), "Not yet.");
    let second =
        world
            .forge
            .add_revision(rid, &patch, DID, &"1".repeat(40), &"3".repeat(40), "Fixed.");
    let state = rad.patch(rid, &patch).unwrap();
    assert_eq!(state.status, PatchStatus::Open);
    assert_eq!(state.revisions.len(), 2);
    assert_eq!(state.latest().id, second);
    assert_eq!(state.latest().head, "3".repeat(40));
    assert!(
        state.resolves().is_empty(),
        "the latest description has no resolves line"
    );
    assert_eq!(
        state.rejected_by(reviewer).map(|r| r.id.as_str()),
        Some(patch.as_str())
    );
    assert_eq!(state.revisions[0].reviews[0].summary, "Not yet.");
    assert_eq!(state.accepted_by(reviewer), None);
}

#[test]
fn the_fake_rad_answers_for_the_loops_identity_and_the_repositorys_delegates() {
    let world = World::new();
    let rid = world.weforge_rid();
    let rad = rad(&world);
    assert_eq!(rad.self_did().unwrap(), DID);
    assert_eq!(rad.self_ssh_key().unwrap(), world.agent.public_key);
    assert_eq!(rad.delegates(rid).unwrap(), [DID]);
    rad.add_delegate(rid, "did:key:z6MkSecondDelegate").unwrap();
    assert_eq!(
        rad.delegates(rid).unwrap(),
        [DID, "did:key:z6MkSecondDelegate"]
    );
    rad.sync_fetch(rid).unwrap();
    assert!(world.rad_calls().contains(&vec![
        "sync".to_string(),
        "--fetch".to_string(),
        rid.to_string()
    ]));
}

#[test]
fn a_repository_is_initialized_and_cloned_through_rad() {
    let world = World::new();
    let rad = rad(&world);
    let source = world.root().join("fresh");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("README.md"), "fresh\n").unwrap();
    for args in [
        &["init", "--quiet", "--initial-branch", "main"][..],
        &["add", "."],
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "Begin",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&source)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.org")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.org")
            .status()
            .unwrap();
        assert!(status.success());
    }
    let rid = rad.init_repository(&source, "fresh").unwrap();
    assert!(rid.starts_with("rad:z"), "{rid}");
    assert_eq!(rad.delegates(&rid).unwrap(), [DID]);
    let clone = world.root().join("clone");
    rad.clone(&rid, &clone).unwrap();
    assert_eq!(
        fs::read_to_string(clone.join("README.md")).unwrap(),
        "fresh\n"
    );
}

#[test]
fn a_failing_rad_call_carries_the_error_rad_prints_and_its_arguments() {
    let world = World::new();
    let rad = rad(&world);
    let error = rad
        .issue(world.weforge_rid(), &"0".repeat(40))
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("rad cob show --repo rad:zyT4"), "{error}");
    assert!(error.contains("--object 0000"), "{error}");
    assert!(error.contains("✗ Error: "), "{error}");

    let missing = Rad {
        bin: world.root().join("absent"),
        ..rad
    };
    let error = missing.self_did().unwrap_err().to_string();
    assert!(error.starts_with("cannot run "), "{error}");
}

#[test]
fn a_rad_call_past_its_limit_is_killed_and_fails_naming_the_command() {
    let world = World::new();
    let rad = rad(&world);
    let mut env = rad.env.clone();
    env.push(("DOCKET_TEST_RAD".into(), world.bin.join("rad").into()));
    // The private PATH holds no sleep; the shell spins instead.
    env.push((
        "DOCKET_TEST_PRELUDE".into(),
        "[ \"$1\" = cob ] && while :; do :; done".into(),
    ));
    let hanging = Rad {
        bin: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted"),
        rad_home: rad.rad_home.clone(),
        env,
        limits: Limits {
            network: Duration::from_secs(2),
            local: Duration::from_secs(2),
        },
    };
    assert_eq!(hanging.self_did().unwrap(), DID, "other calls still pass");

    let started = Instant::now();
    let error = hanging
        .issue_ids(world.weforge_rid())
        .unwrap_err()
        .to_string();

    assert!(started.elapsed() < Duration::from_secs(15), "{error}");
    assert!(
        error.contains(&format!(
            "cob list --repo {} --type xyz.radicle.issue` did not finish within 2 seconds and was killed",
            world.weforge_rid()
        )),
        "{error}"
    );
}
