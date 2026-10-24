//! The fake `rad` run as a program against a forge built in the test.
//!
//! Helpers outside the test functions unwrap as the tests do.
#![allow(clippy::unwrap_used)]

use dispatch_fakes::forge::Forge;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DID: &str = "did:key:z6MkDispatchFixtureIdentity";
const KEY: &str = "z6MkDispatchFixtureIdentity";
const OTHER: &str = "did:key:z6MkSomeoneElse";

struct World {
    dir: tempfile::TempDir,
    forge: Forge,
    rid: String,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_dispatch-fakes"), bin.join("rad")).unwrap();
        std::fs::create_dir(dir.path().join("state")).unwrap();
        let forge = Forge::open(&dir.path().join("forge"));
        forge.write_identity(DID, "dispatch", "ssh-ed25519 AAAA");
        let rid = "rad:zFixtureRepository".to_string();
        forge.create_repository(&rid, "weforge", &[DID]).unwrap();
        World { dir, forge, rid }
    }

    fn rad_in(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(self.dir.path().join("bin/rad"))
            .args(args)
            .current_dir(cwd)
            .env("DISPATCH_FAKE_FORGE", self.forge.dir())
            .env("DISPATCH_FAKE_STATE", self.dir.path().join("state"))
            .output()
            .unwrap()
    }

    fn rad(&self, args: &[&str]) -> Output {
        self.rad_in(self.dir.path(), args)
    }

    /// Runs `rad`, expects it to succeed and returns its standard output.
    fn say(&self, args: &[&str]) -> String {
        let output = self.rad(args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    }

    fn json_lines(&self, args: &[&str]) -> Vec<Value> {
        self.say(args)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// A working repository with one commit on `main`, pushed to the forge.
    fn work(&self) -> PathBuf {
        let work = self.dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        git(&work, &["init", "--quiet", "--initial-branch", "main"]);
        commit(&work, "first");
        git(
            &work,
            &[
                "push",
                "--quiet",
                self.forge.git_dir(&self.rid).to_str().unwrap(),
                "main",
            ],
        );
        work
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    text(&output.stdout).trim().to_string()
}

fn commit(dir: &Path, message: &str) -> String {
    std::fs::write(dir.join(message), message).unwrap();
    git(dir, &["add", "."]);
    git(
        dir,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.org",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            message,
        ],
    );
    git(dir, &["rev-parse", "HEAD"])
}

fn object(world: &World, kind: &str, id: &str) -> Vec<String> {
    vec![
        "cob".into(),
        "show".into(),
        "--repo".into(),
        world.rid.clone(),
        "--type".into(),
        kind.into(),
        "--object".into(),
        id.into(),
    ]
}

fn show(world: &World, kind: &str, id: &str) -> Value {
    let args = object(world, kind, id);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    serde_json::from_str(&world.say(&args)).unwrap()
}

#[test]
fn cob_log_prints_one_operation_per_line_with_its_author_key() {
    let world = World::new();
    let issue = world
        .forge
        .open_issue(&world.rid, DID, "A title", "A body", 1_700_000_000_000);
    let reply = world.forge.append_op(
        &world.rid,
        &issue,
        OTHER,
        &[json!({"type": "comment", "body": "Seen", "replyTo": issue})],
    );
    let log = world.json_lines(&[
        "cob",
        "log",
        "--repo",
        &world.rid,
        "--type",
        "xyz.radicle.issue",
        "--object",
        &issue,
        "--format",
        "json",
    ]);
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["id"], reply);
    assert_eq!(log[0]["author"], "z6MkSomeoneElse");
    assert_eq!(log[0]["parents"], json!([issue]));
    assert_eq!(log[1]["id"], issue);
    assert_eq!(log[1]["author"], KEY);
    assert_eq!(log[1]["timestamp"], 1_700_000_000_000_u64);
    assert_eq!(log[1]["parents"], json!([]));
    assert_eq!(
        log[1]["actions"],
        json!([
            {"type": "comment", "body": "A body"},
            {"type": "edit", "title": "A title"},
        ])
    );
}

