//! Patches, their revisions and the reviews on them, parsed from `rad cob`.

use super::{did, timestamp};
use crate::error::{Error, Result};
use crate::json;
use serde::Deserialize;
use std::collections::BTreeMap;
use time::OffsetDateTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchStatus {
    Draft,
    Open,
    Merged { revision: String, commit: String },
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    Reject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    /// A `did:key:` identifier.
    pub author: String,
    pub verdict: Option<Verdict>,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub id: String,
    /// The commit the revision proposes.
    pub head: String,
    pub base: String,
    pub description: String,
    pub timestamp: OffsetDateTime,
    pub reviews: Vec<Review>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchState {
    pub id: String,
    pub title: String,
    /// The `did:key:` identifier that opened the patch.
    pub author: String,
    pub status: PatchStatus,
    pub target: String,
    /// Oldest first.
    pub revisions: Vec<Revision>,
}

#[derive(Deserialize)]
struct RawPatch {
    title: String,
    author: RawAuthor,
    state: RawState,
    target: String,
    revisions: BTreeMap<String, RawRevision>,
}

#[derive(Deserialize)]
struct RawState {
    status: String,
    revision: Option<String>,
    commit: Option<String>,
}

#[derive(Deserialize)]
struct RawRevision {
    oid: String,
    base: String,
    timestamp: i64,
    description: Vec<RawEdit>,
    #[serde(default)]
    reviews: BTreeMap<String, RawReview>,
}

/// One version of a text that can be edited; the last is the current one.
#[derive(Deserialize)]
struct RawEdit {
    body: String,
}

#[derive(Deserialize)]
struct RawReview {
    author: RawAuthor,
    verdict: Option<String>,
    summary: Option<Vec<RawEdit>>,
}

#[derive(Deserialize)]
struct RawAuthor {
    id: String,
}

impl PatchState {
    /// Parses the output of `rad cob show --type xyz.radicle.patch --object <id>`.
    ///
    /// # Errors
    ///
    /// Returns a problem naming the patch when the JSON is not a patch as
    /// `rad` prints one, or the patch has no revision.
    pub fn parse(id: &str, json: &str) -> Result<PatchState> {
        let what = format!("patch {id}");
        let raw: RawPatch = json::parse(json.as_bytes(), &what).map_err(Error::new)?;
        let status = match (
            raw.state.status.as_str(),
            raw.state.revision,
            raw.state.commit,
        ) {
            ("draft", ..) => PatchStatus::Draft,
            ("open", ..) => PatchStatus::Open,
            ("archived", ..) => PatchStatus::Archived,
            ("merged", Some(revision), Some(commit)) => PatchStatus::Merged { revision, commit },
            (status, ..) => return Err(Error::new(format!("{what} has unknown state {status}"))),
        };
        let mut revisions = Vec::new();
        for (revision_id, revision) in raw.revisions {
            let mut reviews = Vec::new();
            for review in revision.reviews.into_values() {
                let verdict = match review.verdict.as_deref() {
                    None => None,
                    Some("accept") => Some(Verdict::Accept),
                    Some("reject") => Some(Verdict::Reject),
                    Some(other) => {
                        return Err(Error::new(format!(
                            "{what}: review has unknown verdict {other}"
                        )));
                    }
                };
                reviews.push(Review {
                    author: did(&review.author.id),
                    verdict,
                    summary: latest(review.summary.unwrap_or_default()),
                });
            }
            revisions.push(Revision {
                id: revision_id,
                head: revision.oid,
                base: revision.base,
                description: latest(revision.description),
                timestamp: timestamp(revision.timestamp)?,
                reviews,
            });
        }
        revisions.sort_by(|a, b| (a.timestamp, &a.id).cmp(&(b.timestamp, &b.id)));
        if revisions.is_empty() {
            return Err(Error::new(format!("{what} has no revision")));
        }
        Ok(PatchState {
            id: id.to_string(),
            title: raw.title,
            author: did(&raw.author.id),
            status,
            target: raw.target,
            revisions,
        })
    }

    /// The newest revision.
    ///
    /// # Panics
    ///
    /// Never: a parsed patch has at least one revision.
    #[must_use]
    pub fn latest(&self) -> &Revision {
        self.revisions.last().expect("a parsed patch has revisions")
    }

    /// The newest revision `did` accepted.
    #[must_use]
    pub fn accepted_by(&self, did: &str) -> Option<&Revision> {
        self.reviewed_by(did, Verdict::Accept)
    }

    /// The newest revision `did` rejected.
    #[must_use]
    pub fn rejected_by(&self, did: &str) -> Option<&Revision> {
        self.reviewed_by(did, Verdict::Reject)
    }

    fn reviewed_by(&self, did: &str, verdict: Verdict) -> Option<&Revision> {
        self.revisions.iter().rev().find(|revision| {
            revision
                .reviews
                .iter()
                .any(|review| review.author == did && review.verdict == Some(verdict))
        })
    }

    /// The issues the latest revision's description says it resolves, one per
    /// `Resolves issue <id>.` line, where `<id>` is a full 40-character id.
    #[must_use]
    pub fn resolves(&self) -> Vec<String> {
        self.latest()
            .description
            .lines()
            .filter_map(|line| {
                let id = line
                    .trim()
                    .strip_prefix("Resolves issue ")?
                    .strip_suffix('.')?;
                (id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .then(|| id.to_string())
            })
            .collect()
    }
}

/// The current text of an edited one; empty when it has no versions.
fn latest(mut edits: Vec<RawEdit>) -> String {
    edits.pop().map(|edit| edit.body).unwrap_or_default()
}
