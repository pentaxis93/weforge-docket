//! The world the works' integration tests run in: the `docket` binary on a
//! private `PATH` with a fake `rad` over a file-based forge, an ssh-agent
//! holding the loop's key, and a configuration that points at all of it. Each
//! world lives in its own temporary directory.

// Each test binary uses some of this module, and its methods keep the shapes
// the tests read best in.
#![allow(dead_code, clippy::needless_pass_by_value, clippy::unused_self)]

use docket_fakes::forge::Forge;
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The loop's DID; it names the fake identity and the configuration's.
pub const DID: &str = "did:key:z6MkDocketFixtureIdentity";
/// The operator who answers the loop's questions.
pub const OPERATOR_DID: &str = "did:key:z6MkOperatorFixtureIdentity";
/// The RID the world gives its `weforge` repository.
pub const WEFORGE_RID: &str = "rad:zyT4ocmuv2yx1aT2B9CQVwtVoFzr";

/// The fakes binary, built once per test binary.
pub fn fakes() -> &'static Path {
    static FAKES: OnceLock<PathBuf> = OnceLock::new();
    FAKES.get_or_init(|| {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "-p",
                "docket-fakes",
                "--bin",
                "docket-fakes",
                "--message-format=json",
            ])
            .current_dir(&workspace)
            .output()
            .expect("cargo runs");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|message| {
                message["reason"] == "compiler-artifact"
                    && message["target"]["name"] == "docket-fakes"
            })
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("cargo reports the fakes executable")
    })
}

fn find_on_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{program} is installed"))
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn succeeded(output: &Output) {
    assert!(output.status.success(), "{}", text(&output.stderr));
}

/// An ssh-agent on a socket of its own, holding a fresh ed25519 key.
pub struct SshAgent {
    pub socket: PathBuf,
    pub public_key: String,
    child: Child,
}