#[test]
fn cob_show_of_an_issue_derives_its_state_from_the_last_lifecycle_action() {
    let world = World::new();
    let issue = world
        .forge
        .open_issue(&world.rid, DID, "A title", "A body", 1);
    let kind = "xyz.radicle.issue";
    let opened = show(&world, kind, &issue);
    assert_eq!(opened["title"], "A title");
    assert_eq!(opened["state"], json!({"status": "open"}));
    assert_eq!(opened["thread"]["comments"][&issue]["body"], "A body");
    assert_eq!(opened["thread"]["comments"][&issue]["author"], KEY);
    assert!(
        opened["thread"]["comments"][&issue]
            .get("replyTo")
            .is_none()
    );
    let solved = json!({"status": "closed", "reason": "solved"});
    world.forge.append_op(
        &world.rid,
        &issue,
        DID,
        &[json!({"type": "lifecycle", "state": solved})],
    );
    assert_eq!(show(&world, kind, &issue)["state"], solved);
    world.forge.append_op(
        &world.rid,
        &issue,
        DID,
        &[json!({"type": "lifecycle", "state": {"status": "open"}})],
    );
    assert_eq!(
        show(&world, kind, &issue)["state"],
        json!({"status": "open"})
    );
}

#[test]
fn cob_show_of_a_patch_reports_merged_once_the_target_contains_its_head() {
    let world = World::new();
    let work = world.work();
    let base = git(&work, &["rev-parse", "HEAD"]);
    let head = commit(&work, "second");
    let storage = world.forge.git_dir(&world.rid);
    let storage = storage.to_str().unwrap();
    git(
        &work,
        &["push", "--quiet", storage, "HEAD:refs/heads/topic"],
    );
    let patch = world
        .forge
        .open_patch(&world.rid, OTHER, "A patch", &base, &head, "Why");
    let kind = "xyz.radicle.patch";
    let open = show(&world, kind, &patch);
    assert_eq!(open["state"], json!({"status": "open"}));
    assert_eq!(open["merges"], json!({}));
    assert_eq!(open["revisions"][&patch]["oid"], head);
    git(&work, &["push", "--quiet", storage, "HEAD:refs/heads/main"]);
    let merged = show(&world, kind, &patch);
    assert_eq!(
        merged["state"],
        json!({"status": "merged", "revision": patch, "commit": head})
    );
    assert_eq!(merged["merges"][KEY]["commit"], head);
    assert!(world.forge.merged_state(&world.rid, &patch).is_merged());
}

#[test]
fn issue_open_appends_an_operation_by_the_fake_identity_and_prints_the_id() {
    let world = World::new();
    let printed = world.say(&[
        "issue",
        "open",
        "--repo",
        &world.rid,
        "-t",
        "A title",
        "-d",
        "A body",
        "--no-announce",
    ]);
    let ids = world.say(&[
        "cob",
        "list",
        "--repo",
        &world.rid,
        "--type",
        "xyz.radicle.issue",
    ]);
    let id = ids.trim();
    assert_eq!(id.len(), 40);
    assert!(printed.contains(&format!("│ Issue   {id}")), "{printed}");
    assert!(printed.contains("│ Author  dispatch (you)"), "{printed}");
    let log = world.forge.issue_log(&world.rid, id).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["author"], KEY);
    assert_eq!(
        log[0]["actions"][1],
        json!({"type": "edit", "title": "A title"})
    );
}

#[test]
fn quiet_issue_comment_prints_the_comment_id_and_state_changes_the_issue() {
    let world = World::new();
    let issue = world.forge.open_issue(&world.rid, OTHER, "T", "B", 1);
    let short = &issue[..7];
    let comment = world.say(&[
        "issue",
        "comment",
        short,
        "-m",
        "Noted",
        "--repo",
        &world.rid,
        "-q",
        "--no-announce",
    ]);
    let view = show(&world, "xyz.radicle.issue", &issue);
    let stored = &view["thread"]["comments"][comment.trim()];
    assert_eq!(stored["body"], "Noted");
    assert_eq!(stored["replyTo"], issue);
    let said = world.say(&[
        "issue",
        "state",
        "--solved",
        short,
        "--repo",
        &world.rid,
        "--no-announce",
    ]);
    assert_eq!(said.trim(), format!("✓ Issue {short} is now solved"));
    assert_eq!(
        show(&world, "xyz.radicle.issue", &issue)["state"],
        json!({"status": "closed", "reason": "solved"})
    );
}

#[test]
fn a_second_review_by_the_same_author_changes_nothing() {
    let world = World::new();
    let patch = world
        .forge
        .open_patch(&world.rid, OTHER, "A patch", "b", "h", "Why");
    let said = world.say(&[
        "patch",
        "review",
        &patch,
        "--revision",
        &patch,
        "--accept",
        "-m",
        "Good",
        "--repo",
        &world.rid,
        "--no-announce",
    ]);
    assert_eq!(said.trim(), format!("✓ Patch {} accepted", &patch[..7]));
    world.say(&[
        "patch",
        "review",
        &patch,
        "--reject",
        "-m",
        "Changed my mind",
        "--repo",
        &world.rid,
    ]);
    let view = show(&world, "xyz.radicle.patch", &patch);
    let reviews = &view["revisions"][&patch]["reviews"];
    assert_eq!(reviews.as_object().unwrap().len(), 1);
    assert_eq!(reviews[KEY]["verdict"], "accept");
    assert_eq!(reviews[KEY]["author"]["id"], DID);
    assert_eq!(reviews[KEY]["summary"][0]["body"], "Good");
}

