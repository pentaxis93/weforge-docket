//! Static routing: the paths and the size that send a patch to the operator,
//! applied to the patch's diff outside any worker's judgment.

use crate::config::Repository;
use crate::error::{Context, Error, Result};
use crate::process;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// A repository's escalation rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routing {
    pub patterns: Vec<String>,
    /// A patch changing more lines than this is too large.
    pub size_bound: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No routed path changed and the patch is within the bound.
    Clear { changed_lines: u32 },
    /// Every changed path a pattern matches, sorted.
    Hit { paths: Vec<String> },
    /// No routed path changed, but the patch changes more lines than allowed.
    TooLarge { changed_lines: u32 },
}

/// Whether `pattern` names `path`, a path relative to the repository root.
///
/// A pattern ending in `/` names every path under that directory at the root;
/// one starting `**/` names a path whose file name equals the rest, at any
/// depth; any other pattern names exactly its own path.
#[must_use]
pub fn matches(pattern: &str, path: &str) -> bool {
    if pattern.ends_with('/') {
        path.starts_with(pattern)
    } else if let Some(name) = pattern.strip_prefix("**/") {
        path == name
            || path
                .strip_suffix(name)
                .is_some_and(|dir| dir.ends_with('/'))
    } else {
        path == pattern
    }
}

impl Routing {
    #[must_use]
    pub fn from(repo: &Repository, size_bound: u32) -> Routing {
        Routing {
            patterns: repo.escalate_paths.clone(),
            size_bound,
        }
    }

    /// Routes the change from `base` to `head` in `clone`. A path hit wins
    /// over the size; a binary file counts no lines but is still matched.
    ///
    /// # Errors
    ///
    /// Fails when Git cannot produce the diff or its output is malformed.
    pub fn check(&self, clone: &Path, base: &str, head: &str) -> Result<Verdict> {
        let output = process::output(
            Command::new("git")
                .arg("-C")
                .arg(clone)
                .args(["-c", "core.quotePath=false"])
                .args(["diff", "--numstat", "-z", "--no-renames", base, head]),
            process::LOCAL,
        )
        .context(|| format!("cannot run git in {}", clone.display()))?;
        if !output.status.success() {
            return Err(Error::new(format!(
                "git diff {base} {head} in {}: {}",
                clone.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }

        let mut hits = BTreeSet::new();
        let mut changed_lines: u64 = 0;
        for record in output.stdout.split(|byte| *byte == 0) {
            if record.is_empty() {
                continue;
            }
            let record = String::from_utf8_lossy(record);
            let mut fields = record.splitn(3, '\t');
            let (Some(added), Some(removed), Some(path)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(Error::new(format!(
                    "git diff --numstat printed an unreadable record: {record:?}"
                )));
            };
            changed_lines += lines(added)? + lines(removed)?;
            if self.patterns.iter().any(|pattern| matches(pattern, path)) {
                hits.insert(path.to_string());
            }
        }

        let changed_lines = u32::try_from(changed_lines).unwrap_or(u32::MAX);
        Ok(if !hits.is_empty() {
            Verdict::Hit {
                paths: hits.into_iter().collect(),
            }
        } else if changed_lines > self.size_bound {
            Verdict::TooLarge { changed_lines }
        } else {
            Verdict::Clear { changed_lines }
        })
    }
}

/// The line count of one numstat column; a binary file's `-` counts none.
fn lines(column: &str) -> Result<u64> {
    if column == "-" {
        return Ok(0);
    }
    column
        .parse()
        .context(|| format!("git diff --numstat printed the count {column:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_pattern_matches_everything_under_it() {
        assert!(matches("contracts/", "contracts/registry.md"));
        assert!(matches("contracts/", "contracts/a/b.md"));
        assert!(!matches("contracts/", "contracts.md"));
        assert!(!matches("contracts/", "crates/contracts/x.md"));
    }

    #[test]
    fn a_double_star_pattern_matches_the_file_name_at_any_depth() {
        assert!(matches("**/Cargo.toml", "Cargo.toml"));
        assert!(matches("**/Cargo.toml", "crates/x/Cargo.toml"));
        assert!(!matches("**/Cargo.toml", "Cargo.toml.bak"));
        assert!(!matches("**/Cargo.toml", "crates/x/MyCargo.toml"));
    }

    #[test]
    fn a_plain_pattern_matches_only_its_exact_path() {
        assert!(matches("docs/release.md", "docs/release.md"));
        assert!(!matches("docs/release.md", "docs/release.md.bak"));
        assert!(!matches("docs/release.md", "x/docs/release.md"));
        assert!(!matches("CONTRIBUTING.md", "crates/x/CONTRIBUTING.md"));
        assert!(matches("rust-toolchain.toml", "rust-toolchain.toml"));
        assert!(!matches("rust-toolchain.toml", "x/rust-toolchain.toml"));
    }

    #[test]
    fn an_instruction_file_named_at_any_depth_hits_wherever_it_is() {
        assert!(matches("**/AGENTS.md", "AGENTS.md"));
        assert!(matches("**/AGENTS.md", "crates/x/AGENTS.md"));
        assert!(matches("**/build.rs", "crates/x/build.rs"));
        assert!(!matches("**/AGENTS.md", "crates/x/NOT_AGENTS.md"));
    }

    #[test]
    fn a_nested_claude_directory_hits() {
        assert!(matches(".claude/", ".claude/settings.json"));
        assert!(matches(".claude/", ".claude/a/b.json"));
        assert!(!matches(".claude/", "x/.claude/settings.json"));
    }
}
