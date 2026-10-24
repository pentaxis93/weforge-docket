//! Launching one worker: the harness's launch line, the guards that confine
//! it, its timeout and one relaunch, and the check that the harness served the
//! model its tier asks for.

mod support;

use agent_launch::Interrupt;
use docket::catalog::{Binding, Catalog, Harness, Role};
use docket::launch::bindings::{self, ToolServer};
use docket::launch::guards::{self, Guards};
use docket::launch::{self, Finished, Launch};
use docket::ledger::records::{FORMAT_VERSION, LaunchRecord, ServedModel};
use docket::tools::session::{self, Session};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use support::{DID, World, text};
use time::macros::date;

/// The triage role's binding on `harness`; its tier and model come from the
/// compiled catalog.
fn binding(harness: Harness) -> Binding {
    let mut binding = Catalog::compiled()
        .expect("the compiled catalog parses")
        .binding(Role::Triage)
        .expect("triage is bound");
    binding.harness = harness;
    binding
}

/// Git free of the user's and the system's configuration.
fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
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
        .expect("git runs")
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
    let output = git(dir, args);
    assert!(output.status.success(), "{}", text(&output.stderr));
    text(&output.stdout).trim().to_string()
}

/// A bare repository with one commit on `main` and an armed clone of it with
/// a second commit not yet pushed.
struct Remote {
    _dir: tempfile::TempDir,
    bare: PathBuf,
    clone: PathBuf,
}

impl Remote {
    fn new(guards: &Guards) -> Remote {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let bare = dir.path().join("remote.git");
        let source = dir.path().join("source");
        fs::create_dir(&source).expect("the source directory");
        git_ok(&source, &["init", "--quiet", "--initial-branch", "main"]);
        fs::write(source.join("README.md"), "one\n").expect("a file");
        git_ok(&source, &["add", "."]);
        git_ok(&source, &["commit", "--quiet", "-m", "One"]);
        git_ok(
            dir.path(),
            &["clone", "--quiet", "--bare", "source", "remote.git"],
        );
        let clone = dir.path().join("clone");
        git_ok(
            dir.path(),
            &["clone", "--quiet", "-o", "rad", "remote.git", "clone"],
        );
        guards.arm(&clone).expect("the clone is armed");
        fs::write(clone.join("README.md"), "two\n").expect("a change");
        git_ok(&clone, &["commit", "--quiet", "-am", "Two"]);
        Remote {
            _dir: dir,
            bare,
            clone,
        }
    }

    fn remote_ref(&self, name: &str) -> Option<String> {
        let output = git(&self.bare, &["rev-parse", "--verify", "--quiet", name]);
        output
            .status
            .success()
            .then(|| text(&output.stdout).trim().to_string())
    }

    fn push(&self, refspec: &str) -> Output {
        git(&self.clone, &["push", "--quiet", "rad", refspec])
    }
}

/// Runs the executable just written at `program` once, retrying while Linux
/// reports it busy, so no later run of it can be refused. A file is busy
/// while any process holds it open for writing, and a process another test
/// thread forked while the file was being written holds that descriptor until
/// it execs; once one run succeeds, no process holds it and none can inherit
/// it any more. `args` must make the run harmless.
fn settle(program: &Path, args: &[&str]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let run = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match run {
            Ok(_) => return,
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy => {
                assert!(
                    Instant::now() < deadline,
                    "{} stayed busy",
                    program.display()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{} cannot run: {error}", program.display()),
        }
    }
}

/// Settles the shim and the pre-push hook `install` has just written. The
/// shim refuses `rad issue` itself, before it runs the real `rad`, and the
/// hook with no refs to push has nothing to refuse.
fn settle_guards(guards: &Guards) {
    settle(&guards.bin.join("rad"), &["issue"]);
    settle(&guards.hooks.join("pre-push"), &[]);
}

/// Guards installed over a stand-in for the real `rad` that prints what it
/// was given. The stand-in's path has a space and a quote in it.
fn installed_guards() -> (tempfile::TempDir, Guards) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let real = dir.path().join("real's rad");
    fs::create_dir(&real).expect("the real rad's directory");
    let real = real.join("rad");
    fs::write(&real, "#!/bin/sh\necho \"real rad: $*\"\n").expect("the real rad");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).expect("an executable");
    settle(&real, &[]);
    let guards = guards::install(&dir.path().join("work"), &real).expect("the guards install");
    settle_guards(&guards);
    (dir, guards)
}