impl SshAgent {
    fn start(root: &Path) -> SshAgent {
        let socket = root.join("agent");
        assert!(
            socket.as_os_str().as_encoded_bytes().len() <= 100,
            "agent socket path {} exceeds 100 bytes; set TMPDIR to a shorter path",
            socket.display()
        );
        let child = Command::new(find_on_path("ssh-agent"))
            .args(["-D", "-a"])
            .arg(&socket)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("ssh-agent starts");
        let mut agent = SshAgent {
            socket,
            public_key: String::new(),
            child,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !agent.socket.exists() {
            assert!(
                agent
                    .child
                    .try_wait()
                    .expect("the agent can be waited for")
                    .is_none(),
                "ssh-agent exited before creating {}",
                agent.socket.display()
            );
            assert!(
                Instant::now() < deadline,
                "ssh-agent did not create {}",
                agent.socket.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let key = root.join("signing-key");
        succeeded(
            &Command::new(find_on_path("ssh-keygen"))
                .args([
                    "-q",
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-C",
                    "docket@weforge.build",
                    "-f",
                ])
                .arg(&key)
                .output()
                .expect("ssh-keygen runs"),
        );
        succeeded(
            &Command::new(find_on_path("ssh-add"))
                .arg(&key)
                .env("SSH_AUTH_SOCK", &agent.socket)
                .output()
                .expect("ssh-add runs"),
        );
        agent.public_key = fs::read_to_string(key.with_extension("pub"))
            .expect("the public key is readable")
            .trim()
            .to_string();
        agent
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for SshAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub forge: Forge,
    /// The private `PATH`: the fakes as `rad`, `claude` and `codex`, and the
    /// real `git`, `ssh-keygen` and `ssh-add`.
    pub bin: PathBuf,
    /// The works' work area.
    pub work: PathBuf,
    pub config: PathBuf,
    /// Where the fakes read plans and write journals.
    pub state: PathBuf,
    pub agent: SshAgent,
    created: time::OffsetDateTime,
    edits: AtomicUsize,
}

impl World {
    /// A world whose timer hour is the current UTC hour, so a run started
    /// now is within its deadline, and whose `weforge` repository has one
    /// commit on `main`.
    pub fn new() -> World {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path().to_path_buf();
        let bin = root.join("bin");
        fs::create_dir(&bin).expect("the private bin");
        for name in ["rad", "claude", "codex"] {
            std::os::unix::fs::symlink(fakes(), bin.join(name)).expect("a fake on PATH");
        }
        for name in ["git", "ssh-keygen", "ssh-add"] {
            std::os::unix::fs::symlink(find_on_path(name), bin.join(name))
                .expect("a program on PATH");
        }
        let state = root.join("state");
        for subdirectory in ["state", "home", "radicle", "work", "method"] {
            fs::create_dir(root.join(subdirectory)).expect("a directory of the world");
        }
        let agent = SshAgent::start(&root);
        let forge = Forge::open(&root.join("forge"));
        forge.write_identity(DID, "docket", &agent.public_key);
        forge
            .create_repository(WEFORGE_RID, "weforge", &[DID])
            .expect("the weforge repository is created");
        commit_to_main(&root.join("weforge-source"), &forge.git_dir(WEFORGE_RID));
        let world = World {
            work: root.join("work"),
            config: root.join("docket.toml"),
            dir,
            forge,
            bin,
            state,
            agent,
            created: time::OffsetDateTime::now_utc(),
            edits: AtomicUsize::new(0),
        };
        let text = toml::to_string(&world.config_table()).expect("the configuration serializes");
        fs::write(&world.config, format!("format_version = 1\n\n{text}"))
            .expect("the configuration is written");
        world
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// The UTC date the world was made on, as `YYYY-MM-DD`, for `run`.
    pub fn today(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}",
            self.created.year(),
            u8::from(self.created.month()),
            self.created.day()
        )
    }

    fn config_table(&self) -> toml::Table {
        let root = self.root();
        let text = format!(
            r#"
[identity]
rad_home = "{rad_home}"
did = "{DID}"
alias = "docket"
ssh_auth_sock = "{socket}"

[work]
path = "{work}"

[ledger]
name = "weforge-docket-ledger"
operator_did = "{OPERATOR_DID}"

[run]
timer_hour_utc = {hour}
deadline_hours = 12
worker_timeout_minutes = 45
execution_cap = 3
audit_one_in = 1
size_bound = 400
deferral_age_days = 90

[harnesses]
rad_bin = "{rad}"
method_checkout = "{method}"

[[repositories]]
name = "weforge"
rid = "{WEFORGE_RID}"
target = "main"
escalate_paths = ["contracts/", "**/Cargo.toml", "**/Cargo.lock", "rust-toolchain.toml", ".cargo/", "**/build.rs", "docs/release.md", "**/AGENTS.md", "**/CLAUDE.md", "CONTRIBUTING.md", "xtask/", ".claude/"]
checks = [["git", "--version"]]
check_env = {{}}
delivery = "none"
"#,
            rad_home = root.join("radicle").display(),
            socket = self.agent.socket.display(),
            work = self.work.display(),
            hour = self.created.hour(),
            rad = self.bin.join("rad").display(),
            method = root.join("method").display(),
        );
        toml::from_str(&text).expect("the world's configuration is TOML")
    }

    /// The world's configuration after `edit`, written beside it; returns the
    /// path of the edited file.
    pub fn config_with(&self, edit: impl FnOnce(&mut toml::Table)) -> PathBuf {
        let mut table = self.config_table();
        edit(&mut table);
        let text = toml::to_string(&table).expect("the configuration serializes");
        let path = self.root().join(format!(
            "docket-{}.toml",
            self.edits.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, format!("format_version = 1\n\n{text}"))
            .expect("the edited configuration is written");
        path
    }

    /// The `docket` binary run as the loop's service runs it: nothing but the
    /// private `PATH` and what the fakes and the agent need.
    pub fn docket(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_docket"));
        command
            .env_clear()
            .env("PATH", &self.bin)
            .env("HOME", self.root().join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("SSH_AUTH_SOCK", &self.agent.socket)
            .env(docket_fakes::FORGE, self.forge.dir())
            .env(docket_fakes::STATE, &self.state);
        command
    }

    /// `docket run` for `date` with the world's configuration.
    pub fn run(&self, date: &str) -> Output {
        self.docket()
            .args(["run", "--config"])
            .arg(&self.config)
            .args(["--date", date])
            .output()
            .expect("docket runs")
    }

    pub fn ledger(&self) -> PathBuf {
        self.work.join("ledger")
    }

    /// Replaces the fake harnesses' plan and restarts their launch counts.
    pub fn plan(&self, plan: Value) {
        fs::write(self.state.join("plan.json"), plan.to_string()).expect("the plan is written");
        let _ = fs::remove_file(self.state.join("counts.json"));
    }

    /// The arguments of every `rad` call so far, in order.
    pub fn rad_calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.state.join("rad.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let call: Value = serde_json::from_str(line).expect("a journal line is JSON");
                call["argv"]
                    .as_array()
                    .expect("a call has argv")
                    .iter()
                    .map(|word| word.as_str().expect("an argument is text").to_string())
                    .collect()
            })
            .collect()
    }

    pub fn weforge_rid(&self) -> &str {
        WEFORGE_RID
    }

    /// The variables the fakes need, for code that launches them itself.
    pub fn fake_env(&self) -> Vec<(OsString, OsString)> {
        vec![
            ("PATH".into(), self.bin.clone().into_os_string()),
            (docket_fakes::FORGE.into(), self.forge.dir().into()),
            (
                docket_fakes::STATE.into(),
                self.state.clone().into_os_string(),
            ),
        ]
    }
}

/// Makes one commit on `main` in a scratch repository and pushes it to `bare`.
fn commit_to_main(source: &Path, bare: &Path) {
    fs::create_dir(source).expect("the source directory");
    fs::write(source.join("README.md"), "weforge\n").expect("a file to commit");
    let git = |args: &[&str]| {
        let output = Command::new(find_on_path("git"))
            .args(args)
            .current_dir(source)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.org")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.org")
            .output()
            .expect("git runs");
        succeeded(&output);
    };
    git(&["init", "--quiet", "--initial-branch", "main"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "Begin weforge",
    ]);
    git(&[
        "push",
        "--quiet",
        bare.to_str().expect("a UTF-8 path"),
        "main",
    ]);
}
