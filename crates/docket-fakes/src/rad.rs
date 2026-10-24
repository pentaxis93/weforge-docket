//! The fake `rad`: the commands the works runs, answered from the fake forge
//! and printed in the shapes of rad 1.10.3. Any other command, or any option a
//! command does not take here, exits 64.

use crate::forge::{Forge, key, now_ms, sha1};
use crate::{FORGE, STATE};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const COMMANDS: [&str; 9] = [
    "self", "sync", "clone", "cob", "issue", "patch", "inspect", "init", "id",
];

/// Why a command did not finish.
enum Stop {
    /// The command or an option is not one the fake implements.
    Unsupported,
    /// The command failed, as rad's would.
    Failed(String),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Stop::Failed(error.to_string())
    }
}

type Outcome = Result<(), Stop>;

fn failed<T>(message: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Failed(message.into()))
}

pub fn main(args: &[String]) -> i32 {
    if let Err(error) = journal(args) {
        eprintln!("fake rad: the journal cannot be written: {error}");
        return 1;
    }
    match run(args) {
        Ok(()) => 0,
        Err(Stop::Unsupported) => {
            eprintln!("fake rad: unsupported: {}", args.join(" "));
            64
        }
        Err(Stop::Failed(message)) => {
            // Real rad prints its errors on stdout.
            println!("✗ Error: {message}");
            1
        }
    }
}

/// Appends the call to `rad.jsonl` in the state directory, when there is one.
fn journal(args: &[String]) -> io::Result<()> {
    let Some(state) = std::env::var_os(STATE) else {
        return Ok(());
    };
    let call = json!({"argv": args, "cwd": std::env::current_dir()?});
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(Path::new(&state).join("rad.jsonl"))?;
    writeln!(file, "{call}")
}

fn run(args: &[String]) -> Outcome {
    let command = args.first().map_or("", String::as_str);
    if !COMMANDS.contains(&command) {
        return Err(Stop::Unsupported);
    }
    let Some(dir) = std::env::var_os(FORGE) else {
        return failed(format!("{FORGE} is not set"));
    };
    let forge = Forge::open(Path::new(&dir));
    let rest = &args[1..];
    match command {
        "self" => self_command(&forge, rest),
        "sync" => sync(&forge, rest),
        "clone" => clone(&forge, rest),
        "cob" => cob(&forge, rest),
        "issue" => issue(&forge, rest),
        "patch" => patch(&forge, rest),
        "inspect" => inspect(&forge, rest),
        "init" => init(&forge, rest),
        _ => id(&forge, rest),
    }
}

/// An option a command takes; the first name is the one it is looked up by.
type Spec = &'static [&'static str];

const REPO: Spec = &["--repo", "-r"];
const PATCH_REPO: Spec = &["--repo"];
const NO_ANNOUNCE: Spec = &["--no-announce"];
const QUIET: Spec = &["--quiet", "-q"];

struct Options {
    values: Vec<(&'static str, String)>,
    flags: Vec<&'static str>,
    positional: Vec<String>,
}

impl Options {
    /// Sorts `words` into the options in `valued` and `flagged` and the
    /// positional words; any other option is unsupported.
    fn parse(words: &[String], valued: &[Spec], flagged: &[Spec]) -> Result<Options, Stop> {
        let mut options = Options {
            values: Vec::new(),
            flags: Vec::new(),
            positional: Vec::new(),
        };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                options.positional.extend(words.by_ref().cloned());
            } else if word.starts_with('-') && word.len() > 1 {
                let (name, inline) = match word.split_once('=') {
                    Some((name, value)) if word.starts_with("--") => (name, Some(value)),
                    _ => (word.as_str(), None),
                };
                if let Some(spec) = valued.iter().find(|spec| spec.contains(&name)) {
                    let value = match inline {
                        Some(value) => value.to_string(),
                        None => match words.next() {
                            Some(value) => value.clone(),
                            None => return failed(format!("{name} needs a value")),
                        },
                    };
                    options.values.push((spec[0], value));
                } else if let Some(spec) = flagged.iter().find(|spec| spec.contains(&name)) {
                    if inline.is_some() {
                        return Err(Stop::Unsupported);
                    }
                    options.flags.push(spec[0]);
                } else {
                    return Err(Stop::Unsupported);
                }
            } else {
                options.positional.push(word.clone());
            }
        }
        Ok(options)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(option, _)| *option == name)
            .map(|(_, value)| value.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(option, _)| *option == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    /// Unsupported unless every option given is in `allowed`.
    fn only(&self, allowed: &[&str]) -> Outcome {
        let given = self
            .values
            .iter()
            .map(|(name, _)| *name)
            .chain(self.flags.iter().copied());
        if given.into_iter().all(|name| allowed.contains(&name)) {
            Ok(())
        } else {
            Err(Stop::Unsupported)
        }
    }

    /// The single positional word, if any; more than one is unsupported.
    fn at_most_one(&self) -> Result<Option<&str>, Stop> {
        match self.positional.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one)),
            _ => Err(Stop::Unsupported),
        }
    }

    /// The single positional word, required.
    fn one(&self, what: &str) -> Result<&str, Stop> {
        match self.at_most_one()? {
            Some(word) => Ok(word),
            None => failed(format!("{what} is required")),
        }
    }
}

