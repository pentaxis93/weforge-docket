//! The texts compiled into the binary.

/// The capability tiers and the roles bound to them.
pub const AGENT_TYPES: &str = include_str!("../../../agent-types.toml");

/// The triage worker's prompt, with `{{…}}` placeholders the Triage stage
/// fills.
pub const TRIAGE: &str = include_str!("../../../skills/triage.md");

/// The prompt of the triage worker's second launch: the first prompt, then
/// the issues it left unfiled.
pub const REPAIR: &str = include_str!("../../../skills/repair.md");
