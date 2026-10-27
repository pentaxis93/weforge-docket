//! Issues and their operation histories, parsed from `rad cob`.

use super::{did, timestamp};
use crate::error::{Error, Result};
use crate::json;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt::Write;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The label for a part worked from the home of a change.
pub const SUB_ISSUE: &str = "sub-issue";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueState {
    Open,
    Closed,
    Solved,
}

impl IssueState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
            IssueState::Solved => "solved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    /// A `did:key:` identifier.
    pub author: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub id: String,
    pub title: String,
    pub state: IssueState,
    pub labels: Vec<String>,
    /// The `did:key:` identifier that opened the issue.
    pub author: String,
    pub opened_at: OffsetDateTime,
    pub body: String,
    /// The replies, oldest first.
    pub comments: Vec<Comment>,
}

#[derive(Deserialize)]
struct RawIssue {
    title: String,
    state: RawState,
    #[serde(default)]
    labels: Vec<String>,
    thread: RawThread,
}

#[derive(Deserialize)]
struct RawState {
    status: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct RawThread {
    comments: BTreeMap<String, RawComment>,
}

#[derive(Deserialize)]
struct RawComment {
    author: String,
    #[serde(rename = "replyTo")]
    reply_to: Option<String>,
    body: String,
    /// The first edit is the comment as written, and carries when.
    #[serde(default)]
    edits: Vec<RawEdit>,
}

#[derive(Deserialize)]
struct RawEdit {
    timestamp: i64,
}

impl Issue {
    /// Whether this issue is a part worked from the home of a change.
    #[must_use]
    pub fn is_sub_issue(&self) -> bool {
        self.labels.iter().any(|label| label == SUB_ISSUE)
    }

    /// Parses the output of `rad cob show --type xyz.radicle.issue --object <id>`.
    /// The comment that replies to nothing is the issue's description; the
    /// others are its comments, ordered by when they were written.
    ///
    /// # Errors
    ///
    /// Returns a problem naming the issue when the JSON is not an issue as
    /// `rad` prints one.
    pub fn parse(id: &str, json: &str) -> Result<Issue> {
        let what = format!("issue {id}");
        let raw: RawIssue = json::parse(json.as_bytes(), &what).map_err(Error::new)?;
        let state = match (raw.state.status.as_str(), raw.state.reason.as_deref()) {
            ("open", _) => IssueState::Open,
            ("closed", Some("solved")) => IssueState::Solved,
            ("closed", _) => IssueState::Closed,
            (status, _) => return Err(Error::new(format!("{what} has unknown state {status}"))),
        };
        let mut written = Vec::new();
        for (comment_id, comment) in raw.thread.comments {
            let when = comment
                .edits
                .first()
                .map(|edit| edit.timestamp)
                .ok_or_else(|| {
                    Error::new(format!("{what}: comment {comment_id} has no creation time"))
                })?;
            written.push((when, comment_id, comment));
        }
        written.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let root = written
            .iter()
            .position(|(_, _, comment)| comment.reply_to.is_none())
            .ok_or_else(|| Error::new(format!("{what} has no description comment")))?;
        let (opened, _, description) = written.remove(root);
        Ok(Issue {
            id: id.to_string(),
            title: raw.title,
            state,
            labels: raw.labels,
            author: did(&description.author),
            opened_at: timestamp(opened)?,
            body: description.body,
            comments: written
                .into_iter()
                .map(|(_, _, comment)| Comment {
                    author: did(&comment.author),
                    body: comment.body,
                })
                .collect(),
        })
    }