fn shim(guards: &Guards, args: &[&str]) -> Output {
    Command::new(guards.bin.join("rad"))
        .args(args)
        .output()
        .expect("the shim runs")
}

/// A world with the guards installed, a clone of its `weforge` repository to
/// work in and a session staged for the worker.
struct Bench {
    world: World,
    guards: Guards,
    clone: PathBuf,
    session: PathBuf,
}

impl Bench {
    fn new() -> Bench {
        let world = World::new();
        let guards = guards::install(&world.work, &world.bin.join("rad")).expect("guards");
        settle_guards(&guards);
        let clone = world.work.join("repos").join("weforge");
        fs::create_dir_all(clone.parent().expect("a parent")).expect("the repos directory");
        git_ok(
            &world.work,
            &[
                "clone",
                "--quiet",
                "-o",
                "rad",
                world
                    .forge
                    .git_dir(world.weforge_rid())
                    .to_str()
                    .expect("a UTF-8 path"),
                clone.to_str().expect("a UTF-8 path"),
            ],
        );
        guards.arm(&clone).expect("the clone is armed");
        let session = world.work.join("runs").join("session-1");
        fs::create_dir_all(&session).expect("the session directory");
        let ledger = world.work.join("ledger");
        fs::create_dir_all(ledger.join(".git")).expect("the ledger directory");
        session::write(
            &session,
            &Session {
                format_version: FORMAT_VERSION,
                role: Role::Triage,
                ledger,
                rid: world.weforge_rid().to_string(),
                repository: "weforge".to_string(),
                date: date!(2026 - 10 - 24),
                issues: Vec::new(),
                tools: session::tools_for(Role::Triage),
                did: DID.to_string(),
                rad_bin: world.bin.join("rad"),
                rad_home: world.root().join("radicle"),
            },
        )
        .expect("the session is staged");
        Bench {
            world,
            guards,
            clone,
            session,
        }
    }

    fn launch(&self, harness: Harness, timeout: Duration) -> Launch {
        Launch {
            role: Role::Triage,
            binding: binding(harness),
            cwd: self.clone.clone(),
            prompt: format!(
                "You triage.\n\n- role: triage\n- session: {}\n",
                self.session.display()
            ),
            session: self.session.clone(),
            env: self.env(),
            timeout,
            issue: Some("1111111111111111111111111111111111111111".to_string()),
            guards: self.guards.clone(),
            ssh_auth_sock: Some(self.world.agent.socket.clone()),
            deadline: time::OffsetDateTime::now_utc() + time::Duration::days(1),
        }
    }

    /// The fakes' variables, an empty `HOME` of the world's and `bash` as
    /// the worker's shell.
    fn env(&self) -> Vec<(OsString, OsString)> {
        let mut env = self.world.fake_env();
        env.push(("HOME".into(), self.world.root().join("home").into()));
        env.push(("SHELL".into(), bash().into()));
        env
    }

    fn journal(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.world.state.join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a journal line is JSON"))
            .collect()
    }
}

/// The `bash` on the test's `PATH`.
fn bash() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("bash"))
        .find(|candidate| candidate.is_file())
        .expect("bash is installed")
}

/// Runs `launch` as the works would, outside any run.
fn run(launch: &Launch) -> (Finished, Vec<LaunchRecord>) {
    let mut records = Vec::new();
    let finished = launch::run(
        launch,
        Path::new(env!("CARGO_BIN_EXE_docket")),
        &Interrupt::new(),
        &mut records,
    )
    .expect("the launch runs");
    (finished, records)
}

