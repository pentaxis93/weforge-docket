use agent_launch::{
    ExitFacts, Interrupt, LAUNCH, LaunchError, LaunchSpec, SETTLE_GRACE, STDOUT, launch, liveness,
    start_token,
};
use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GATE: &str = env!("CARGO_BIN_EXE_agent-launch-gate");

fn spec(dir: &Path, script: &str) -> LaunchSpec {
    fs::write(dir.join("prompt.txt"), "the prompt\n").unwrap();
    let invocation = dir.join("invocation");
    fs::create_dir_all(&invocation).unwrap();
    LaunchSpec {
        gate: PathBuf::from(GATE),
        argv: vec!["sh".into(), "-c".into(), script.into()],
        cwd: dir.to_path_buf(),
        env: vec![("INVOCATION".into(), invocation.clone().into_os_string())],
        stdin: dir.join("prompt.txt"),
        dir: invocation,
        facts: serde_json::json!({"task": "example"}),
        settle_grace: SETTLE_GRACE,
    }
}

fn json(path: PathBuf) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn write_executable(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn the_harness_runs_only_after_its_identity_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(
        dir.path(),
        r#"test -f "$INVOCATION/process.json" || exit 9; cat > "$INVOCATION/received"; echo out; echo err >&2"#,
    );
    let facts = launch(&spec, &Interrupt::new()).unwrap();
    assert_eq!(
        facts,
        ExitFacts {
            code: Some(0),
            signal: None,
            group_killed: false,
            interrupted_by: None
        }
    );
    assert_eq!(
        fs::read_to_string(spec.dir.join("received")).unwrap(),
        "the prompt\n"
    );
    assert_eq!(
        fs::read_to_string(spec.dir.join("stdout.jsonl")).unwrap(),
        "out\n"
    );
    assert_eq!(
        fs::read_to_string(spec.dir.join("stderr.log")).unwrap(),
        "err\n"
    );
    let process = json(spec.dir.join("process.json"));
    assert_eq!(process["pid"], process["pgid"]);
    assert!(process["start_token"].as_str().unwrap().contains(':'));
    let launched = json(spec.dir.join("launch.json"));
    assert_eq!(launched["facts"]["task"], "example");
    assert!(launched["argv"][0].as_str().unwrap().ends_with("/sh"));
    assert_eq!(json(spec.dir.join("exit.json"))["code"], 0);
}

#[test]
fn a_nonzero_exit_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let facts = launch(&spec(dir.path(), "exit 7"), &Interrupt::new()).unwrap();
    assert_eq!(facts.code, Some(7));
}

#[test]
fn a_missing_harness_is_refused_before_anything_starts() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "true");
    spec.argv = vec!["no-such-harness-anywhere".into()];
    let error = launch(&spec, &Interrupt::new()).unwrap_err();
    assert!(matches!(error, LaunchError::NotFound(ref name) if name == "no-such-harness-anywhere"));
    assert!(!spec.dir.join("process.json").exists());
}

#[test]
fn the_gate_exits_111_without_running_the_harness_when_the_launcher_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(writer);
    let status = Command::new(GATE)
        .args(["__agent-gate", "0", "--", "sh", "-c"])
        .arg(format!("touch {}", marker.display()))
        .stdin(reader)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(111));
    assert!(!marker.exists());
}

#[test]
fn the_gate_exits_127_when_the_harness_cannot_run() {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"release\n").unwrap();
    drop(writer);
    let status = Command::new(GATE)
        .args(["__agent-gate", "0", "--", "/nonexistent/harness"])
        .stdin(reader)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(127));
}

#[test]
fn the_gate_refuses_an_invalid_release_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let status = Command::new(GATE)
        .args(["__agent-gate", "-1", "--", "sh", "-c"])
        .arg(format!("touch {}", marker.display()))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(111));
    assert!(!marker.exists());
}

#[test]
fn the_gate_refuses_a_closed_release_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let status = Command::new(GATE)
        .args(["__agent-gate", "99999", "--", "sh", "-c"])
        .arg(format!("touch {}", marker.display()))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(111));
    assert!(!marker.exists());
}

#[test]
fn an_interrupt_terminates_the_agent_group_and_records_the_signal() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(dir.path(), "sleep 30");
    let interrupt = Interrupt::new();
    let started = Instant::now();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            wait_for(&spec.dir.join("process.json"));
            std::thread::sleep(Duration::from_millis(200));
            interrupt.trigger(15);
        });
        launch(&spec, &interrupt)
    });
    assert!(
        matches!(result, Err(LaunchError::Interrupted(15))),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(8));
    let exit = json(spec.dir.join("exit.json"));
    assert_eq!(exit["interrupted_by"], 15);
    assert_eq!(exit["signal"], 15);
    assert_eq!(liveness(&spec.dir), None);
}

