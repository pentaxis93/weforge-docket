//! What one worker's tool server serves: the session the works stages in
//! `<session>/tools.json` before it launches the worker.

use crate::catalog::Role;
use crate::error::{Error, Result};
use crate::json;
use crate::ledger::records::{FORMAT_VERSION, ymd};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use time::Date;

/// The file in the session directory that describes the session.
pub const FILE: &str = "tools.json";

/// One worker launch's scope: its role and tools, the repository and issues
/// it may file for, and where the ledger and the loop's `rad` are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub format_version: u32,
    pub role: Role,
    /// The works' checkout of the ledger, which the server writes into.
    pub ledger: PathBuf,
    pub rid: String,
    /// The repository's name in the configuration.
    pub repository: String,
    /// The day of the run.
    #[serde(with = "ymd")]
    pub date: Date,
    /// The full ids of the issues the worker may file for.
    pub issues: Vec<String>,
    /// The tools the server offers, by name.
    pub tools: Vec<String>,
    /// The loop's own `did:key:` identifier.
    pub did: String,
    pub rad_bin: PathBuf,
    pub rad_home: PathBuf,
}

/// The tools a role's worker is given. `resolve_issue` is in no role's list:
/// the works calls it itself once it has verified the merge.
#[must_use]
pub fn tools_for(role: Role) -> Vec<String> {
    let names: &[&str] = match role {
        Role::Triage => &["file_triage", "file_escalation"],
        Role::Implement => &["record_outcome", "file_escalation"],
        Role::Ship => &["record_outcome"],
    };
    names.iter().map(|name| (*name).to_string()).collect()
}

/// Writes `session` to `<dir>/tools.json`.
///
/// # Errors
///
/// Returns the write failure.
pub fn write(dir: &Path, session: &Session) -> Result<()> {
    json::write_atomic(&dir.join(FILE), session)
}

/// Reads `<dir>/tools.json`.
///
/// # Errors
///
/// Returns the read or parse failure, or a `format_version` this dispatch
/// does not read.
pub fn read(dir: &Path) -> Result<Session> {
    let path = dir.join(FILE);
    let value: serde_json::Value = json::read(&path)?;
    match value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(version) if version == u64::from(FORMAT_VERSION) => {}
        _ => {
            return Err(Error::new(format!(
                "{}: format_version must be {FORMAT_VERSION}",
                path.display()
            )));
        }
    }
    serde_json::from_value(value)
        .map_err(|error| Error::new(format!("{} is not valid: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn session() -> Session {
        Session {
            format_version: FORMAT_VERSION,
            role: Role::Triage,
            ledger: PathBuf::from("/work/ledger"),
            rid: "rad:z1".to_string(),
            repository: "weforge".to_string(),
            date: date!(2026 - 10 - 24),
            issues: vec!["a".to_string(), "b".to_string()],
            tools: tools_for(Role::Triage),
            did: "did:key:z6Mk".to_string(),
            rad_bin: PathBuf::from("/bin/rad"),
            rad_home: PathBuf::from("/home/rad"),
        }
    }

    #[test]
    fn a_session_round_trips_through_its_file() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &session()).unwrap();
        assert_eq!(read(dir.path()).unwrap(), session());
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.contains("\"date\": \"2026-10-24\""), "{text}");
        assert!(text.contains("\"role\": \"triage\""), "{text}");
    }

    #[test]
    fn a_session_of_another_format_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut newer = session();
        newer.format_version = 2;
        write(dir.path(), &newer).unwrap();
        let error = read(dir.path()).unwrap_err().to_string();
        assert!(error.contains("format_version must be 1"), "{error}");
    }

    #[test]
    fn each_role_is_given_its_tools_and_none_is_given_resolve_issue() {
        assert_eq!(tools_for(Role::Triage), ["file_triage", "file_escalation"]);
        assert_eq!(
            tools_for(Role::Implement),
            ["record_outcome", "file_escalation"]
        );
        assert_eq!(tools_for(Role::Ship), ["record_outcome"]);
    }
}