fn rid_of(text: &str) -> String {
    if text.starts_with("rad:") {
        text.to_string()
    } else {
        format!("rad:{text}")
    }
}

/// The repository the current directory is a clone of, by its `rad` remote.
fn rid_of_clone(forge: &Forge, directory: Option<&Path>) -> Result<String, Stop> {
    let mut git = Command::new("git");
    if let Some(directory) = directory {
        git.arg("-C").arg(directory);
    }
    let output = git.args(["remote", "get-url", "rad"]).output()?;
    if !output.status.success() {
        return failed("the current directory is not a Radicle repository");
    }
    let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let path = url.strip_prefix("file://").unwrap_or(&url);
    match forge.rid_of_git_dir(Path::new(path)) {
        Some(rid) => Ok(rid),
        None => failed(format!("remote rad {url} is not a repository of the forge")),
    }
}

/// The repository `--repo` names, or else the one the current directory
/// clones.
fn repo_of(forge: &Forge, options: &Options) -> Result<String, Stop> {
    match options.value("--repo") {
        Some(rid) => {
            let rid = rid_of(rid);
            forge.repository(&rid)?;
            Ok(rid)
        }
        None => rid_of_clone(forge, None),
    }
}

fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

fn self_command(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(rest, &[], &[&["--did"], &["--alias"], &["--ssh-key"]])?;
    if !options.positional.is_empty() || options.flags.len() != 1 {
        return Err(Stop::Unsupported);
    }
    let identity = forge.identity()?;
    match options.flags[0] {
        "--did" => println!("{}", identity.did),
        "--alias" => println!("{}", identity.alias),
        _ => println!("{}", identity.ssh_key),
    }
    Ok(())
}

fn sync(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(rest, &[], &[&["--fetch", "-f"], &["--announce", "-a"]])?;
    let rid = match options.at_most_one()? {
        Some(rid) => rid_of(rid),
        None => rid_of_clone(forge, None)?,
    };
    forge.repository(&rid)?;
    let fetch = options.flag("--fetch");
    let announce = options.flag("--announce");
    if fetch || !announce {
        println!("Fetching {rid} from the network, found 1 potential seed(s).");
        println!("✓ Target met: 1 seed(s)");
    }
    if announce || !fetch {
        println!("✓ Synced with 1 seed(s)");
    }
    Ok(())
}

fn clone(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(rest, &[], &[])?;
    let (rid, path) = match options.positional.as_slice() {
        [rid] => (rid_of(rid), None),
        [rid, path] => (rid_of(rid), Some(path.as_str())),
        _ => return Err(Stop::Unsupported),
    };
    let repository = forge.repository(&rid)?;
    let path = PathBuf::from(path.unwrap_or(&repository.name));
    let cloned = Command::new("git")
        .args(["clone", "--quiet", "-o", "rad"])
        .arg(forge.git_dir(&rid))
        .arg(&path)
        .output()?;
    if !cloned.status.success() {
        return failed(String::from_utf8_lossy(&cloned.stderr).trim());
    }
    let location = std::fs::canonicalize(&path).unwrap_or(path);
    println!(
        "✓ Repository successfully cloned under {}/",
        location.display()
    );
    Ok(())
}