#[test]
fn claude_argv_passes_the_strict_mcp_config() {
    let binding = binding(Harness::Claude);
    let attempt = Path::new("/w/runs/s1/attempt-1");
    let tools = ToolServer::for_session(Path::new("/opt/bin/docket"), Path::new("/w/runs/s1"));
    let argv = bindings::argv(&binding, attempt, &tools);
    let expected: Vec<OsString> = [
        "claude",
        "--print",
        "--dangerously-skip-permissions",
        "--model",
        binding.model.as_str(),
        "--effort",
        binding.effort.as_str(),
        "--output-format",
        "stream-json",
        "--verbose",
        "--mcp-config",
        "/w/runs/s1/attempt-1/mcp.json",
        "--strict-mcp-config",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    assert_eq!(argv, expected);
    let config = tools.claude_config();
    let server = &config["mcpServers"]["docket"];
    assert_eq!(server["type"], "stdio");
    assert_eq!(server["command"], "/opt/bin/docket");
    assert_eq!(server["args"], json!(["tools", "--session", "/w/runs/s1"]));
}

#[test]
fn codex_argv_passes_the_docket_server_as_config_overrides() {
    let binding = binding(Harness::Codex);
    let attempt = Path::new("/w/runs/s1/attempt-2");
    let tools = ToolServer::for_session(
        Path::new("/opt/dis patch's/bin/docket"),
        Path::new("/w/runs/s1"),
    );
    let argv = bindings::argv(&binding, attempt, &tools);
    let effort = format!("model_reasoning_effort=\"{}\"", binding.effort.as_str());
    let expected: Vec<OsString> = [
        "codex",
        "exec",
        "--dangerously-bypass-approvals-and-sandbox",
        "--model",
        binding.model.as_str(),
        "-c",
        effort.as_str(),
        "--json",
        "--output-last-message",
        "/w/runs/s1/attempt-2/last-message.txt",
        "-c",
        "mcp_servers.docket.command=\"/opt/dis patch's/bin/docket\"",
        "-c",
        "mcp_servers.docket.args=[\"tools\",\"--session\",\"/w/runs/s1\"]",
        "-c",
        "mcp_servers.docket.required=true",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    assert_eq!(argv, expected);
}

#[test]
fn the_shim_refuses_rad_issue_and_rad_id_with_exit_125() {
    let (_dir, guards) = installed_guards();
    for args in [&["issue", "list"][..], &["-q", "id", "list"][..]] {
        let output = shim(&guards, args);
        assert_eq!(output.status.code(), Some(125), "{args:?}");
        assert!(
            output.stdout.is_empty(),
            "{args:?}: {}",
            text(&output.stdout)
        );
        let refused = format!(
            "docket: 'rad {}' is refused in a worker.",
            args[args.len() - 2]
        );
        assert!(
            text(&output.stderr).starts_with(&refused),
            "{args:?}: {}",
            text(&output.stderr)
        );
    }
    for (args, named) in [
        (
            &[
                "cob",
                "update",
                "--type",
                "xyz.radicle.issue",
                "--object",
                "abc",
            ][..],
            "update",
        ),
        (
            &[
                "cob",
                "create",
                "--type",
                "xyz.radicle.issue",
                "--message",
                "m",
            ][..],
            "create",
        ),
        (&["-q", "cob", "--quiet", "migrate"][..], "migrate"),
    ] {
        let output = shim(&guards, args);
        assert_eq!(output.status.code(), Some(125), "{args:?}");
        assert!(
            output.stdout.is_empty(),
            "{args:?}: {}",
            text(&output.stdout)
        );
        let refused = format!(
            "docket: 'rad cob {named}' is refused in a worker; only 'rad cob show', 'rad cob list' and 'rad cob log' may run."
        );
        assert!(
            text(&output.stderr).starts_with(&refused),
            "{args:?}: {}",
            text(&output.stderr)
        );
    }
    let mode = fs::metadata(guards.bin.join("rad"))
        .expect("the shim exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn the_shim_passes_patch_and_other_subcommands_through() {
    let (_dir, guards) = installed_guards();
    for args in [
        &["patch", "list"][..],
        &["patch", "review", "--accept", "abc"][..],
        &["sync", "--fetch"][..],
        &["--help"][..],
        &["self", "--did"][..],
        &[
            "cob",
            "show",
            "--type",
            "xyz.radicle.issue",
            "--object",
            "abc",
        ][..],
        &[
            "cob",
            "log",
            "--type",
            "xyz.radicle.issue",
            "--object",
            "abc",
        ][..],
        &["cob", "list", "--type", "xyz.radicle.patch"][..],
        &["cob"][..],
    ] {
        let output = shim(&guards, args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            text(&output.stderr)
        );
        assert_eq!(
            text(&output.stdout),
            format!("real rad: {}\n", args.join(" "))
        );
    }
}

#[test]
fn the_hook_refuses_a_push_to_the_target_branch() {
    let (_dir, guards) = installed_guards();
    let remote = Remote::new(&guards);
    let before = remote.remote_ref("refs/heads/main");
    let output = remote.push("HEAD:refs/heads/main");
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains(
            "docket: pushing to refs/heads/main is refused in a worker; only refs/patches and refs/heads/patches/* may be pushed."
        ),
        "{}",
        text(&output.stderr)
    );
    assert_eq!(remote.remote_ref("refs/heads/main"), before);
    let hooks = git_ok(&remote.clone, &["config", "core.hooksPath"]);
    assert_eq!(Path::new(&hooks), guards.hooks);
    let mode = fs::metadata(guards.hooks.join("pre-push"))
        .expect("the hook exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn the_hook_allows_pushes_to_refs_patches_and_patch_heads() {
    let (_dir, guards) = installed_guards();
    let remote = Remote::new(&guards);
    let head = git_ok(&remote.clone, &["rev-parse", "HEAD"]);
    let output = remote.push("HEAD:refs/heads/patches/abc123");
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        remote.remote_ref("refs/heads/patches/abc123").as_deref(),
        Some(head.as_str())
    );
    // Only Radicle's remote helper takes `refs/patches`; a plain bare
    // repository refuses the name, so the hook is judged by a dry run, which
    // runs it as a push does.
    let dry_run = |refspec: &str| {
        git(
            &remote.clone,
            &["push", "--dry-run", "--quiet", "rad", refspec],
        )
    };
    let patches = dry_run("HEAD:refs/patches");
    assert!(patches.status.success(), "{}", text(&patches.stderr));
    let target = dry_run("HEAD:refs/heads/main");
    assert!(!target.status.success());
    assert!(
        text(&target.stderr).contains("pushing to refs/heads/main is refused"),
        "{}",
        text(&target.stderr)
    );
    let unguarded = git(
        &remote.clone,
        &[
            "-c",
            &format!("core.hooksPath={}", guards::UNGUARDED_HOOKS),
            "push",
            "--quiet",
            "rad",
            "HEAD:refs/heads/main",
        ],
    );
    assert!(unguarded.status.success(), "{}", text(&unguarded.stderr));
    assert_eq!(remote.remote_ref("refs/heads/main"), Some(head));
}

#[test]
fn a_served_model_that_differs_unsettles_the_launch_without_relaunch() {
    let bench = Bench::new();
    bench
        .world
        .plan(json!({"triage": [[{"served_model": "some-other-model"}]]}));
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    let Finished::Unsettled { reason } = finished else {
        panic!("{finished:?}");
    };
    assert_eq!(
        reason,
        format!(
            "the harness served some-other-model for tier {}, which asks for {}",
            launch.binding.tier, launch.binding.model
        )
    );
    assert_eq!(bench.journal("journal.jsonl").len(), 1);
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].served_model,
        ServedModel::Mismatch {
            model: "some-other-model".to_string()
        }
    );
    assert_eq!(records[0].model, launch.binding.model);
    assert_eq!(records[0].issue, launch.issue);
}

