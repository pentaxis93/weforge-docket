//! The operator's configuration: the loop's identity, its work area and
//! ledger, the run's limits, the repositories it tends and the tools it
//! launches. Unknown tables and keys are refused.

use crate::error::{Context, Error, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// An issue unanswered or a patch untouched this long counts as stale.
pub const STALE_DAYS: i64 = 14;

/// The only `format_version` this docket reads, in the configuration and in
/// `agent-types.toml`.
const FORMAT_VERSION: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub identity: Identity,
    pub work: PathBuf,
    pub ledger: LedgerConfig,
    pub run: RunConfig,
    pub repositories: Vec<Repository>,
    pub harnesses: Harnesses,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub rad_home: PathBuf,
    pub did: String,
    pub alias: String,
    pub ssh_auth_sock: Option<PathBuf>,
}

/// The ledger repository the loop keeps its records in. Without a `rid` the
/// works creates the repository on its first run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerConfig {
    pub name: String,
    pub operator_did: String,
    pub rid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConfig {
    pub timer_hour_utc: u8,
    pub deadline_hours: u8,
    pub worker_timeout_minutes: u32,
    pub execution_cap: u32,
    pub audit_one_in: u32,
    pub size_bound: u32,
    pub deferral_age_days: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub name: String,
    pub rid: String,
    pub target: String,
    pub escalate_paths: Vec<String>,
    pub checks: Vec<Vec<String>>,
    pub check_env: BTreeMap<String, String>,
    pub delivery: Delivery,
}

