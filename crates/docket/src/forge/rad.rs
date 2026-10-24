//! The `rad` command: every call the works makes to the forge.

use super::issue::{Issue, IssueHistory, IssueState};
use super::patch::PatchState;
use crate::config::Config;
use crate::error::{Context, Error, Result};
use crate::process;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const ISSUE: &str = "xyz.radicle.issue";
const PATCH: &str = "xyz.radicle.patch";

/// Runs `rad` as the loop's identity. Each call sets `RAD_HOME`, captures the
/// output and, when `rad` exits non-zero, fails with its arguments, stderr and
/// stdout, where rad prints its errors. A call still running at its limit is
/// killed and fails.
#[derive(Clone, Debug)]
pub struct Rad {
    pub bin: PathBuf,
    pub rad_home: PathBuf,
    /// Variables set on every call, after the ones `rad` needs.
    pub env: Vec<(OsString, OsString)>,
    pub limits: Limits,
}

/// How long a `rad` call may run: `sync` and `clone` reach the network, and
/// every other call works on this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub network: Duration,
    pub local: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            network: process::NETWORK,
            local: process::LOCAL,
        }
    }
}

impl Rad {
    #[must_use]
    pub fn new(config: &Config) -> Rad {
        let mut env = Vec::new();
        if let Some(socket) = &config.identity.ssh_auth_sock {
            env.push((
                OsString::from("SSH_AUTH_SOCK"),
                socket.clone().into_os_string(),
            ));
        }
        Rad {
            bin: config.harnesses.rad_bin.clone(),
            rad_home: config.identity.rad_home.clone(),
            env,
            limits: Limits::default(),
        }
    }