fn cob(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(
        rest,
        &[REPO, &["--type", "-t"], &["--object", "-o"], &["--format"]],
        &[],
    )?;
    let action = options.one("a subcommand")?;
    if !["list", "log", "show"].contains(&action) {
        return Err(Stop::Unsupported);
    }
    let (rid, kind) = match (options.value("--repo"), options.value("--type")) {
        (Some(rid), Some(kind)) => (rid_of(rid), kind),
        _ => return failed("--repo and --type are required"),
    };
    forge.repository(&rid)?;
    if !["xyz.radicle.issue", "xyz.radicle.patch"].contains(&kind) {
        return Err(Stop::Unsupported);
    }
    let issues = kind == "xyz.radicle.issue";
    match action {
        "list" => {
            options.only(&["--repo", "--type"])?;
            let ids = if issues {
                forge.issue_ids(&rid)?
            } else {
                forge.patch_ids(&rid)?
            };
            for id in ids {
                println!("{id}");
            }
            Ok(())
        }
        "log" if issues => {
            options.only(&["--repo", "--type", "--object", "--format"])?;
            if options.value("--format") != Some("json") {
                return Err(Stop::Unsupported);
            }
            let object = options.value("--object").unwrap_or_default();
            for operation in forge.issue_log(&rid, object)? {
                println!("{operation}");
            }
            Ok(())
        }
        "show" => {
            options.only(&["--repo", "--type", "--object", "--format"])?;
            if options
                .value("--format")
                .is_some_and(|format| format != "json")
            {
                return Err(Stop::Unsupported);
            }
            let object = options.value("--object").unwrap_or_default();
            let view = if issues {
                forge.issue_view(&rid, object)?
            } else {
                forge.patch_view(&rid, object)?
            };
            println!("{view}");
            Ok(())
        }
        _ => Err(Stop::Unsupported),
    }
}