/// What happens to a merged change. A change is done once it is merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harnesses {
    pub rad_bin: PathBuf,
    /// The weforge-method checkout whose `weforge/skills/<name>/SKILL.md` the
    /// Codex ship worker is told to read.
    pub method_checkout: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    identity: RawIdentity,
    work: RawWork,
    ledger: RawLedger,
    run: RunConfig,
    repositories: Vec<RawRepository>,
    harnesses: RawHarnesses,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentity {
    rad_home: PathBuf,
    did: String,
    alias: String,
    ssh_auth_sock: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWork {
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLedger {
    name: String,
    operator_did: String,
    rid: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRepository {
    name: String,
    rid: String,
    target: String,
    escalate_paths: Vec<String>,
    checks: Vec<Vec<String>>,
    check_env: BTreeMap<String, String>,
    delivery: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHarnesses {
    rad_bin: PathBuf,
    method_checkout: PathBuf,
}

/// # Errors
///
/// Returns the read or validation failure, naming `path`.
pub fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path)
        .context(|| format!("configuration {} cannot be read", path.display()))?;
    parse(&text).map_err(|error| Error::new(format!("configuration {}: {error}", path.display())))
}

/// # Errors
///
/// Returns the first TOML, schema or validation failure.
pub fn parse(text: &str) -> Result<Config> {
    let raw: Raw = versioned_table(text)?
        .try_into()
        .map_err(|error| Error::new(error.message().to_string()))?;
    let RawIdentity {
        rad_home,
        did,
        alias,
        ssh_auth_sock,
    } = raw.identity;
    let ledger = raw.ledger;
    Ok(Config {
        identity: Identity {
            rad_home: absolute(rad_home, "identity.rad_home")?,
            did: prefixed(did, "did:key:", "identity.did")?,
            alias: nonblank(alias, "identity.alias")?,
            ssh_auth_sock: ssh_auth_sock
                .map(|sock| absolute(sock, "identity.ssh_auth_sock"))
                .transpose()?,
        },
        work: absolute(raw.work.path, "work.path")?,
        ledger: LedgerConfig {
            name: nonblank(ledger.name, "ledger.name")?,
            operator_did: prefixed(ledger.operator_did, "did:key:", "ledger.operator_did")?,
            rid: ledger
                .rid
                .map(|rid| prefixed(rid, "rad:", "ledger.rid"))
                .transpose()?,
        },
        run: run(raw.run)?,
        repositories: raw
            .repositories
            .into_iter()
            .map(repository)
            .collect::<Result<_>>()?,
        harnesses: Harnesses {
            rad_bin: absolute(raw.harnesses.rad_bin, "harnesses.rad_bin")?,
            method_checkout: absolute(raw.harnesses.method_checkout, "harnesses.method_checkout")?,
        },
    })
}

impl Config {
    /// The configured repository with this `rid`.
    #[must_use]
    pub fn repository(&self, rid: &str) -> Option<&Repository> {
        self.repositories.iter().find(|repo| repo.rid == rid)
    }

    /// The name of the configured repository with this `rid`, or the `rid`
    /// itself for one the configuration does not name.
    #[must_use]
    pub fn repository_name<'a>(&'a self, rid: &'a str) -> &'a str {
        self.repository(rid).map_or(rid, |repo| repo.name.as_str())
    }
}

/// Parses `text` as TOML, checks its `format_version` and returns the table
/// without it.
pub(crate) fn versioned_table(text: &str) -> Result<toml::Table> {
    let mut table: toml::Table =
        toml::from_str(text).map_err(|error| Error::new(error.message().to_string()))?;
    let version = table
        .remove("format_version")
        .ok_or_else(|| Error::new("format_version is missing"))?;
    match version.as_integer() {
        Some(FORMAT_VERSION) => Ok(table),
        Some(other) => Err(Error::new(format!(
            "format_version {other} is not known; this docket reads {FORMAT_VERSION}"
        ))),
        None => Err(Error::new("format_version must be an integer")),
    }
}

fn run(run: RunConfig) -> Result<RunConfig> {
    if run.timer_hour_utc >= 24 {
        return Err(Error::new("run.timer_hour_utc must be under 24"));
    }
    if run.execution_cap < 1 {
        return Err(Error::new("run.execution_cap must be at least 1"));
    }
    if run.audit_one_in < 1 {
        return Err(Error::new("run.audit_one_in must be at least 1"));
    }
    Ok(run)
}

fn repository(raw: RawRepository) -> Result<Repository> {
    let name = nonblank(raw.name, "repositories.name")?;
    let key = |field: &str| format!("repository {name}: {field}");
    if raw.escalate_paths.is_empty() {
        return Err(Error::new(key("escalate_paths must not be empty")));
    }
    for pattern in &raw.escalate_paths {
        if let Some(problem) = unmatchable(pattern) {
            return Err(Error::new(key(&format!(
                "escalate_paths pattern \"{pattern}\" {problem}"
            ))));
        }
    }
    if raw.checks.is_empty() {
        return Err(Error::new(key(
            "checks must name at least one command: a merge needs a check besides the review",
        )));
    }
    if raw.checks.iter().any(Vec::is_empty) {
        return Err(Error::new(key("each check must be a non-empty command")));
    }
    if raw.delivery != "none" {
        return Err(Error::new(format!(
            "delivery \"{}\" is not supported by this version; only \"none\" is",
            raw.delivery
        )));
    }
    Ok(Repository {
        rid: prefixed(raw.rid, "rad:", &key("rid"))?,
        target: nonblank(raw.target, &key("target"))?,
        escalate_paths: raw.escalate_paths,
        checks: raw.checks,
        check_env: raw.check_env,
        delivery: Delivery::None,
        name,
    })
}

/// Why an escalation pattern would silently match nothing, as static
/// routing reads patterns: `*` is a wildcard only in a leading `**/`, and
/// what follows it is a file name, never a directory.
fn unmatchable(pattern: &str) -> Option<&'static str> {
    let rest = pattern.strip_prefix("**/").unwrap_or(pattern);
    if rest.contains('*') {
        Some("would match nothing: `*` is a wildcard only in a leading `**/`")
    } else if pattern.starts_with("**/") && rest.ends_with('/') {
        Some(
            "would match nothing: `**/` names a file at any depth, not a directory; name the \
             directory at the root, as `dir/`",
        )
    } else {
        None
    }
}

fn nonblank(value: String, key: &str) -> Result<String> {
    if value.trim().is_empty() {
        return Err(Error::new(format!("{key} must be a non-empty string")));
    }
    Ok(value)
}

fn prefixed(value: String, prefix: &str, key: &str) -> Result<String> {
    if !value.starts_with(prefix) {
        return Err(Error::new(format!("{key} must start with {prefix}")));
    }
    Ok(value)
}

fn absolute(value: PathBuf, key: &str) -> Result<PathBuf> {
    if !value.is_absolute() {
        return Err(Error::new(format!("{key} must be an absolute path")));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> String {
        include_str!("../../../config/docket.example.toml").to_string()
    }

    fn with(from: &str, to: &str) -> String {
        let text = example();
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    }

    fn refusal(text: &str) -> String {
        parse(text).unwrap_err().to_string()
    }

    #[test]
    fn the_example_configuration_loads() {
        let c = parse(&example()).unwrap();
        assert_eq!(c.repositories[0].name, "weforge");
        assert_eq!(c.run.execution_cap, 3);
        assert!(matches!(c.repositories[0].delivery, Delivery::None));
        assert_eq!(c.ledger.rid, None);
        assert_eq!(c.repositories[0].escalate_paths.len(), 12);
        assert_eq!(c.repositories[0].checks.len(), 6);
        assert_eq!(c.repositories[0].check_env["CARGO_BUILD_JOBS"], "2");
        assert!(c.repository("rad:zyT4ocmuv2yx1aT2B9CQVwtVoFzr").is_some());
        assert!(c.repository("rad:zNotConfigured").is_none());
    }

    #[test]
    fn load_names_the_file_in_a_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("docket.toml");
        std::fs::write(&path, with("format_version = 1", "format_version = 2")).unwrap();
        assert_eq!(
            load(&path).unwrap_err().to_string(),
            format!(
                "configuration {}: format_version 2 is not known; this docket reads 1",
                path.display()
            )
        );
        let missing = load(&dir.path().join("absent.toml")).unwrap_err();
        assert!(missing.to_string().contains("cannot be read"));
    }

    #[test]
    fn another_format_version_is_refused() {
        let e = refusal(&with("format_version = 1", "format_version = 2"));
        assert!(e.contains("format_version 2 is not known; this docket reads 1"));
        let e = refusal(&with("format_version = 1\n", ""));
        assert!(e.contains("format_version is missing"));
    }

    #[test]
    fn a_delivery_other_than_none_is_refused() {
        let e = refusal(&with("delivery = \"none\"", "delivery = \"ssh\""));
        assert!(e.contains(r#"delivery "ssh" is not supported by this version; only "none" is"#));
    }

    #[test]
    fn an_unknown_key_is_named() {
        let e = refusal(&with("[run]\n", "[run]\ncolour = 1\n"));
        assert!(e.contains("colour"), "{e}");
        let e = refusal(&format!("{}\n[agents]\nx = 1\n", example()));
        assert!(e.contains("agents"), "{e}");
    }

    #[test]
    fn a_relative_work_path_is_refused() {
        let e = refusal(&with("/var/lib/docket/work", "work"));
        assert!(e.contains("work.path must be an absolute path"));
    }

    #[test]
    fn every_other_path_must_be_absolute_too() {
        for (from, key) in [
            ("/var/lib/docket/radicle", "identity.rad_home"),
            ("/opt/radicle/bin/rad", "harnesses.rad_bin"),
            ("/var/lib/docket/method", "harnesses.method_checkout"),
        ] {
            let e = refusal(&with(from, "relative"));
            assert!(
                e.contains(&format!("{key} must be an absolute path")),
                "{e}"
            );
        }
        let sock = with("/run/docket/agent.sock", "sock");
        assert!(refusal(&sock).contains("identity.ssh_auth_sock must be an absolute path"));
        assert_eq!(
            parse(&example()).unwrap().identity.ssh_auth_sock,
            Some(PathBuf::from("/run/docket/agent.sock"))
        );
    }

    #[test]
    fn identifiers_must_carry_their_prefixes() {
        let e = refusal(&with("did:key:z6MkReplaceWithTheLoopsPublicKey", "z6Mk"));
        assert!(e.contains("identity.did must start with did:key:"));
        let e = refusal(&with(
            "did:key:z6Mkj8Xj5E73628Jhxv2JgTkhWqPod7LNqZsiw9JP5kC6JBD",
            "z6Mk",
        ));
        assert!(e.contains("ledger.operator_did must start with did:key:"));
        let e = refusal(&with("rad:zyT4ocmuv2yx1aT2B9CQVwtVoFzr", "zyT4"));
        assert!(e.contains("repository weforge: rid must start with rad:"));
        let e = refusal(&with(
            "name = \"weforge-docket-ledger\"",
            "name = \"l\"\nrid = \"zL\"",
        ));
        assert!(e.contains("ledger.rid must start with rad:"));
        let ok = with(
            "name = \"weforge-docket-ledger\"",
            "name = \"l\"\nrid = \"rad:zL\"",
        );
        assert_eq!(parse(&ok).unwrap().ledger.rid.as_deref(), Some("rad:zL"));
    }

    #[test]
    fn the_run_limits_are_bounded() {
        for (from, to, message) in [
            (
                "timer_hour_utc = 1",
                "timer_hour_utc = 24",
                "run.timer_hour_utc must be under 24",
            ),
            (
                "execution_cap = 3",
                "execution_cap = 0",
                "run.execution_cap must be at least 1",
            ),
            (
                "audit_one_in = 1",
                "audit_one_in = 0",
                "run.audit_one_in must be at least 1",
            ),
        ] {
            assert!(refusal(&with(from, to)).contains(message), "{message}");
        }
        assert!(parse(&with("timer_hour_utc = 1", "timer_hour_utc = 23")).is_ok());
    }

    #[test]
    fn a_pattern_that_would_match_nothing_is_refused_naming_it() {
        let e = refusal(&with(r#""xtask/","#, r#""**/xtask/","#));
        assert!(
            e.contains(r#"escalate_paths pattern "**/xtask/" would match nothing"#),
            "{e}"
        );
        let e = refusal(&with(r#""**/build.rs","#, r#""crates/*/build.rs","#));
        assert!(
            e.contains(r#"escalate_paths pattern "crates/*/build.rs" would match nothing"#),
            "{e}"
        );
    }

    #[test]
    fn a_repository_needs_at_least_one_check() {
        let start = example().find("checks = [").unwrap();
        let end = example().find("check_env").unwrap();
        let mut none = example();
        none.replace_range(start..end, "checks = []\n");
        assert!(refusal(&none).contains("weforge: checks must name at least one command"));
    }

    #[test]
    fn the_example_routes_construction_and_instruction_files_at_any_depth() {
        let c = parse(&example()).unwrap();
        let routed = |path: &str| {
            c.repositories[0]
                .escalate_paths
                .iter()
                .any(|pattern| crate::routing::matches(pattern, path))
        };
        for path in [
            "rust-toolchain.toml",
            ".cargo/config.toml",
            "build.rs",
            "crates/weforge/build.rs",
            "AGENTS.md",
            "crates/weforge/AGENTS.md",
            "CLAUDE.md",
            "docs/CLAUDE.md",
            "crates/weforge/Cargo.toml",
            ".claude/settings.json",
        ] {
            assert!(routed(path), "{path} is not routed");
        }
        for path in [
            "README.md",
            "crates/weforge/src/lib.rs",
            "docs/rust-toolchain.toml",
        ] {
            assert!(!routed(path), "{path} is routed");
        }
    }

    #[test]
    fn a_repository_needs_escalate_paths_and_real_checks() {
        let start = example().find("escalate_paths = [").unwrap();
        let end = example().find("checks = [").unwrap();
        let mut empty = example();
        empty.replace_range(start..end, "escalate_paths = []\n");
        assert!(refusal(&empty).contains("escalate_paths must not be empty"));
        let e = refusal(&with(r#"["cargo", "test"],"#, "[],"));
        assert!(e.contains("each check must be a non-empty command"));
    }
}
