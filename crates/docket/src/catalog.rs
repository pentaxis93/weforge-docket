//! The capability tiers and the harness, model and effort each is bound to,
//! compiled from `agent-types.toml`. Roles name tiers; nothing else in the
//! works names a tier or a model.

use crate::config::versioned_table;
use crate::doctrine;
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    Claude,
    Codex,
}

impl Harness {
    #[must_use]
    pub fn program(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
}

impl Effort {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
        }
    }
}

/// What a role runs on: its tier and the harness, model and effort the tier
/// is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub tier: String,
    pub harness: Harness,
    pub model: String,
    pub effort: Effort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Triage,
    Implement,
    Ship,
}

impl Role {
    const ALL: [Role; 3] = [Role::Triage, Role::Implement, Role::Ship];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Role::Triage => "triage",
            Role::Implement => "implement",
            Role::Ship => "ship",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    tiers: BTreeMap<String, Tier>,
    roles: RawRoles,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tier {
    #[serde(rename = "description")]
    _description: String,
    harness: Harness,
    model: String,
    effort: Effort,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoles {
    triage: String,
    implement: String,
    ship: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    tiers: BTreeMap<String, Tier>,
    roles: RawRoles,
}

impl Catalog {
    /// # Errors
    ///
    /// Returns the first TOML, schema or validation failure: an unknown
    /// `format_version`, an unsafe model name or a role naming a tier the
    /// catalog lacks.
    pub fn parse(text: &str) -> Result<Catalog> {
        let raw: Raw = versioned_table(text)?
            .try_into()
            .map_err(|error| Error::new(error.message().to_string()))?;
        let catalog = Catalog {
            tiers: raw.tiers,
            roles: raw.roles,
        };
        for (name, tier) in &catalog.tiers {
            let model = &tier.model;
            if model.is_empty()
                || model.starts_with('-')
                || model.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(Error::new(format!(
                    "the {name} tier's model must be one safe model name"
                )));
            }
        }
        for role in Role::ALL {
            catalog.binding(role)?;
        }
        Ok(catalog)
    }

    /// The catalog compiled into this binary.
    ///
    /// # Errors
    ///
    /// Returns the failure of the compiled `agent-types.toml`.
    pub fn compiled() -> Result<Catalog> {
        Self::parse(doctrine::AGENT_TYPES)
            .map_err(|error| Error::new(format!("the compiled agent-types.toml: {error}")))
    }

    /// # Errors
    ///
    /// Fails if the role names a tier the catalog does not define.
    pub fn binding(&self, role: Role) -> Result<Binding> {
        let tier = match role {
            Role::Triage => &self.roles.triage,
            Role::Implement => &self.roles.implement,
            Role::Ship => &self.roles.ship,
        };
        let bound = self.tiers.get(tier).ok_or_else(|| {
            Error::new(format!(
                "role {} names tier {tier}, which agent-types.toml does not define",
                role.name()
            ))
        })?;
        Ok(Binding {
            tier: tier.clone(),
            harness: bound.harness,
            model: bound.model.clone(),
            effort: bound.effort,
        })
    }

    /// Fails unless every harness a role is bound to is an executable on
    /// `path`.
    ///
    /// # Errors
    ///
    /// Names the first missing program and the tier bound to it.
    pub fn require_harnesses(&self, path: &OsStr) -> Result<()> {
        for role in Role::ALL {
            let binding = self.binding(role)?;
            let program = binding.harness.program();
            if find_on_path(program, path).is_none() {
                return Err(Error::new(format!(
                    "`{program}`, bound to tier {}, is not an executable on PATH",
                    binding.tier
                )));
            }
        }
        Ok(())
    }
}

/// The first executable regular file named `program` on `path`.
fn find_on_path(program: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|directory| directory.join(program))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compiled_text() -> &'static str {
        doctrine::AGENT_TYPES
    }

    /// The compiled text with `from` replaced by `to`, which must be present.
    fn compiled_with(from: &str, to: &str) -> String {
        assert!(compiled_text().contains(from), "{from}");
        compiled_text().replace(from, to)
    }

    #[test]
    fn the_compiled_catalog_binds_every_role() {
        let c = Catalog::compiled().unwrap();
        // The compiled catalog serves routine work, so it only requires a
        // binding for every role. Another family's review requires the actual
        // model in the run record.
        for role in Role::ALL {
            c.binding(role).unwrap();
        }
    }

    #[test]
    fn roles_are_named_and_stored_in_snake_case() {
        for role in Role::ALL {
            assert_eq!(
                serde_json::to_string(&role).unwrap(),
                format!("\"{}\"", role.name())
            );
        }
    }

    #[test]
    fn a_role_naming_an_unknown_tier_is_reported() {
        let ship = Catalog::compiled().unwrap().binding(Role::Ship).unwrap();
        let text = compiled_with(&format!(r#"ship = "{}""#, ship.tier), r#"ship = "cheap""#);
        let e = Catalog::parse(&text).unwrap_err().to_string();
        assert!(e.contains("role ship names tier cheap, which agent-types.toml does not define"));
    }

    #[test]
    fn a_missing_tier_table_is_reported() {
        let ship = Catalog::compiled().unwrap().binding(Role::Ship).unwrap();
        let header = format!("[tiers.{}]", ship.tier);
        let start = compiled_text().find(&header).expect(&header);
        let end = start + compiled_text()[start..].find("\n\n").expect("a blank line") + 2;
        let mut text = compiled_text().to_string();
        text.replace_range(start..end, "");
        assert!(!text.contains(&header));
        let e = Catalog::parse(&text).unwrap_err().to_string();
        assert!(
            e.contains(&format!(
                "role ship names tier {}, which agent-types.toml does not define",
                ship.tier
            )),
            "{e}"
        );
    }

    #[test]
    fn another_format_version_is_refused() {
        let text = compiled_with("format_version = 1", "format_version = 2");
        let e = Catalog::parse(&text).unwrap_err().to_string();
        assert!(e.contains("format_version 2 is not known; this docket reads 1"));
    }

    #[test]
    fn an_unsafe_model_name_is_refused() {
        let ship = Catalog::compiled().unwrap().binding(Role::Ship).unwrap();
        for bad in ["", "-m", "two words", "tab\\t", "new\\nline"] {
            let text = compiled_with(
                &format!(r#"model = "{}""#, ship.model),
                &format!(r#"model = "{bad}""#),
            );
            let e = Catalog::parse(&text).unwrap_err().to_string();
            assert!(
                e.contains("tier's model must be one safe model name"),
                "{bad:?}: {e}"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let text = format!("{}\n[tiers.cheap]\nspeed = 1\n", compiled_text());
        assert!(Catalog::parse(&text).is_err());
    }

    #[test]
    fn a_harness_is_found_only_as_an_executable_on_path() {
        let catalog = Catalog::compiled().unwrap();
        let ship = catalog.binding(Role::Ship).unwrap();
        let dir = tempfile::tempdir().unwrap();
        for role in Role::ALL {
            let program = catalog.binding(role).unwrap().harness.program();
            let mode = if program == ship.harness.program() {
                0o644
            } else {
                0o755
            };
            let file = dir.path().join(program);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let first = Role::ALL
            .into_iter()
            .map(|role| catalog.binding(role).unwrap())
            .find(|binding| binding.harness == ship.harness)
            .unwrap();
        let e = catalog
            .require_harnesses(dir.path().as_os_str())
            .unwrap_err()
            .to_string();
        assert_eq!(
            e,
            format!(
                "`{}`, bound to tier {}, is not an executable on PATH",
                first.harness.program(),
                first.tier
            )
        );
        std::fs::set_permissions(
            dir.path().join(ship.harness.program()),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        catalog.require_harnesses(dir.path().as_os_str()).unwrap();
    }
}