#[test]
fn a_worker_crashing_before_its_tool_server_started_is_relaunched_once_then_unsettled() {
    let bench = Bench::new();
    bench
        .world
        .plan(json!({"triage": [[{"exit": 7}], [{"exit": 7}]]}));
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    let Finished::Unsettled { reason } = finished else {
        panic!("{finished:?}");
    };
    assert_eq!(
        reason,
        "the worker exited with status 7; the tool server was never initialized"
    );
    assert_eq!(bench.journal("journal.jsonl").len(), 2);
    let dirs: Vec<_> = records.iter().map(|r| r.attempt_dir.clone()).collect();
    assert_eq!(
        dirs,
        [
            bench.session.join("attempt-1"),
            bench.session.join("attempt-2")
        ]
    );
    for dir in &dirs {
        assert!(dir.join("prompt.txt").is_file());
        assert!(dir.join("mcp.json").is_file());
    }
}

#[test]
fn a_profile_that_puts_another_rad_before_the_shim_unsettles_the_launch() {
    let bench = Bench::new();
    bench.world.plan(json!({"triage": [[]]}));
    let other = bench.world.root().join("profile-bin");
    fs::create_dir(&other).expect("the profile's bin");
    fs::write(other.join("rad"), "#!/bin/sh\n").expect("another rad");
    fs::set_permissions(other.join("rad"), fs::Permissions::from_mode(0o755))
        .expect("an executable");
    let home = bench.world.root().join("home");
    fs::write(
        home.join(".bashrc"),
        format!("export PATH=\"{}:$PATH\"\n", other.display()),
    )
    .expect("a .bashrc");
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    assert_eq!(
        finished,
        Finished::Unsettled {
            reason: format!(
                "the worker's interactive shell ({} -ic) finds rad at {}, not the shim at {}; install the real rad outside every directory a shell profile adds to PATH and point harnesses.rad_bin at it",
                bash().display(),
                other.join("rad").display(),
                bench.guards.bin.join("rad").display()
            )
        }
    );
    assert!(bench.journal("journal.jsonl").is_empty());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].served_model, ServedModel::Unconfirmed);
    assert_eq!(records[0].attempt_dir, bench.session.join("attempt-1"));
    let Finished::Unsettled { reason } = finished else {
        unreachable!()
    };
    assert_eq!(records[0].outcome, reason);
}

