//! The forge as the works sees it: the `rad` command and the issues, issue
//! histories and patches it reads.

pub mod issue;
pub mod patch;
pub mod rad;

pub use issue::{Comment, Issue, IssueHistory, IssueState, Op};
pub use patch::{PatchState, PatchStatus, Review, Revision, Verdict};
pub use rad::{Limits, Rad};

use crate::error::{Context, Result};
use time::OffsetDateTime;

const DID_PREFIX: &str = "did:key:";

/// The full `did:key:` form of an author, which `cob` prints without the prefix
/// in some places and with it in others.
fn did(author: &str) -> String {
    if author.starts_with(DID_PREFIX) {
        author.to_string()
    } else {
        format!("{DID_PREFIX}{author}")
    }
}

/// The instant `rad` prints as milliseconds since the Unix epoch.
fn timestamp(millis: i64) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .context(|| format!("timestamp {millis} is out of range"))
}