#[test]
fn init_pushes_the_branch_and_inspect_names_the_repository_of_a_clone() {
    let world = World::new();
    let work = world.dir.path().join("fresh");
    std::fs::create_dir(&work).unwrap();
    git(&work, &["init", "--quiet", "--initial-branch", "main"]);
    let head = commit(&work, "first");
    let printed = world.rad_in(
        &work,
        &[
            "init",
            "--name",
            "fresh",
            "--default-branch",
            "main",
            "--public",
            "--no-confirm",
        ],
    );
    assert!(printed.status.success(), "{}", text(&printed.stderr));
    let printed = text(&printed.stdout);
    let rid = printed
        .lines()
        .find_map(|line| line.strip_prefix("Your Repository ID (RID) is "))
        .unwrap();
    assert_eq!(rid.len(), "rad:z".len() + 27);
    assert!(printed.contains("✓ Repository fresh created."), "{printed}");
    let repository = world.forge.repository(rid).unwrap();
    assert_eq!(repository.delegates, vec![DID.to_string()]);
    let bare = world.forge.git_dir(rid);
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), head);
    assert_eq!(
        git(&work, &["remote", "get-url", "rad"]),
        bare.to_str().unwrap()
    );
    let inspected = world.rad_in(&work, &["inspect", "--rid"]);
    assert_eq!(text(&inspected.stdout).trim(), rid);

    let clone = world.dir.path().join("clone");
    world.say(&["clone", rid, clone.to_str().unwrap()]);
    assert_eq!(git(&clone, &["rev-parse", "HEAD"]), head);
    let inspected = world.rad_in(&clone, &["inspect", "--rid"]);
    assert_eq!(text(&inspected.stdout).trim(), rid);
}

#[test]
fn delegates_are_listed_and_id_update_adds_one() {
    let world = World::new();
    assert_eq!(
        world.say(&["inspect", "--delegates", &world.rid]).trim(),
        format!("{DID} (dispatch)")
    );
    world.say(&[
        "id",
        "update",
        "--delegate",
        OTHER,
        "--no-confirm",
        "--repo",
        &world.rid,
    ]);
    assert_eq!(
        world
            .say(&["inspect", "--delegates", "--repo", &world.rid])
            .lines()
            .collect::<Vec<_>>(),
        vec![format!("{DID} (dispatch)"), OTHER.to_string()]
    );
}

#[test]
fn the_identity_and_every_call_are_reported() {
    let world = World::new();
    assert_eq!(world.say(&["self", "--did"]).trim(), DID);
    assert_eq!(world.say(&["self", "--alias"]).trim(), "dispatch");
    assert_eq!(world.say(&["self", "--ssh-key"]).trim(), "ssh-ed25519 AAAA");
    world.say(&["sync", "--fetch", &world.rid]);
    world.say(&["sync", &world.rid, "--announce"]);
    let journal = std::fs::read_to_string(world.dir.path().join("state/rad.jsonl")).unwrap();
    let calls: Vec<Value> = journal
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[3]["argv"], json!(["sync", "--fetch", world.rid]));
    assert_eq!(calls[4]["argv"][2], "--announce");
    assert!(calls[0]["cwd"].is_string());
}

#[test]
fn a_failed_command_prints_its_error_on_stdout_as_rad_does() {
    let world = World::new();
    let output = world.rad(&[
        "cob",
        "show",
        "--repo",
        &world.rid,
        "--type",
        "xyz.radicle.issue",
        "--object",
        &"0".repeat(40),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).starts_with("✗ Error: "));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
}

#[test]
fn an_unsupported_command_exits_64() {
    let world = World::new();
    for args in [
        vec!["node", "status"],
        vec!["issue", "list"],
        vec!["issue", "state", "--wip", "x"],
        vec!["cob", "update"],
    ] {
        let output = world.rad(&args);
        assert_eq!(output.status.code(), Some(64), "{args:?}");
        assert_eq!(
            text(&output.stderr).trim(),
            format!("fake rad: unsupported: {}", args.join(" "))
        );
    }
}