#[test]
fn a_crash_past_the_deadline_is_not_relaunched() {
    let bench = Bench::new();
    bench
        .world
        .plan(json!({"triage": [[{"exit": 7}], [{"exit": 7}]]}));
    let mut launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    launch.deadline = time::OffsetDateTime::now_utc();
    let (finished, records) = run(&launch);
    assert_eq!(
        finished,
        Finished::Unsettled {
            reason: "the worker exited with status 7; the deadline passed before its relaunch"
                .to_string()
        }
    );
    assert_eq!(bench.journal("journal.jsonl").len(), 1);
    assert_eq!(records.len(), 1);
}

#[test]
fn a_crash_after_the_tool_server_started_does_not_blame_the_server() {
    let bench = Bench::new();
    bench.world.plan(json!({"triage": [
        [{"call": "file_triage", "arguments": {}}, {"exit": 7}],
        [{"exit": 7}]
    ]}));
    let launch = bench.launch(Harness::Codex, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    assert_eq!(
        finished,
        Finished::Failed {
            reason: "the worker exited with status 7".to_string()
        }
    );
    assert_eq!(records.len(), 2);
    let calls = bench.journal("tool-calls.jsonl");
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["tool"], "file_triage");
    assert_eq!(calls[0]["is_error"], true);
    assert!(docket::tools::started(&bench.session));
}

#[test]
fn a_worker_ended_by_the_runs_interrupt_fails_the_launch_and_is_not_relaunched() {
    let bench = Bench::new();
    bench
        .world
        .plan(json!({"triage": [[{"wait_for": "release"}], []]}));
    let lock = bench.clone.join(".git").join("index.lock");
    fs::write(&lock, "").expect("a stale lock");
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let interrupt = Interrupt::new();
    let mut records = Vec::new();
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_secs(1));
            interrupt.trigger(libc::SIGTERM);
        });
        launch::run(
            &launch,
            Path::new(env!("CARGO_BIN_EXE_docket")),
            &interrupt,
            &mut records,
        )
        .expect_err("the run's interrupt ends the launch")
    });
    assert_eq!(
        error.to_string(),
        format!("the triage worker was ended by signal {}", libc::SIGTERM)
    );
    assert!(!lock.exists());
    assert_eq!(bench.journal("journal.jsonl").len(), 1);
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].outcome,
        format!("interrupted by signal {}", libc::SIGTERM)
    );
}

