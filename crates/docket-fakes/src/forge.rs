//! A Radicle forge kept in files, so tests can build the world the works finds
//! and read what it leaves.
//!
//! ```text
//! <forge>/identity.json              the identity the fake `rad` acts as
//! <forge>/repos/<rid>/repo.json      name, default branch and delegates
//! <forge>/repos/<rid>/git/           a bare repository, the clones' remote `rad`
//! <forge>/repos/<rid>/issues.json    issue id -> the operations on it
//! <forge>/repos/<rid>/patches.json   patch id -> the patch, as `rad cob show` prints it
//! ```
//!
//! Authors are DIDs here and keys (a DID without `did:key:`) where Radicle
//! prints them as keys. Timestamps are milliseconds, as Radicle keeps them.

use serde_json::{Map, Value, json};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = io::Result<T>;

/// The operator of the fake node: the identity `rad self` reports and the
/// author of everything the fake `rad` writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub did: String,
    pub alias: String,
    pub ssh_key: String,
}

/// A repository's `repo.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub rid: String,
    pub name: String,
    pub default_branch: String,
    pub delegates: Vec<String>,
}

/// A patch's state as `rad cob show` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchStateView {
    pub status: String,
    /// The revision that was merged, once `status` is `merged`.
    pub revision: Option<String>,
    /// The commit the target branch holds for it, once `status` is `merged`.
    pub commit: Option<String>,
}

impl PatchStateView {
    pub fn is_merged(&self) -> bool {
        self.status == "merged"
    }

    pub fn to_json(&self) -> Value {
        let mut state = Map::new();
        state.insert("status".into(), json!(self.status));
        if let Some(revision) = &self.revision {
            state.insert("revision".into(), json!(revision));
        }
        if let Some(commit) = &self.commit {
            state.insert("commit".into(), json!(commit));
        }
        Value::Object(state)
    }
}

/// A DID without its `did:key:` prefix, which is how Radicle prints an author.
pub fn key(did: &str) -> &str {
    did.strip_prefix("did:key:").unwrap_or(did)
}

/// The current time in milliseconds since the epoch.
pub fn now_ms() -> u64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch");
    u64::try_from(elapsed.as_millis()).expect("the time fits in 64 bits")
}

pub fn failure(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// The 40-hex SHA-1 Git gives `content`.
pub fn sha1(content: &str) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git hashes");
    child
        .stdin
        .take()
        .expect("git has a stdin")
        .write_all(content.as_bytes())
        .expect("git reads its input");
    let output = child.wait_with_output().expect("git finishes");
    String::from_utf8(output.stdout)
        .expect("git prints hex")
        .trim()
        .to_string()
}

/// Runs Git in a bare repository, free of the user's and the system's
/// configuration.
fn git(git_dir: &Path, args: &[&str]) -> io::Result<std::process::Output> {
    Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
}

