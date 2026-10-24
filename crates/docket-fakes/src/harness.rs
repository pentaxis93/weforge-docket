//! The fake `claude` and `codex`: read the prompt, journal the launch, follow
//! the role's next planned launch action by action, and print what the
//! harness prints.
//!
//! ```text
//! <state>/plan.json         role -> [launch, …], each launch [action, …]
//! <state>/counts.json       role -> launches consumed so far
//! <state>/journal.jsonl     one line per launch: program, argv, prompt, cwd, pid
//! <state>/actions.jsonl     each `git`, `rad` and `push_ref` action's exit status and stderr
//! <state>/tool-calls.jsonl  each tool call and its answer
//! ```
//!
//! The tool server starts at the launch's first `call`, so a launch that
//! calls no tool never initializes it.

use crate::forge::Forge;
use crate::tools::Client;
use crate::{FORGE, STATE};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

pub const PLAN: &str = "plan.json";
pub const COUNTS: &str = "counts.json";
pub const JOURNAL: &str = "journal.jsonl";
pub const ACTIONS: &str = "actions.jsonl";
pub const TOOL_CALLS: &str = "tool-calls.jsonl";
/// What `$PATCH` in an action stands for: the patch this launch opened, or
/// else the one its prompt names.
pub const PATCH: &str = "$PATCH";
/// How long a `wait_for` waits before the fake gives up.
const WAIT_LIMIT: Duration = Duration::from_secs(120);

pub fn main(program: &str, args: &[String]) -> i32 {
    let mut prompt = String::new();
    if std::io::stdin().read_to_string(&mut prompt).is_err() {
        eprintln!("fake {program}: the prompt is not UTF-8");
        return 3;
    }
    let Some(state) = std::env::var_os(STATE).map(PathBuf::from) else {
        eprintln!("fake {program}: {STATE} is not set");
        return 3;
    };
    let (Some(role), Some(_session)) = (value(&prompt, "role"), value(&prompt, "session")) else {
        eprintln!("fake {program}: the prompt names no role or no session");
        return 3;
    };
    let launch = json!({
        "program": program,
        "argv": args,
        "prompt": prompt,
        "cwd": std::env::current_dir().ok(),
        "pid": std::process::id(),
    });
    if let Err(error) = append_line(&state.join(JOURNAL), &launch) {
        eprintln!("fake {program}: {error}");
        return 3;
    }
    let actions = match next_launch(&state, role) {
        Ok(actions) => actions,
        Err(error) => {
            eprintln!("fake {program}: {error}");
            return 3;
        }
    };
    let requested = args
        .iter()
        .position(|arg| arg == "--model")
        .and_then(|position| args.get(position + 1))
        .map_or("", String::as_str);
    let served = actions
        .iter()
        .find_map(|action| action["served_model"].as_str())
        .unwrap_or(requested);
    if program == "claude" {
        let mut init = json!({"type": "system", "subtype": "init", "model": served, "mcp_servers": [{"name": "docket", "status": "connected"}]});
        // An empty served model stands for a harness that names none.
        if served.is_empty()
            && let Some(init) = init.as_object_mut()
        {
            init.remove("model");
        }
        println!("{init}");
    } else {
        println!("{}", json!({"type": "thread.started"}));
    }
    let mut worker = Worker {
        program,
        args,
        state: &state,
        role,
        prompt: &prompt,
        client: None,
        patch: None,
    };
    for action in &actions {
        match worker.act(action) {
            Ok(None) => {}
            Ok(Some(code)) => return code,
            Err(problem) => {
                eprintln!("fake {program}: {problem}");
                return 4;
            }
        }
    }
    let closing = format!("Fake {role} finished.");
    if program == "claude" {
        println!("{}", json!({"type": "result", "result": closing}));
    } else {
        println!("{}", json!({"type": "turn.completed"}));
        if let Some(file) = args
            .iter()
            .position(|arg| arg == "--output-last-message")
            .and_then(|position| args.get(position + 1))
            && let Err(error) = fs::write(file, &closing)
        {
            eprintln!("fake {program}: cannot write {file}: {error}");
            return 4;
        }
    }
    0
}

/// The value of the prompt's `- <label>: <value>` line.
pub fn value<'a>(prompt: &'a str, label: &str) -> Option<&'a str> {
    let prefix = format!("- {label}: ");
    prompt
        .lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
}