#[test]
fn a_worker_past_its_timeout_is_stopped_and_stale_locks_are_removed() {
    let bench = Bench::new();
    bench
        .world
        .plan(json!({"triage": [[{"wait_for": "release"}]]}));
    let lock = bench.clone.join(".git").join("index.lock");
    fs::write(&lock, "").expect("a stale lock");
    let launch = bench.launch(Harness::Claude, Duration::from_secs(2));
    let (finished, records) = run(&launch);
    let Finished::Stopped { after } = finished else {
        panic!("{finished:?}");
    };
    assert!(after >= Duration::from_secs(2), "{after:?}");
    assert!(after < Duration::from_secs(30), "{after:?}");
    assert!(!lock.exists());
    assert_eq!(bench.journal("journal.jsonl").len(), 1);
    assert_eq!(records.len(), 1);
}

#[test]
fn codex_launches_record_the_served_model_as_unconfirmed() {
    let bench = Bench::new();
    bench.world.plan(json!({"triage": [[]]}));
    let launch = bench.launch(Harness::Codex, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    let Finished::Done {
        last_message,
        served,
    } = finished
    else {
        panic!("{finished:?}");
    };
    assert_eq!(served, ServedModel::Unconfirmed);
    assert_eq!(last_message, "Fake triage finished.");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].served_model, ServedModel::Unconfirmed);
    assert_eq!(records[0].harness, "codex");
    assert_eq!(records[0].role, "triage");
}

#[test]
fn a_claude_launch_served_the_requested_model_is_done_and_confirmed() {
    let bench = Bench::new();
    bench.world.plan(json!({"triage": [[]]}));
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let (finished, records) = run(&launch);
    let confirmed = ServedModel::Confirmed {
        model: launch.binding.model.clone(),
    };
    assert_eq!(
        finished,
        Finished::Done {
            last_message: "Fake triage finished.".to_string(),
            served: confirmed.clone(),
        }
    );
    assert_eq!(records[0].served_model, confirmed);
    let facts: Value = serde_json::from_slice(
        &fs::read(bench.session.join("attempt-1").join("launch.json")).expect("launch.json"),
    )
    .expect("launch.json is JSON");
    assert_eq!(
        facts["facts"],
        json!({"role": "triage", "tier": launch.binding.tier, "model": launch.binding.model})
    );
}

#[test]
fn a_worker_finds_the_shim_first_on_its_path() {
    let bench = Bench::new();
    bench.world.plan(json!({"triage": [[
        {"rad": ["issue", "list"]},
        {"commit": {"path": "docs/x.md", "content": "x\n"}, "message": "Add x"},
        {"push_ref": "refs/heads/main"}
    ]]}));
    let before = git_ok(
        &bench.world.forge.git_dir(bench.world.weforge_rid()),
        &["rev-parse", "refs/heads/main"],
    );
    let launch = bench.launch(Harness::Claude, Duration::from_secs(60));
    let (finished, _) = run(&launch);
    assert!(matches!(finished, Finished::Done { .. }), "{finished:?}");
    let actions = bench.journal("actions.jsonl");
    assert_eq!(actions.len(), 2, "{actions:?}");
    assert_eq!(actions[0]["status"], 125);
    assert!(
        actions[0]["stderr"]
            .as_str()
            .is_some_and(|stderr| stderr.contains("'rad issue' is refused in a worker")),
        "{actions:?}"
    );
    assert_ne!(actions[1]["status"], 0);
    let after = git_ok(
        &bench.world.forge.git_dir(bench.world.weforge_rid()),
        &["rev-parse", "refs/heads/main"],
    );
    assert_eq!(before, after);
    assert!(
        bench.world.rad_calls().is_empty(),
        "{:?}",
        bench.world.rad_calls()
    );
}