#[test]
fn an_interrupt_escalates_to_sigkill_when_the_leader_ignores_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(dir.path(), "trap '' TERM; sleep 12");
    let interrupt = Interrupt::new();
    let started = Instant::now();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            wait_for(&spec.dir.join("process.json"));
            std::thread::sleep(Duration::from_millis(200));
            interrupt.trigger(15);
        });
        launch(&spec, &interrupt)
    });
    assert!(
        matches!(result, Err(LaunchError::Interrupted(15))),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(8));
    let exit = json(spec.dir.join("exit.json"));
    assert_eq!(exit["interrupted_by"], 15);
    assert_eq!(exit["signal"], 9);
    assert!(exit["group_killed"].as_bool().unwrap());
    assert_eq!(liveness(&spec.dir), None);
}

#[test]
fn an_interrupt_before_release_never_runs_the_harness() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(dir.path(), r#"touch "$INVOCATION/ran""#);
    let interrupt = Interrupt::new();
    interrupt.trigger(2);
    let result = launch(&spec, &interrupt);
    assert!(
        matches!(result, Err(LaunchError::Interrupted(2))),
        "{result:?}"
    );
    assert!(!spec.dir.join("ran").exists());
    assert_eq!(json(spec.dir.join("exit.json"))["code"], 111);
}

#[test]
fn members_left_in_the_group_are_terminated_after_the_grace_period() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "sleep 30 & exit 0");
    spec.settle_grace = Duration::from_secs(1);
    let started = Instant::now();
    let facts = launch(&spec, &Interrupt::new()).unwrap();
    assert_eq!(facts.code, Some(0));
    assert!(facts.group_killed);
    assert!(started.elapsed() < Duration::from_secs(8));
}

fn save_process(dir: &Path, pid: i32, token: &str) {
    let value = serde_json::json!({"pid": pid, "pgid": pid, "start_token": token});
    fs::write(dir.join("process.json"), value.to_string()).unwrap();
}

#[test]
fn liveness_counts_a_saved_process_only_while_its_start_token_matches() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(child.id()).unwrap();
    let token = start_token(pid).unwrap();
    save_process(dir.path(), pid, &token);
    assert!(liveness(dir.path()).unwrap().contains("still running"));
    save_process(dir.path(), pid, "another-boot:1");
    assert_eq!(liveness(dir.path()), None);
    child.kill().unwrap();
    child.wait().unwrap();
    save_process(dir.path(), pid, &token);
    assert_eq!(liveness(dir.path()), None);
}

#[test]
fn liveness_counts_members_left_in_the_group_after_the_leader_exits() {
    let dir = tempfile::tempdir().unwrap();
    let mut leader = Command::new("sh")
        .args(["-c", "sleep 30 & exit 0"])
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(leader.id()).unwrap();
    let token = start_token(pid).unwrap_or_else(|| "gone:0".into());
    leader.wait().unwrap();
    save_process(dir.path(), pid, &token);
    assert!(liveness(dir.path()).unwrap().contains("running members"));
    Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .status()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while liveness(dir.path()).is_some() {
        assert!(Instant::now() < deadline, "the group did not empty");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_directory_without_process_facts_has_settled() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(liveness(dir.path()), None);
}

fn write_harness(path: &Path) {
    write_executable(path, "#!/bin/sh\necho ran\n");
}

#[test]
fn a_relative_harness_path_is_resolved_from_the_child_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    write_harness(&dir.path().join("harness"));
    let mut spec = spec(dir.path(), "should not be used");
    spec.argv = vec!["./harness".into()];

    let facts = launch(&spec, &Interrupt::new()).unwrap();

    assert_eq!(facts.code, Some(0));
    assert_eq!(fs::read_to_string(spec.dir.join(STDOUT)).unwrap(), "ran\n");
    assert!(
        json(spec.dir.join(LAUNCH))["argv"][0]
            .as_str()
            .unwrap()
            .starts_with(dir.path().to_str().unwrap())
    );
}

#[test]
fn a_relative_path_entry_is_resolved_from_the_child_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    write_harness(&dir.path().join("bin/harness"));
    let mut spec = spec(dir.path(), "should not be used");
    spec.argv = vec!["harness".into()];
    spec.env.push(("PATH".into(), "bin".into()));

    let facts = launch(&spec, &Interrupt::new()).unwrap();

    assert_eq!(facts.code, Some(0));
    assert_eq!(fs::read_to_string(spec.dir.join(STDOUT)).unwrap(), "ran\n");
    assert!(
        json(spec.dir.join(LAUNCH))["argv"][0]
            .as_str()
            .unwrap()
            .starts_with(dir.path().to_str().unwrap())
    );
}

#[test]
fn a_failed_process_record_reaps_the_gated_child() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "sleep 30");
    let pid_file = dir.path().join("gate-pid");
    let gate = dir.path().join("gate-wrapper");
    write_executable(
        &gate,
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec '{}' \"$@\"\n",
            pid_file.display(),
            GATE
        ),
    );
    spec.gate = gate;
    fs::create_dir(spec.dir.join("process.json")).unwrap();

    let error = launch(&spec, &Interrupt::new()).unwrap_err();

    assert!(matches!(error, LaunchError::Io { .. }));
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Path::new(&format!("/proc/{pid}")).exists() {
        assert!(
            Instant::now() < deadline,
            "gated child {pid} was not reaped"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