/// Lays `text` out in lines of at most 60 characters, as rad's text areas do.
fn wrap(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.trim().lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > 60 {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines
}

/// Draws `lines` in the rounded box rad prints around an issue or a comment.
fn boxed(lines: &[String]) -> String {
    let width = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let bar = "─".repeat(width + 2);
    let mut rows = vec![format!("╭{bar}╮")];
    rows.extend(lines.iter().map(|line| format!("│ {line:<width$} │")));
    rows.push(format!("╰{bar}╯"));
    rows.join("\n")
}

fn issue(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(
        rest,
        &[
            REPO,
            &["--title", "-t"],
            &["--description", "-d"],
            &["--message", "-m"],
            &["--reply-to"],
        ],
        &[
            NO_ANNOUNCE,
            QUIET,
            &["--open"],
            &["--closed"],
            &["--solved"],
        ],
    )?;
    let Some(action) = options.positional.first().map(String::as_str) else {
        return Err(Stop::Unsupported);
    };
    match action {
        "open" => issue_open(forge, &options),
        "comment" => issue_comment(forge, &options),
        "state" => issue_state(forge, &options),
        _ => Err(Stop::Unsupported),
    }
}

fn issue_open(forge: &Forge, options: &Options) -> Outcome {
    options.only(&[
        "--repo",
        "--title",
        "--description",
        "--no-announce",
        "--quiet",
    ])?;
    if options.positional.len() != 1 {
        return Err(Stop::Unsupported);
    }
    let identity = forge.identity()?;
    let rid = repo_of(forge, options)?;
    let (Some(title), Some(description)) =
        (options.value("--title"), options.value("--description"))
    else {
        return failed("aborting issue creation due to empty title or description");
    };
    let id = forge.open_issue(&rid, &identity.did, title, description, now_ms());
    if !options.flag("--quiet") {
        let mut lines = vec![
            format!("Title   {title}"),
            format!("Issue   {id}"),
            format!("Author  {} (you)", identity.alias),
            "Status  open".to_string(),
        ];
        if !description.trim().is_empty() {
            lines.push(String::new());
            lines.extend(wrap(description));
        }
        println!("{}", boxed(&lines));
    }
    Ok(())
}

fn issue_comment(forge: &Forge, options: &Options) -> Outcome {
    options.only(&[
        "--repo",
        "--message",
        "--reply-to",
        "--no-announce",
        "--quiet",
    ])?;
    if options.positional.len() != 2 {
        return Err(Stop::Unsupported);
    }
    let identity = forge.identity()?;
    let rid = repo_of(forge, options)?;
    let issue = forge.resolve_issue(&rid, &options.positional[1])?;
    let Some(message) = options.value("--message") else {
        return failed("a comment needs a message");
    };
    let reply_to = match options.value("--reply-to") {
        Some(prefix) => forge.issue_view(&rid, &issue)?["thread"]["comments"]
            .as_object()
            .and_then(|comments| comments.keys().find(|id| id.starts_with(prefix)))
            .cloned()
            .ok_or_else(|| Stop::Failed(format!("comment {prefix} not found")))?,
        None => issue.clone(),
    };
    let comment = forge.append_op(
        &rid,
        &issue,
        &identity.did,
        &[json!({"type": "comment", "body": message, "replyTo": reply_to})],
    );
    if options.flag("--quiet") {
        println!("{comment}");
    } else {
        let mut lines = vec![format!("{} (you) now {}", identity.alias, short(&comment))];
        lines.extend(wrap(message));
        println!("{}", boxed(&lines));
    }
    Ok(())
}

fn issue_state(forge: &Forge, options: &Options) -> Outcome {
    options.only(&[
        "--repo",
        "--open",
        "--closed",
        "--solved",
        "--no-announce",
        "--quiet",
    ])?;
    if options.positional.len() != 2 {
        return Err(Stop::Unsupported);
    }
    let identity = forge.identity()?;
    let rid = repo_of(forge, options)?;
    let issue = forge.resolve_issue(&rid, &options.positional[1])?;
    let (state, word) = match (
        options.flag("--open"),
        options.flag("--closed"),
        options.flag("--solved"),
    ) {
        (true, false, false) => (json!({"status": "open"}), "open"),
        (false, true, false) => (json!({"status": "closed", "reason": "other"}), "closed"),
        (false, false, true) => (json!({"status": "closed", "reason": "solved"}), "solved"),
        _ => return failed("expected one of --open, --closed or --solved"),
    };
    forge.append_op(
        &rid,
        &issue,
        &identity.did,
        &[json!({"type": "lifecycle", "state": state})],
    );
    if !options.flag("--quiet") {
        println!("✓ Issue {} is now {word}", short(&issue));
    }
    Ok(())
}

fn patch(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(
        rest,
        &[PATCH_REPO, &["--revision", "-r"], &["--message", "-m"]],
        &[
            NO_ANNOUNCE,
            QUIET,
            &["--accept"],
            &["--reject"],
            &["--no-message"],
        ],
    )?;
    if options.positional.first().map(String::as_str) != Some("review") {
        return Err(Stop::Unsupported);
    }
    options.only(&[
        "--repo",
        "--revision",
        "--message",
        "--accept",
        "--reject",
        "--no-message",
        "--no-announce",
        "--quiet",
    ])?;
    if options.positional.len() != 2 {
        return Err(Stop::Unsupported);
    }
    let identity = forge.identity()?;
    let rid = repo_of(forge, &options)?;
    let patch = forge.resolve_patch(&rid, &options.positional[1])?;
    let view = forge.patch_view(&rid, &patch)?;
    let revisions: Vec<&String> = view["revisions"]
        .as_object()
        .map(|revisions| revisions.keys().collect())
        .unwrap_or_default();
    let revision = match options.value("--revision") {
        Some(prefix) => revisions.iter().find(|id| id.starts_with(prefix)),
        None => revisions.first(),
    }
    .map(|id| (*id).clone())
    .ok_or_else(|| Stop::Failed("revision not found".into()))?;
    let verdict = match (options.flag("--accept"), options.flag("--reject")) {
        (true, true) => return failed("--accept and --reject cannot be combined"),
        (true, false) => Some("accept"),
        (false, true) => Some("reject"),
        (false, false) => None,
    };
    let summary = options.all("--message").join("\n\n");
    if verdict.is_none() && summary.is_empty() {
        return failed("expected one of `--accept` or `--reject`, or supply a review message");
    }
    forge.review(&rid, &patch, &revision, &identity.did, verdict, &summary);
    let outcome = match verdict {
        Some("accept") => "accepted",
        Some(_) => "rejected",
        None => "reviewed",
    };
    println!("✓ Patch {} {outcome}", short(&patch));
    Ok(())
}

fn inspect(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(rest, &[REPO], &[&["--rid"], &["--delegates"]])?;
    if options.flags.len() != 1 {
        return Err(Stop::Unsupported);
    }
    let target = options.at_most_one()?;
    let rid = match (options.value("--repo"), target) {
        (Some(_), Some(_)) => return Err(Stop::Unsupported),
        (Some(rid), None) => rid_of(rid),
        (None, Some(target)) if target.starts_with("rad:") => target.to_string(),
        (None, Some(path)) => rid_of_clone(forge, Some(Path::new(path)))?,
        (None, None) => rid_of_clone(forge, None)?,
    };
    let repository = forge.repository(&rid)?;
    if options.flag("--rid") {
        println!("{rid}");
        return Ok(());
    }
    let identity = forge.identity()?;
    for did in repository.delegates {
        if did == identity.did {
            println!("{did} ({})", identity.alias);
        } else {
            println!("{did}");
        }
    }
    Ok(())
}

/// 27 random base58 characters after the `z`, the length of a real RID.
fn new_rid() -> io::Result<String> {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut bytes = [0_u8; 27];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let characters: String = bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect();
    Ok(format!("rad:z{characters}"))
}

fn init(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(
        rest,
        &[&["--name"], &["--description"], &["--default-branch"]],
        &[&["--public"], &["--private"], &["--no-confirm"]],
    )?;
    let path = match options.at_most_one()? {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir()?,
    };
    let git = |args: &[&str]| -> io::Result<std::process::Output> {
        Command::new("git").arg("-C").arg(&path).args(args).output()
    };
    if !git(&["rev-parse", "--git-dir"])?.status.success() {
        return failed("the directory is not a Git repository");
    }
    let existing = git(&["remote", "get-url", "rad"])?;
    if existing.status.success() {
        return failed(format!(
            "repository is already initialized with remote {}",
            String::from_utf8_lossy(&existing.stdout).trim()
        ));
    }
    let path = std::fs::canonicalize(&path)?;
    let name = match options.value("--name") {
        Some(name) => name.to_string(),
        None => path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    };
    let branch = if let Some(branch) = options.value("--default-branch") {
        branch.to_string()
    } else {
        let current = git(&["symbolic-ref", "--short", "HEAD"])?;
        String::from_utf8_lossy(&current.stdout).trim().to_string()
    };
    if branch.is_empty() {
        return failed("the repository has no branch to make its default");
    }
    let identity = forge.identity()?;
    let rid = new_rid()?;
    forge.create_repository_on(&rid, &name, &branch, &[&identity.did])?;
    let bare = forge.git_dir(&rid);
    let bare = bare.to_string_lossy();
    for args in [
        vec!["remote", "add", "rad", &bare],
        vec!["push", "--quiet", "--set-upstream", "rad", &branch],
    ] {
        let output = git(&args)?;
        if !output.status.success() {
            return failed(String::from_utf8_lossy(&output.stderr).trim());
        }
    }
    let visibility = if options.flag("--private") {
        "private"
    } else {
        "public"
    };
    println!();
    println!(
        "Initializing {visibility} Radicle 👾 repository in {}",
        path.display()
    );
    println!();
    println!("✓ Repository {name} created.");
    println!();
    println!("Your Repository ID (RID) is {rid}");
    println!("You can show it any time by running `rad .` from this directory.");
    println!();
    println!("To push changes, run `git push`.");
    Ok(())
}

fn id(forge: &Forge, rest: &[String]) -> Outcome {
    let options = Options::parse(
        rest,
        &[
            &["--delegate", "-d"],
            PATCH_REPO,
            &["--title"],
            &["--description"],
        ],
        &[&["--no-confirm"], QUIET],
    )?;
    if options.positional != ["update"] {
        return Err(Stop::Unsupported);
    }
    let rid = repo_of(forge, &options)?;
    let delegates = options.all("--delegate");
    if delegates.is_empty() {
        return Err(Stop::Unsupported);
    }
    for did in &delegates {
        if !did.starts_with("did:key:") || key(did).is_empty() {
            return failed(format!("{did} is not a DID"));
        }
        forge.add_delegate(&rid, did)?;
    }
    let revision = sha1(&format!("{rid}\n{delegates:?}\n{}", now_ms()));
    if options.flag("--quiet") {
        println!("{revision}");
    } else {
        println!("✓ Identity revision {revision} created");
    }
    Ok(())
}
