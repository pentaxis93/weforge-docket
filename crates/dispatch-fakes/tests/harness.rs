//! The fake harness run as `claude` and `codex` in a clone of a forge
//! repository, following a plan the test writes.
//!
//! Helpers outside the test functions unwrap as the tests do.
#![allow(clippy::unwrap_used)]

use dispatch_fakes::forge::Forge;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const DID: &str = "did:key:z6MkDispatchFixtureIdentity";
const RID: &str = "rad:zFixtureRepository";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.org")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.org")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    text(&output.stdout).trim().to_string()
}

struct World {
    dir: tempfile::TempDir,
    forge: Forge,
    clone: PathBuf,
    base: String,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for name in ["claude", "codex"] {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_dispatch-fakes"), bin.join(name))
                .unwrap();
        }
        std::fs::create_dir(dir.path().join("state")).unwrap();
        let forge = Forge::open(&dir.path().join("forge"));
        forge.write_identity(DID, "dispatch", "ssh-ed25519 AAAA");
        forge.create_repository(RID, "weforge", &[DID]).unwrap();
        let source = dir.path().join("source");
        std::fs::create_dir(&source).unwrap();
        git(&source, &["init", "--quiet", "--initial-branch", "main"]);
        std::fs::write(source.join("README.md"), "weforge\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "--quiet", "-m", "Begin"]);
        let storage = forge.git_dir(RID);
        git(
            &source,
            &["push", "--quiet", storage.to_str().unwrap(), "main"],
        );
        let base = git(&source, &["rev-parse", "HEAD"]);
        let clone = dir.path().join("clone");
        git(
            dir.path(),
            &[
                "clone",
                "--quiet",
                "-o",
                "rad",
                storage.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        World {
            dir,
            forge,
            clone,
            base,
        }
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn plan(&self, plan: &Value) {
        std::fs::write(self.state().join("plan.json"), plan.to_string()).unwrap();
    }

    /// Runs the fake as `program` with `prompt` on its standard input.
    fn launch(&self, program: &str, args: &[&str], prompt: &str) -> Output {
        let mut child = Command::new(self.dir.path().join("bin").join(program))
            .args(args)
            .current_dir(&self.clone)
            .env("DISPATCH_FAKE_FORGE", self.forge.dir())
            .env("DISPATCH_FAKE_STATE", self.state())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(prompt.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn journal(&self) -> Vec<Value> {
        std::fs::read_to_string(self.state().join("journal.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

const PROMPT: &str = "Ship it.\n\n- role: ship\n- session: /nowhere\n";

#[test]
fn a_planned_launch_opens_revises_and_reviews_a_patch() {
    let world = World::new();
    world.plan(&json!({"ship": [[
        {"commit": {"path": "docs/x.md", "content": "one\n"}, "message": "Add x"},
        {"push_patch": {"title": "Add x", "description": "Resolves issue 1111.\nAdds x."}},
        {"commit": {"path": "docs/x.md", "content": "two\n"}, "message": "Revise x"},
        {"push_revision": "$PATCH"},
        {"review": "accept", "message": "Looks right."}
    ]]}));
    let output = world.launch("claude", &["--model", "m-requested"], PROMPT);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let events: Vec<Value> = text(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[0]["type"], "system");
    assert_eq!(events[0]["model"], "m-requested");
    assert_eq!(
        events[1],
        json!({"type": "result", "result": "Fake ship finished."})
    );

    let ids = world.forge.patch_ids(RID).unwrap();
    assert_eq!(ids.len(), 1);
    let patch = world.forge.patch_view(RID, &ids[0]).unwrap();
    assert_eq!(patch["title"], "Add x");
    let revisions = patch["revisions"].as_object().unwrap();
    assert_eq!(revisions.len(), 2);
    let head = git(&world.clone, &["rev-parse", "HEAD"]);
    let (_, latest) = revisions.iter().next_back().unwrap();
    assert_eq!(latest["oid"], head.as_str());
    assert_eq!(latest["base"], world.base.as_str());
    let (_, first) = revisions.iter().next().unwrap();
    assert_eq!(
        first["description"][0]["body"],
        "Resolves issue 1111.\nAdds x."
    );
    let review = latest["reviews"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(review["verdict"], "accept");
    assert_eq!(review["summary"][0]["body"], "Looks right.");
    let bare = world.forge.git_dir(RID);
    assert_eq!(
        git(
            &bare,
            &["rev-parse", &format!("refs/heads/patches/{}", ids[0])]
        ),
        head
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), world.base);
}

#[test]
fn each_launch_of_a_role_takes_its_next_planned_launch() {
    let world = World::new();
    world.plan(&json!({"ship": [[{"exit": 7}], [{"served_model": "m-other"}]]}));
    let last = world.dir.path().join("last-message.txt");
    let last = last.to_str().unwrap();
    let args = [
        "exec",
        "--model",
        "m-requested",
        "--output-last-message",
        last,
    ];
    let first = world.launch("codex", &args, PROMPT);
    assert_eq!(first.status.code(), Some(7));
    let second = world.launch("claude", &["--model", "m-requested"], PROMPT);
    assert!(second.status.success(), "{}", text(&second.stderr));
    let init: Value = serde_json::from_str(text(&second.stdout).lines().next().unwrap()).unwrap();
    assert_eq!(init["model"], "m-other");
    let third = world.launch("codex", &args, PROMPT);
    assert_eq!(third.status.code(), Some(3));
    assert!(
        text(&third.stderr).contains("the plan has no launch 2 for ship"),
        "{}",
        text(&third.stderr)
    );
    let journal = world.journal();
    assert_eq!(journal.len(), 3);
    assert_eq!(journal[0]["program"], "codex");
    assert_eq!(journal[0]["argv"], json!(args));
    assert_eq!(journal[0]["prompt"], PROMPT);
    assert_eq!(
        Path::new(journal[1]["cwd"].as_str().unwrap()),
        std::fs::canonicalize(&world.clone).unwrap()
    );
}

#[test]
fn codex_leaves_its_closing_message_where_the_launch_line_asks() {
    let world = World::new();
    world.plan(&json!({"ship": [[]]}));
    let last = world.dir.path().join("last-message.txt");
    let output = world.launch(
        "codex",
        &["exec", "--output-last-message", last.to_str().unwrap()],
        PROMPT,
    );
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(&last).unwrap(),
        "Fake ship finished."
    );
    assert_eq!(
        text(&output.stdout),
        "{\"type\":\"thread.started\"}\n{\"type\":\"turn.completed\"}\n"
    );
}