fn read_json(path: &Path) -> Result<Value> {
    let bytes = std::fs::read(path)
        .map_err(|error| failure(format!("{} cannot be read: {error}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| failure(format!("{} is not JSON: {error}", path.display())))
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let staged = path.with_extension("json.tmp");
    let mut text = serde_json::to_string_pretty(value).expect("a JSON value serializes");
    text.push('\n');
    std::fs::write(&staged, text)?;
    std::fs::rename(staged, path)
}

fn str_of<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .ok_or_else(|| failure(format!("{field} is missing")))
}

/// A forge directory.
#[derive(Clone, Debug)]
pub struct Forge {
    dir: PathBuf,
}

impl Forge {
    pub fn open(dir: &Path) -> Forge {
        Forge {
            dir: dir.to_path_buf(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn write_identity(&self, did: &str, alias: &str, ssh_key: &str) {
        std::fs::create_dir_all(&self.dir).expect("the forge directory is created");
        write_json(
            &self.dir.join("identity.json"),
            &json!({"did": did, "alias": alias, "ssh_key": ssh_key}),
        )
        .expect("the identity is written");
    }

    pub fn identity(&self) -> Result<Identity> {
        let value = read_json(&self.dir.join("identity.json"))?;
        Ok(Identity {
            did: str_of(&value, "did")?.to_string(),
            alias: str_of(&value, "alias")?.to_string(),
            ssh_key: str_of(&value, "ssh_key")?.to_string(),
        })
    }

    pub fn repo_dir(&self, rid: &str) -> PathBuf {
        self.dir.join("repos").join(rid)
    }

    /// The bare repository that plays the repository's storage.
    pub fn git_dir(&self, rid: &str) -> PathBuf {
        self.repo_dir(rid).join("git")
    }

    /// Creates the repository on `main`.
    pub fn create_repository(&self, rid: &str, name: &str, delegates: &[&str]) -> Result<()> {
        self.create_repository_on(rid, name, "main", delegates)
    }

    pub fn create_repository_on(
        &self,
        rid: &str,
        name: &str,
        default_branch: &str,
        delegates: &[&str],
    ) -> Result<()> {
        let repo = self.repo_dir(rid);
        std::fs::create_dir_all(&repo)?;
        let bare = self.git_dir(rid);
        let created = Command::new("git")
            .args([
                "init",
                "--bare",
                "--quiet",
                "--initial-branch",
                default_branch,
            ])
            .arg(&bare)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()?;
        if !created.status.success() {
            return Err(failure(String::from_utf8_lossy(&created.stderr).trim()));
        }
        let configured = git(&bare, &["config", "receive.advertisePushOptions", "true"])?;
        if !configured.status.success() {
            return Err(failure(String::from_utf8_lossy(&configured.stderr).trim()));
        }
        write_json(
            &repo.join("repo.json"),
            &json!({"name": name, "default_branch": default_branch, "delegates": delegates}),
        )?;
        write_json(&repo.join("issues.json"), &json!({}))?;
        write_json(&repo.join("patches.json"), &json!({}))
    }

    /// The rids of the forge's repositories, in order.
    pub fn repositories(&self) -> Result<Vec<String>> {
        let mut rids = Vec::new();
        let listing = match std::fs::read_dir(self.dir.join("repos")) {
            Ok(listing) => listing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(rids),
            Err(error) => return Err(error),
        };
        for entry in listing {
            rids.push(entry?.file_name().to_string_lossy().into_owned());
        }
        rids.sort();
        Ok(rids)
    }

    pub fn repository(&self, rid: &str) -> Result<Repository> {
        let path = self.repo_dir(rid).join("repo.json");
        if !path.exists() {
            return Err(failure(format!("repository {rid} not found")));
        }
        let value = read_json(&path)?;
        Ok(Repository {
            rid: rid.to_string(),
            name: str_of(&value, "name")?.to_string(),
            default_branch: str_of(&value, "default_branch")?.to_string(),
            delegates: value["delegates"]
                .as_array()
                .ok_or_else(|| failure("delegates is missing"))?
                .iter()
                .filter_map(|did| did.as_str().map(str::to_string))
                .collect(),
        })
    }

    /// The repository whose bare repository is `git_dir`.
    pub fn rid_of_git_dir(&self, git_dir: &Path) -> Option<String> {
        let wanted = std::fs::canonicalize(git_dir).ok()?;
        self.repositories()
            .ok()?
            .into_iter()
            .find(|rid| std::fs::canonicalize(self.git_dir(rid)).is_ok_and(|dir| dir == wanted))
    }

    pub fn add_delegate(&self, rid: &str, did: &str) -> Result<()> {
        let path = self.repo_dir(rid).join("repo.json");
        let mut value = read_json(&path)?;
        let delegates = value["delegates"]
            .as_array_mut()
            .ok_or_else(|| failure("delegates is missing"))?;
        if !delegates.iter().any(|delegate| delegate == did) {
            delegates.push(json!(did));
        }
        write_json(&path, &value)
    }

    fn issues(&self, rid: &str) -> Result<Map<String, Value>> {
        match read_json(&self.repo_dir(rid).join("issues.json"))? {
            Value::Object(issues) => Ok(issues),
            _ => Err(failure("issues.json is not an object")),
        }
    }

    fn save_issues(&self, rid: &str, issues: Map<String, Value>) {
        write_json(
            &self.repo_dir(rid).join("issues.json"),
            &Value::Object(issues),
        )
        .expect("issues.json is written");
    }

    fn patches(&self, rid: &str) -> Result<Map<String, Value>> {
        match read_json(&self.repo_dir(rid).join("patches.json"))? {
            Value::Object(patches) => Ok(patches),
            _ => Err(failure("patches.json is not an object")),
        }
    }

    fn save_patches(&self, rid: &str, patches: Map<String, Value>) {
        write_json(
            &self.repo_dir(rid).join("patches.json"),
            &Value::Object(patches),
        )
        .expect("patches.json is written");
    }

    /// The issue ids, in order.
    pub fn issue_ids(&self, rid: &str) -> Result<Vec<String>> {
        let mut ids: Vec<String> = self.issues(rid)?.keys().cloned().collect();
        ids.sort();
        Ok(ids)
    }

    /// The patch ids, in order.
    pub fn patch_ids(&self, rid: &str) -> Result<Vec<String>> {
        let mut ids: Vec<String> = self.patches(rid)?.keys().cloned().collect();
        ids.sort();
        Ok(ids)
    }

    /// The full id that `prefix` abbreviates among the issues.
    pub fn resolve_issue(&self, rid: &str, prefix: &str) -> Result<String> {
        resolve(&self.issue_ids(rid)?, prefix, "issue")
    }

    /// The full id that `prefix` abbreviates among the patches.
    pub fn resolve_patch(&self, rid: &str, prefix: &str) -> Result<String> {
        resolve(&self.patch_ids(rid)?, prefix, "patch")
    }

    /// Opens an issue whose description is `body`; its id is the SHA-1 of its
    /// content.
    pub fn open_issue(
        &self,
        rid: &str,
        author_did: &str,
        title: &str,
        body: &str,
        timestamp: u64,
    ) -> String {
        let actions = json!([
            {"type": "comment", "body": body},
            {"type": "edit", "title": title},
        ]);
        let id = sha1(&format!("{rid}\n{author_did}\n{timestamp}\n{actions}"));
        let mut issues = self.issues(rid).expect("issues.json is read");
        issues.insert(
            id.clone(),
            json!({"ops": [{
                "id": id,
                "author": author_did,
                "timestamp": timestamp,
                "actions": actions,
            }]}),
        );
        self.save_issues(rid, issues);
        id
    }

    /// Adds an operation holding `actions` to `issue`; returns its id.
    pub fn append_op(&self, rid: &str, issue: &str, author_did: &str, actions: &[Value]) -> String {
        let mut issues = self.issues(rid).expect("issues.json is read");
        let ops = issues
            .get_mut(issue)
            .unwrap_or_else(|| panic!("issue {issue} exists"))["ops"]
            .as_array_mut()
            .expect("an issue has operations");
        let previous = ops.last().map_or("", |op| op["id"].as_str().unwrap_or(""));
        let timestamp = now_ms();
        let id = sha1(&format!(
            "{rid}\n{issue}\n{author_did}\n{timestamp}\n{previous}\n{}",
            Value::Array(actions.to_vec())
        ));
        ops.push(json!({
            "id": id,
            "author": author_did,
            "timestamp": timestamp,
            "actions": actions,
        }));
        self.save_issues(rid, issues);
        id
    }

    /// The operations on `issue`, newest first, as `rad cob log --format json`
    /// prints them.
    pub fn issue_log(&self, rid: &str, issue: &str) -> Result<Vec<Value>> {
        let ops = self.issue_ops(rid, issue)?;
        let identity = sha1(rid);
        let mut log = Vec::new();
        for (index, op) in ops.iter().enumerate() {
            let parents = if index == 0 {
                json!([])
            } else {
                json!([ops[index - 1]["id"]])
            };
            log.push(json!({
                "id": op["id"],
                "actions": op["actions"],
                "author": key(str_of(op, "author")?),
                "timestamp": op["timestamp"],
                "parents": parents,
                "related": [],
                "identity": identity,
                "manifest": {"typeName": "xyz.radicle.issue", "version": 1},
            }));
        }
        log.reverse();
        Ok(log)
    }

    fn issue_ops(&self, rid: &str, issue: &str) -> Result<Vec<Value>> {
        let issues = self.issues(rid)?;
        let entry = issues
            .get(issue)
            .ok_or_else(|| failure(format!("issue {issue} not found")))?;
        Ok(entry["ops"].as_array().cloned().unwrap_or_default())
    }

    /// The issue's state: that of its last `lifecycle` action, open by default.
    pub fn issue_state(&self, rid: &str, issue: &str) -> Result<Value> {
        let mut state = json!({"status": "open"});
        for op in self.issue_ops(rid, issue)? {
            for action in op["actions"].as_array().into_iter().flatten() {
                if action["type"] == "lifecycle" {
                    state = action["state"].clone();
                }
            }
        }
        Ok(state)
    }

    /// The issue as `rad cob show` prints it.
    pub fn issue_view(&self, rid: &str, issue: &str) -> Result<Value> {
        let mut title = Value::Null;
        let mut labels = json!([]);
        let mut comments = Map::new();
        let mut timeline = Vec::new();
        for op in self.issue_ops(rid, issue)? {
            let author = key(str_of(&op, "author")?).to_string();
            let stamp = op["timestamp"].clone();
            for action in op["actions"].as_array().into_iter().flatten() {
                match action["type"].as_str() {
                    Some("edit") => title = action["title"].clone(),
                    Some("label") => labels = action["labels"].clone(),
                    Some("comment") => {
                        let mut comment = Map::new();
                        comment.insert("author".into(), json!(author));
                        if !action["replyTo"].is_null() {
                            comment.insert("replyTo".into(), action["replyTo"].clone());
                        }
                        comment.insert("reactions".into(), json!([]));
                        comment.insert("resolved".into(), json!(false));
                        comment.insert("body".into(), action["body"].clone());
                        comment.insert(
                            "edits".into(),
                            json!([{
                                "author": author,
                                "timestamp": stamp,
                                "body": action["body"],
                                "embeds": [],
                            }]),
                        );
                        comments.insert(str_of(&op, "id")?.to_string(), Value::Object(comment));
                        timeline.push(op["id"].clone());
                    }
                    Some("comment.edit") => {
                        let id = str_of(action, "id")?;
                        let comment = comments
                            .get_mut(id)
                            .ok_or_else(|| failure(format!("comment {id} not found")))?;
                        comment["body"] = action["body"].clone();
                        comment["edits"]
                            .as_array_mut()
                            .expect("a comment keeps its edits")
                            .push(json!({
                                "author": author,
                                "timestamp": stamp,
                                "body": action["body"],
                                "embeds": [],
                            }));
                    }
                    _ => {}
                }
            }
        }
        Ok(json!({
            "assignees": [],
            "title": title,
            "state": self.issue_state(rid, issue)?,
            "labels": labels,
            "thread": {"comments": comments, "timeline": timeline},
        }))
    }

    /// Opens a patch of `head` over `base` on the repository's target. Its
    /// first revision has the patch's id.
    pub fn open_patch(
        &self,
        rid: &str,
        author_did: &str,
        title: &str,
        base: &str,
        head: &str,
        description: &str,
    ) -> String {
        let timestamp = now_ms();
        let id = sha1(&format!(
            "{rid}\n{author_did}\n{timestamp}\n{title}\n{base}\n{head}\n{description}"
        ));
        let mut patches = self.patches(rid).expect("patches.json is read");
        patches.insert(
            id.clone(),
            json!({
                "title": title,
                "author": {"id": author_did},
                "state": {"status": "open"},
                "target": "delegates",
                "labels": [],
                "merges": {},
                "revisions": {id.clone(): revision(&id, author_did, base, head, description, timestamp)},
            }),
        );
        self.save_patches(rid, patches);
        id
    }

    /// Adds a revision to `patch`; returns its id.
    pub fn add_revision(
        &self,
        rid: &str,
        patch: &str,
        author_did: &str,
        base: &str,
        head: &str,
        description: &str,
    ) -> String {
        let timestamp = now_ms();
        let id = sha1(&format!(
            "{rid}\n{patch}\n{author_did}\n{timestamp}\n{base}\n{head}\n{description}"
        ));
        let mut patches = self.patches(rid).expect("patches.json is read");
        patches
            .get_mut(patch)
            .unwrap_or_else(|| panic!("patch {patch} exists"))["revisions"]
            .as_object_mut()
            .expect("a patch has revisions")
            .insert(
                id.clone(),
                revision(&id, author_did, base, head, description, timestamp),
            );
        self.save_patches(rid, patches);
        id
    }

    /// Records a review of `revision`. As in Radicle, a second review by the
    /// same author of the same revision changes nothing.
    pub fn review(
        &self,
        rid: &str,
        patch: &str,
        revision: &str,
        author_did: &str,
        verdict: Option<&str>,
        summary: &str,
    ) {
        let timestamp = now_ms();
        let mut patches = self.patches(rid).expect("patches.json is read");
        let reviews = patches
            .get_mut(patch)
            .unwrap_or_else(|| panic!("patch {patch} exists"))["revisions"][revision]["reviews"]
            .as_object_mut()
            .unwrap_or_else(|| panic!("revision {revision} exists"));
        if reviews.contains_key(key(author_did)) {
            return;
        }
        let summary = if summary.is_empty() {
            json!([])
        } else {
            json!([{
                "author": key(author_did),
                "timestamp": timestamp,
                "body": summary,
                "embeds": [],
            }])
        };
        reviews.insert(
            key(author_did).to_string(),
            json!({
                "id": sha1(&format!("{rid}\n{patch}\n{revision}\n{author_did}\n{timestamp}")),
                "author": {"id": author_did},
                "verdict": verdict,
                "summary": summary,
                "comments": {"comments": {}, "timeline": []},
                "labels": [],
                "timestamp": timestamp,
            }),
        );
        self.save_patches(rid, patches);
    }

    /// The patch's state: merged once the target branch of the bare
    /// repository contains the latest revision's head, else as stored.
    pub fn merged_state(&self, rid: &str, patch: &str) -> PatchStateView {
        let patches = self.patches(rid).expect("patches.json is read");
        let entry = patches
            .get(patch)
            .unwrap_or_else(|| panic!("patch {patch} exists"));
        let status = entry["state"]["status"].as_str().unwrap_or("open");
        let view = PatchStateView {
            status: status.to_string(),
            revision: None,
            commit: None,
        };
        if status != "open" {
            return view;
        }
        let Some((latest, revision)) = entry["revisions"]
            .as_object()
            .and_then(|revisions| revisions.iter().next_back())
        else {
            return view;
        };
        let Some(oid) = revision["oid"].as_str() else {
            return view;
        };
        let repository = self.repository(rid).expect("repo.json is read");
        let branch = format!("refs/heads/{}", repository.default_branch);
        let contained = git(
            &self.git_dir(rid),
            &["merge-base", "--is-ancestor", oid, &branch],
        )
        .is_ok_and(|output| output.status.success());
        if contained {
            PatchStateView {
                status: "merged".into(),
                revision: Some(latest.clone()),
                commit: Some(oid.to_string()),
            }
        } else {
            view
        }
    }

    /// The patch as `rad cob show` prints it, with `state` and `merges`
    /// computed.
    pub fn patch_view(&self, rid: &str, patch: &str) -> Result<Value> {
        let patches = self.patches(rid)?;
        let entry = patches
            .get(patch)
            .ok_or_else(|| failure(format!("patch {patch} not found")))?;
        let state = self.merged_state(rid, patch);
        let mut merges = Map::new();
        if let (true, Some(revision), Some(commit)) = (
            state.is_merged(),
            state.revision.as_deref(),
            state.commit.as_deref(),
        ) {
            let repository = self.repository(rid)?;
            let first = repository.delegates.first().map_or("", |did| key(did));
            merges.insert(
                first.to_string(),
                json!({
                    "revision": revision,
                    "commit": commit,
                    "timestamp": self.commit_time_ms(rid, commit),
                }),
            );
        }
        let revisions = entry["revisions"].clone();
        let mut timeline = Vec::new();
        let mut reviews = Map::new();
        for (id, revision) in revisions.as_object().into_iter().flatten() {
            timeline.push(json!(id));
            for (author, review) in revision["reviews"].as_object().into_iter().flatten() {
                reviews.insert(
                    review["id"].as_str().unwrap_or_default().to_string(),
                    json!([id, author]),
                );
            }
        }
        Ok(json!({
            "title": entry["title"],
            "author": entry["author"],
            "state": state.to_json(),
            "target": entry["target"],
            "labels": entry["labels"],
            "merges": merges,
            "revisions": revisions,
            "assignees": [],
            "timeline": timeline,
            "reviews": reviews,
        }))
    }

    fn commit_time_ms(&self, rid: &str, commit: &str) -> u64 {
        git(&self.git_dir(rid), &["log", "-1", "--format=%ct", commit])
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|seconds| seconds.trim().parse::<u64>().ok())
            .map_or(0, |seconds| seconds * 1000)
    }
}

fn revision(
    id: &str,
    author_did: &str,
    base: &str,
    head: &str,
    description: &str,
    timestamp: u64,
) -> Value {
    json!({
        "id": id,
        "author": {"id": author_did},
        "description": [{
            "author": key(author_did),
            "timestamp": timestamp,
            "body": description,
            "embeds": [],
        }],
        "base": base,
        "oid": head,
        "discussion": {"comments": {}, "timeline": []},
        "reviews": {},
        "timestamp": timestamp,
        "resolves": [],
        "reactions": [],
    })
}

fn resolve(ids: &[String], prefix: &str, what: &str) -> Result<String> {
    let mut matches = ids
        .iter()
        .filter(|id| !prefix.is_empty() && id.starts_with(prefix));
    match (matches.next(), matches.next()) {
        (Some(id), None) => Ok(id.clone()),
        (None, _) => Err(failure(format!("{what} {prefix} not found"))),
        (Some(_), Some(_)) => Err(failure(format!("{what} {prefix} is ambiguous"))),
    }
}
