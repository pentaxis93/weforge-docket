//! The ledger's Git: creating the repository, committing under the loop's
//! key, and publishing by fetch, rebase and push, never by force.

use super::Ledger;
use super::readme::readme_text;
use crate::config::Config;
use crate::error::{Context, Error, Result};
use crate::forge::Rad;
use crate::launch::guards::UNGUARDED_HOOKS;
use crate::process;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// The name the README gives the loop.
const LOOP_NAME: &str = "docket";

/// The remote and branch the ledger is published to.
const REMOTE: &str = "rad";
const BRANCH: &str = "main";

/// Runs Git in a checkout of the ledger, committing as the loop and signing
/// with its key, which the ssh-agent holds.
#[derive(Clone, Debug)]
pub struct LedgerGit {
    clone: PathBuf,
    rad: Rad,
    /// The loop's public key as one OpenSSH line.
    signing_key: String,
    ssh_auth_sock: Option<PathBuf>,
}

/// What `publish` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Published {
    /// The remote's `main` is now `head`.
    Pushed { head: String },
    /// The local commits conflict with the remote's in these paths. The
    /// rebase is abandoned and nothing was pushed.
    Conflict { paths: Vec<String> },
}

impl LedgerGit {
    /// Opens the ledger checkout at `<work>/ledger`. A first run, which finds
    /// neither the checkout nor a configured RID, founds the ledger; a
    /// configured RID with no checkout is cloned.
    ///
    /// # Errors
    ///
    /// Returns the failure of the file system, Git or `rad`.
    pub fn open_or_create(config: &Config, rad: &Rad) -> Result<(LedgerGit, Ledger)> {
        let clone = config.work.join("ledger");
        let git = LedgerGit {
            clone: clone.clone(),
            rad: Clone::clone(rad),
            signing_key: rad.self_ssh_key()?,
            ssh_auth_sock: config.identity.ssh_auth_sock.clone(),
        };
        if !clone.exists() {
            match &config.ledger.rid {
                Some(rid) => {
                    fs::create_dir_all(&config.work)
                        .context(|| format!("cannot create {}", config.work.display()))?;
                    rad.clone(rid, &clone)?;
                }
                None => git.found(config)?,
            }
        }
        git.ensure_operator_delegate(&config.ledger.operator_did)?;
        let ledger = Ledger::open(&clone)?;
        Ok((git, ledger))
    }

    /// Makes the checkout, commits its first files and makes it a Radicle
    /// repository. A checkout that could not be made a Radicle repository is
    /// removed, so the next run founds the ledger again.
    fn found(&self, config: &Config) -> Result<()> {
        self.found_checkout(config).inspect_err(|_| {
            let _ = fs::remove_dir_all(&self.clone);
        })
    }

    fn found_checkout(&self, config: &Config) -> Result<()> {
        fs::create_dir_all(&self.clone)
            .context(|| format!("cannot create {}", self.clone.display()))?;
        self.run(&["init", "--quiet", "-b", BRANCH])?;
        let ledger = Ledger::open(&self.clone)?;
        ledger.write_readme(&readme_text(LOOP_NAME, ""))?;
        ledger.write_index("# The docket ledger\n\nNo run has completed yet.\n")?;
        self.commit_all("Found the docket ledger")?;
        self.rad
            .init_repository(&self.clone, &config.ledger.name)
            .map(drop)
    }

    /// Adds the operator to the ledger's delegates when they are not there, so
    /// a run that stopped after founding the ledger is completed by the next.
    fn ensure_operator_delegate(&self, operator_did: &str) -> Result<()> {
        let rid = self.rid()?;
        if self
            .rad
            .delegates(&rid)?
            .iter()
            .any(|did| did == operator_did)
        {
            return Ok(());
        }
        self.rad.add_delegate(&rid, operator_did)
    }

    /// The ledger's RID.
    ///
    /// # Errors
    ///
    /// Returns the failure of `rad inspect`.
    pub fn rid(&self) -> Result<String> {
        self.rad.repository_id(&self.clone)
    }

    /// Commits every change in the checkout, signed, and returns the commit;
    /// returns `None` when nothing changed.
    ///
    /// # Errors
    ///
    /// Returns the failure of Git.
    pub fn commit_all(&self, message: &str) -> Result<Option<String>> {
        self.run(&["add", "-A"])?;
        let staged = self.output(&["diff", "--cached", "--quiet"])?;
        match staged.status.code() {
            Some(0) => return Ok(None),
            Some(1) => {}
            _ => return Err(self.failure(&["diff", "--cached", "--quiet"], &staged)),
        }
        self.run(&["commit", "--quiet", "-S", "-m", message])?;
        self.run(&["rev-parse", "HEAD"]).map(Some)
    }

    /// Fetches the remote's `main`.
    ///
    /// # Errors
    ///
    /// Returns the failure of `git fetch`.
    pub fn fetch(&self) -> Result<()> {
        self.run(&["fetch", "--quiet", REMOTE, BRANCH]).map(drop)
    }