fn append_line(path: &Path, value: &Value) -> Result<(), String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| writeln!(file, "{value}"))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn read_json(path: &Path) -> Result<Option<Value>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("{} is not JSON: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// The role's next planned launch, counted as consumed.
fn next_launch(state: &Path, role: &str) -> Result<Vec<Value>, String> {
    let plan = read_json(&state.join(PLAN))?.unwrap_or_else(|| json!({}));
    let counts_path = state.join(COUNTS);
    let mut counts = read_json(&counts_path)?.unwrap_or_else(|| json!({}));
    let index = counts[role].as_u64().unwrap_or(0);
    counts[role] = json!(index + 1);
    fs::write(&counts_path, counts.to_string())
        .map_err(|error| format!("cannot write {}: {error}", counts_path.display()))?;
    let launch = usize::try_from(index)
        .ok()
        .and_then(|index| plan[role].as_array()?.get(index));
    match launch {
        Some(Value::Array(actions)) => Ok(actions.clone()),
        Some(other) => Err(format!("launch {index} of {role} is not a list: {other}")),
        None => Err(format!("the plan has no launch {index} for {role}")),
    }
}

/// The launch in progress.
struct Worker<'a> {
    program: &'a str,
    args: &'a [String],
    state: &'a Path,
    role: &'a str,
    prompt: &'a str,
    client: Option<Client>,
    /// The patch this launch opened.
    patch: Option<String>,
}