    fn run(&self, args: &[OsString]) -> Result<String> {
        let shown = || {
            let words: Vec<_> = args.iter().map(|word| word.to_string_lossy()).collect();
            format!("rad {}", words.join(" "))
        };
        let limit = match args.first().and_then(|word| word.to_str()) {
            Some("sync" | "clone") => self.limits.network,
            _ => self.limits.local,
        };
        let output = process::output(
            Command::new(&self.bin)
                .args(args)
                .env("RAD_HOME", &self.rad_home)
                .envs(self.env.iter().map(|(name, value)| (name, value)))
                .stdin(Stdio::null()),
            limit,
        )
        .context(|| format!("cannot run {}", self.bin.display()))?;
        if !output.status.success() {
            // rad reports its errors on stdout and some tools it runs on stderr.
            let reasons: Vec<_> = [&output.stderr, &output.stdout]
                .into_iter()
                .map(|stream| String::from_utf8_lossy(stream).trim().to_string())
                .filter(|reason| !reason.is_empty())
                .collect();
            return Err(Error::new(format!(
                "{} failed ({}): {}",
                shown(),
                output.status,
                reasons.join("\n")
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn words<const N: usize>(&self, words: [&str; N]) -> Result<String> {
        self.run(&words.map(OsString::from))
    }

    /// The loop's own `did:key:` identifier.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad self`.
    pub fn self_did(&self) -> Result<String> {
        Ok(self.words(["self", "--did"])?.trim().to_string())
    }

    /// The loop's public key in OpenSSH format.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad self`.
    pub fn self_ssh_key(&self) -> Result<String> {
        Ok(self.words(["self", "--ssh-key"])?.trim().to_string())
    }

    /// The RID of the repository checked out at `path`.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad inspect`.
    pub fn repository_id(&self, path: &Path) -> Result<String> {
        Ok(self
            .run(&["inspect".into(), "--rid".into(), path.into()])?
            .trim()
            .to_string())
    }

    /// Fetches the repository from the network.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad sync`.
    pub fn sync_fetch(&self, rid: &str) -> Result<()> {
        self.words(["sync", "--fetch", rid]).map(drop)
    }

    /// Announces the repository's refs to the network, so the seed takes
    /// what the works wrote without announcing.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad sync`.
    pub fn sync_announce(&self, rid: &str) -> Result<()> {
        self.words(["sync", "--announce", rid]).map(drop)
    }

    /// Clones the repository into `into`.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad clone`.
    pub fn clone(&self, rid: &str, into: &Path) -> Result<()> {
        self.run(&["clone".into(), rid.into(), into.into()])
            .map(drop)
    }

    fn object_ids(&self, rid: &str, kind: &str) -> Result<Vec<String>> {
        let listing = self.words(["cob", "list", "--repo", rid, "--type", kind])?;
        Ok(listing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// The ids of every issue in the repository.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad cob list`.
    pub fn issue_ids(&self, rid: &str) -> Result<Vec<String>> {
        self.object_ids(rid, ISSUE)
    }

    /// The issue as it stands now.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad cob show`, or that its output is not an issue.
    pub fn issue(&self, rid: &str, id: &str) -> Result<Issue> {
        let shown = self.words([
            "cob", "show", "--repo", rid, "--type", ISSUE, "--object", id,
        ])?;
        Issue::parse(id, &shown)
    }

    /// Every operation on the issue.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad cob log`, or that its output is not a history.
    pub fn issue_history(&self, rid: &str, id: &str) -> Result<IssueHistory> {
        let log = self.words([
            "cob", "log", "--repo", rid, "--type", ISSUE, "--object", id, "--format", "json",
        ])?;
        IssueHistory::parse(&log)
    }

    /// Opens an issue without announcing it and returns its id, which `rad`
    /// prints on the `Issue` row of the header it shows.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad issue open`, or that its output names no issue.
    pub fn open_issue(&self, rid: &str, title: &str, description: &str) -> Result<String> {
        let shown = self.run(&[
            "issue".into(),
            "open".into(),
            "--repo".into(),
            rid.into(),
            "--no-announce".into(),
            format!("--title={title}").into(),
            format!("--description={description}").into(),
        ])?;
        shown
            .lines()
            .find_map(|line| {
                let row = line.trim_matches(|c: char| c.is_whitespace() || c == '│');
                let id = row.strip_prefix("Issue")?.trim();
                (id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .then(|| id.to_string())
            })
            .ok_or_else(|| Error::new(format!("rad issue open printed no issue id:\n{shown}")))
    }

    /// Comments on the issue without announcing it.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad issue comment`.
    pub fn comment(&self, rid: &str, issue: &str, body: &str) -> Result<()> {
        self.run(&[
            "issue".into(),
            "comment".into(),
            "--repo".into(),
            rid.into(),
            "--no-announce".into(),
            format!("--message={body}").into(),
            issue.into(),
        ])
        .map(drop)
    }

    /// Sets the issue's state without announcing it.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad issue state`.
    pub fn set_state(&self, rid: &str, issue: &str, state: IssueState) -> Result<()> {
        let flag = match state {
            IssueState::Open => "--open",
            IssueState::Closed => "--closed",
            IssueState::Solved => "--solved",
        };
        self.words([
            "issue",
            "state",
            "--repo",
            rid,
            "--no-announce",
            flag,
            issue,
        ])
        .map(drop)
    }

    /// The ids of every patch in the repository.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad cob list`.
    pub fn patch_ids(&self, rid: &str) -> Result<Vec<String>> {
        self.object_ids(rid, PATCH)
    }

    /// The patch as it stands now.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad cob show`, or that its output is not a patch.
    pub fn patch(&self, rid: &str, id: &str) -> Result<PatchState> {
        let shown = self.words([
            "cob", "show", "--repo", rid, "--type", PATCH, "--object", id,
        ])?;
        PatchState::parse(id, &shown)
    }

    /// The `did:key:` identifiers of the repository's delegates.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad inspect`.
    pub fn delegates(&self, rid: &str) -> Result<Vec<String>> {
        let listing = self.words(["inspect", "--delegates", rid])?;
        Ok(listing
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|word| word.starts_with("did:key:"))
            .map(str::to_string)
            .collect())
    }

    /// Makes the Git repository at `path` a public Radicle repository named
    /// `name` with `main` as its default branch, and returns its RID, which
    /// `rad init` prints on the line `Your Repository ID (RID) is <rid>`.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad init`, or that its output names no RID.
    pub fn init_repository(&self, path: &Path, name: &str) -> Result<String> {
        let shown = self.run(&[
            "init".into(),
            "--name".into(),
            name.into(),
            "--default-branch".into(),
            "main".into(),
            "--public".into(),
            "--no-confirm".into(),
            path.into(),
        ])?;
        shown
            .lines()
            .find_map(|line| line.trim().strip_prefix("Your Repository ID (RID) is "))
            .map(|rid| rid.trim().to_string())
            .ok_or_else(|| Error::new(format!("rad init printed no RID:\n{shown}")))
    }

    /// Adds a delegate to the repository's identity document.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad id update`.
    pub fn add_delegate(&self, rid: &str, did: &str) -> Result<()> {
        self.run(&[
            "id".into(),
            "update".into(),
            "--repo".into(),
            rid.into(),
            "--no-confirm".into(),
            format!("--title=Add delegate {did}").into(),
            "--delegate".into(),
            did.into(),
        ])
        .map(drop)
    }
}