    /// The Markdown the triage worker reads: the title, the facts of the issue,
    /// its description and its comments.
    #[must_use]
    pub fn render(&self) -> String {
        let opened = self
            .opened_at
            .replace_nanosecond(0)
            .ok()
            .and_then(|at| at.format(&Rfc3339).ok())
            .unwrap_or_default();
        let mut text = format!(
            "# {}\n\n- Issue: {}\n- State: {}\n- Author: {}\n- Opened: {opened}\n\n{}\n",
            self.title,
            self.id,
            self.state.as_str(),
            self.author,
            self.body.trim_end(),
        );
        for (number, comment) in self.comments.iter().enumerate() {
            let _ = write!(
                text,
                "\n## Comment {} by {}\n\n{}\n",
                number + 1,
                comment.author,
                comment.body.trim_end()
            );
        }
        text
    }
}

/// One operation on an issue's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub id: String,
    /// A `did:key:` identifier.
    pub author: String,
    pub timestamp: OffsetDateTime,
    /// The types of the operation's actions: `comment`, `edit`, `lifecycle`.
    pub actions: Vec<String>,
}

/// Every operation on an issue, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueHistory {
    pub ops: Vec<Op>,
}

#[derive(Deserialize)]
struct RawOp {
    id: String,
    author: String,
    timestamp: i64,
    actions: Vec<RawAction>,
}

#[derive(Deserialize)]
struct RawAction {
    #[serde(rename = "type")]
    kind: String,
}

impl IssueHistory {
    /// Parses the output of `rad cob log --format json`: one operation per
    /// line, newest first.
    ///
    /// # Errors
    ///
    /// Returns a problem naming the line when one is not an operation, or when
    /// there are none.
    pub fn parse(jsonl: &str) -> Result<IssueHistory> {
        let mut ops = Vec::new();
        for (index, line) in jsonl.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let raw: RawOp = json::parse(line.as_bytes(), &format!("issue log line {}", index + 1))
                .map_err(Error::new)?;
            ops.push(Op {
                id: raw.id,
                author: did(&raw.author),
                timestamp: timestamp(raw.timestamp)?,
                actions: raw.actions.into_iter().map(|action| action.kind).collect(),
            });
        }
        if ops.is_empty() {
            return Err(Error::new("issue log has no operations"));
        }
        ops.reverse();
        Ok(IssueHistory { ops })
    }

    /// The id of the latest operation.
    ///
    /// # Panics
    ///
    /// Never: a parsed history has at least one operation.
    #[must_use]
    pub fn head(&self) -> &str {
        &self.ops.last().expect("a parsed history has operations").id
    }

    /// The operations after the one named `head`; all of them when `head` is
    /// not in the history.
    #[must_use]
    pub fn ops_since<'a>(&'a self, head: &str) -> &'a [Op] {
        match self.ops.iter().position(|op| op.id == head) {
            Some(position) => &self.ops[position + 1..],
            None => &self.ops,
        }
    }

    /// The first operation after `head` that an identity other than `me` made.
    #[must_use]
    pub fn other_identity_since(&self, head: &str, me: &str) -> Option<&Op> {
        self.ops_since(head).iter().find(|op| op.author != me)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown_with(labels: &str) -> String {
        let extra = if labels.is_empty() {
            String::new()
        } else {
            format!("{labels},")
        };
        format!(
            r#"{{
            "title": "An issue",
            "state": {{"status": "open"}},
            {extra}
            "thread": {{"comments": {{"a1": {{
                "author": "z6MkAuthor", "body": "The issue.",
                "edits": [{{"timestamp": 1790000000}}]
            }}}}}}
        }}"#
        )
    }

    #[test]
    fn an_issue_carries_its_labels() {
        let issue = Issue::parse("a1", &shown_with(r#""labels": ["sub-issue", "docs"]"#)).unwrap();
        assert_eq!(issue.labels, vec!["sub-issue", "docs"]);
        assert!(issue.is_sub_issue());
    }

    #[test]
    fn an_issue_shown_without_labels_has_none() {
        let issue = Issue::parse("a1", &shown_with("")).unwrap();
        assert!(issue.labels.is_empty());
        assert!(!issue.is_sub_issue());
    }
}