impl Worker<'_> {
    /// Performs one action; `Some` is the exit status the launch ends with.
    fn act(&mut self, action: &Value) -> Result<Option<i32>, String> {
        if let Some(tool) = action["call"].as_str() {
            self.call(tool, &action["arguments"])?;
        } else if let Some(commit) = action.get("commit") {
            let message = action["message"].as_str().unwrap_or("A change");
            commit_file(commit, message)?;
        } else if let Some(patch) = action.get("push_patch") {
            self.push_patch(patch)?;
        } else if let Some(patch) = action["push_revision"].as_str() {
            self.push_revision(patch)?;
        } else if let Some(name) = action["push_ref"].as_str() {
            let output = git(&["push", "--quiet", "rad", &format!("HEAD:{name}")])?;
            self.journal_action(&json!({"push_ref": name}), &output)?;
        } else if let Some(words) = action["git"].as_array() {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            let output = git(&words)?;
            self.journal_action(&json!({"git": words}), &output)?;
            if !output.status.success() {
                return Err(format!(
                    "git {} failed: {}",
                    words.join(" "),
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        } else if let Some(words) = action["rad"].as_array() {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            let output = Command::new("rad")
                .args(&words)
                .output()
                .map_err(|error| format!("cannot run rad: {error}"))?;
            self.journal_action(&json!({"rad": words}), &output)?;
        } else if let Some(verdict) = action["review"].as_str() {
            self.review(verdict, action["message"].as_str().unwrap_or_default())?;
        } else if let Some(code) = action["exit"].as_i64() {
            return Ok(Some(i32::try_from(code).unwrap_or(1)));
        } else if let Some(name) = action["wait_for"].as_str() {
            wait_for(&self.state.join(name))?;
        } else if action.get("served_model").is_none() {
            return Err(format!("unknown action {action}"));
        }
        Ok(None)
    }

    /// The patch `$PATCH` stands for.
    fn patch(&self) -> Result<String, String> {
        self.patch
            .clone()
            .or_else(|| value(self.prompt, "patch").map(String::from))
            .ok_or_else(|| "no patch was opened and the prompt names none".to_string())
    }

    /// `arguments` with `$PATCH` replaced, when there is a patch to stand for.
    fn substituted(&self, arguments: &Value) -> Value {
        match arguments {
            Value::String(text) if text.contains(PATCH) => match self.patch() {
                Ok(patch) => Value::String(text.replace(PATCH, &patch)),
                Err(_) => arguments.clone(),
            },
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.substituted(v)).collect())
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, v)| (key.clone(), self.substituted(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> Result<(), String> {
        let arguments = self.substituted(arguments);
        if self.client.is_none() {
            self.client = Client::from_argv(self.program, self.args)?;
        }
        let client = self.client.as_mut().ok_or_else(|| {
            format!("{tool} was called, but the launch line names no tool server")
        })?;
        let (is_error, text) = client.call(tool, &arguments)?;
        append_line(
            &self.state.join(TOOL_CALLS),
            &json!({"role": self.role, "tool": tool, "arguments": arguments, "is_error": is_error, "text": text}),
        )
    }

    fn journal_action(&self, action: &Value, output: &Output) -> Result<(), String> {
        append_line(
            &self.state.join(ACTIONS),
            &json!({
                "role": self.role,
                "action": action,
                "status": output.status.code(),
                "stderr": String::from_utf8_lossy(&output.stderr),
            }),
        )
    }

    /// Opens a patch of `HEAD` over its merge base with the target, or over
    /// the commit its `base` names as `-o patch.base` would, and pushes it to
    /// the patch's branch, as `git push rad HEAD:refs/patches` would.
    fn push_patch(&mut self, patch: &Value) -> Result<(), String> {
        let title = patch["title"].as_str().unwrap_or("A patch");
        let description = patch["description"].as_str().unwrap_or_default();
        let checkout = Checkout::here()?;
        let base = match patch["base"].as_str() {
            Some(named) => text_of(&git(&["rev-parse", named])?)?,
            None => checkout.base.clone(),
        };
        let id = checkout.forge.open_patch(
            &checkout.rid,
            &checkout.did,
            title,
            &base,
            &checkout.head,
            description,
        );
        push_patch_branch(&id, false)?;
        self.patch = Some(id);
        Ok(())
    }

    /// Pushes `HEAD` as a new revision of the patch.
    fn push_revision(&mut self, patch: &str) -> Result<(), String> {
        let patch = if patch == PATCH {
            self.patch()?
        } else {
            patch.to_string()
        };
        let checkout = Checkout::here()?;
        push_patch_branch(&patch, true)?;
        checkout.forge.add_revision(
            &checkout.rid,
            &patch,
            &checkout.did,
            &checkout.base,
            &checkout.head,
            "Revised.",
        );
        Ok(())
    }

    /// Reviews the patch's latest revision as the forge's identity.
    fn review(&self, verdict: &str, message: &str) -> Result<(), String> {
        let patch = self.patch()?;
        let checkout = Checkout::here()?;
        let view = checkout
            .forge
            .patch_view(&checkout.rid, &patch)
            .map_err(|error| error.to_string())?;
        let revision = view["revisions"]
            .as_object()
            .and_then(|revisions| revisions.keys().next_back().cloned())
            .ok_or_else(|| format!("patch {patch} has no revision"))?;
        checkout.forge.review(
            &checkout.rid,
            &patch,
            &revision,
            &checkout.did,
            Some(verdict),
            message,
        );
        Ok(())
    }
}

/// The clone the worker runs in, as the forge knows it, and its `HEAD`
/// over the target branch.
struct Checkout {
    forge: Forge,
    rid: String,
    did: String,
    base: String,
    head: String,
}

impl Checkout {
    fn here() -> Result<Checkout, String> {
        let forge = Forge::open(Path::new(
            &std::env::var_os(FORGE).ok_or_else(|| format!("{FORGE} is not set"))?,
        ));
        let url = text_of(&git(&["remote", "get-url", "rad"])?)?;
        let path = url.strip_prefix("file://").unwrap_or(&url);
        let rid = forge
            .rid_of_git_dir(Path::new(path))
            .ok_or_else(|| format!("remote rad {url} is not a repository of the forge"))?;
        let target = forge
            .repository(&rid)
            .map_err(|error| error.to_string())?
            .default_branch;
        let did = forge.identity().map_err(|error| error.to_string())?.did;
        let base = text_of(&git(&["merge-base", "HEAD", &format!("rad/{target}")])?)?;
        let head = text_of(&git(&["rev-parse", "HEAD"])?)?;
        Ok(Checkout {
            forge,
            rid,
            did,
            base,
            head,
        })
    }
}

fn push_patch_branch(patch: &str, force: bool) -> Result<(), String> {
    let refspec = format!(
        "{}HEAD:refs/heads/patches/{patch}",
        if force { "+" } else { "" }
    );
    text_of(&git(&[
        "push", "--quiet", "-o", "no-sync", "rad", &refspec,
    ])?)
    .map(drop)
}

/// Writes the file and commits it as the loop's author.
fn commit_file(commit: &Value, message: &str) -> Result<(), String> {
    let path = commit["path"].as_str().ok_or("a commit names no path")?;
    let content = commit["content"].as_str().unwrap_or_default();
    let file = Path::new(path);
    if let Some(parent) = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| format!("cannot create {path}: {error}"))?;
    }
    fs::write(file, content).map_err(|error| format!("cannot write {path}: {error}"))?;
    text_of(&git(&["add", "--", path])?)?;
    text_of(&git(&[
        "-c",
        "user.name=Docket",
        "-c",
        "user.email=docket@weforge.build",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        message,
    ])?)
    .map(drop)
}

fn wait_for(path: &Path) -> Result<(), String> {
    let deadline = Instant::now() + WAIT_LIMIT;
    while !path.exists() {
        if Instant::now() > deadline {
            return Err(format!("{} never appeared", path.display()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Git in the worker's directory, with the worker's environment.
fn git(args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .args(args)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))
}

/// A successful command's trimmed standard output, or its failure.
fn text_of(output: &Output) -> Result<String, String> {
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}