    /// Moves the checkout's `main` forward to the remote's when the remote
    /// has commits the checkout lacks and the checkout has none the remote
    /// lacks. Returns whether it moved. Diverged histories are left for
    /// `publish`, which rebases.
    ///
    /// # Errors
    ///
    /// Returns the failure of Git.
    pub fn fast_forward(&self) -> Result<bool> {
        let upstream = format!("{REMOTE}/{BRANCH}");
        if self.is_ancestor(&upstream)? || !self.is_ancestor_of("HEAD", &upstream)? {
            return Ok(false);
        }
        self.run(&["merge", "--quiet", "--ff-only", &upstream])
            .map(|_| true)
    }

    /// Puts the checkout's `main` on the remote's: fetches, rebases the local
    /// commits onto the remote's when it has moved, and pushes without force.
    /// Local commits that conflict with the remote's stop the publication and
    /// leave the checkout as it was.
    ///
    /// # Errors
    ///
    /// Returns the failure of Git, or that the remote does not hold the head
    /// after the push.
    pub fn publish(&self) -> Result<Published> {
        self.fetch()?;
        let upstream = format!("{REMOTE}/{BRANCH}");
        if !self.is_ancestor(&upstream)? {
            let rebase = ["rebase", "--quiet", "--gpg-sign", &upstream];
            let rebased = self.output(&rebase)?;
            if !rebased.status.success() {
                return self.abandon_rebase(&rebase, &rebased);
            }
        }
        let head = self.run(&["rev-parse", "HEAD"])?;
        // A push with nothing to update is skipped: Git sends the push options
        // after the commands, and a server with no command to run can exit
        // before they arrive, which kills the push with SIGPIPE.
        if self.run(&["rev-parse", &upstream])? != head {
            let target = format!("{BRANCH}:{BRANCH}");
            self.run(&["push", "--quiet", "-o", "no-sync", REMOTE, &target])?;
        }
        let remote = self.run(&["ls-remote", REMOTE, &format!("refs/heads/{BRANCH}")])?;
        if remote.split_whitespace().next() != Some(head.as_str()) {
            return Err(Error::new(format!(
                "the ledger's remote holds {:?} after the push, not {head}",
                remote.trim()
            )));
        }
        Ok(Published::Pushed { head })
    }

    /// Whether `commit` is `HEAD` or one of its ancestors.
    fn is_ancestor(&self, commit: &str) -> Result<bool> {
        self.is_ancestor_of(commit, "HEAD")
    }

    /// Whether `commit` is `descendant` or one of its ancestors.
    fn is_ancestor_of(&self, commit: &str, descendant: &str) -> Result<bool> {
        let args = ["merge-base", "--is-ancestor", commit, descendant];
        let checked = self.output(&args)?;
        match checked.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(self.failure(&args, &checked)),
        }
    }

    /// Ends a rebase that stopped: a conflict is reported by the paths it
    /// names, any other stop as the failure it is.
    fn abandon_rebase(&self, rebase: &[&str], stopped: &Output) -> Result<Published> {
        let unmerged = self.run(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "--name-only",
            "--diff-filter=U",
            "-z",
        ]);
        self.run(&["rebase", "--abort"])?;
        let paths: Vec<String> = unmerged?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect();
        if paths.is_empty() {
            Err(self.failure(rebase, stopped))
        } else {
            Ok(Published::Conflict { paths })
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut git = Command::new("git");
        git.current_dir(&self.clone)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("RAD_HOME", &self.rad.rad_home)
            .args(["-c", "gpg.format=ssh"])
            .arg("-c")
            .arg(format!("user.signingkey=key::{}", self.signing_key))
            .args(["-c", "user.name=Docket"])
            .args(["-c", "user.email=docket@weforge.build"])
            .args(["-c", "maintenance.auto=false"])
            .args(["-c", "gc.auto=0"])
            .arg("-c")
            .arg(format!("core.hooksPath={UNGUARDED_HOOKS}"))
            .args(args)
            .stdin(Stdio::null());
        if let Some(socket) = &self.ssh_auth_sock {
            git.env("SSH_AUTH_SOCK", socket);
        }
        git
    }

    fn output(&self, args: &[&str]) -> Result<Output> {
        process::output(&mut self.command(args), process::git_limit(args))
            .context(|| format!("cannot run git in {}", self.clone.display()))
    }

    /// Runs Git and returns its output without the final newline.
    fn run(&self, args: &[&str]) -> Result<String> {
        let output = self.output(args)?;
        if !output.status.success() {
            return Err(self.failure(args, &output));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.strip_suffix('\n').unwrap_or(&text).to_string())
    }

    fn failure(&self, args: &[&str], output: &Output) -> Error {
        Error::new(format!(
            "git {} in {} failed ({}): {}",
            args.join(" "),
            self.clone.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}
