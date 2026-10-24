//! The texts compiled into the binary.

/// The capability tiers and the roles bound to them.
pub const AGENT_TYPES: &str = include_str!("../../../agent-types.toml");

/// The triage worker's prompt, with `{{…}}` placeholders the Triage stage
/// fills.
pub const TRIAGE: &str = include_str!("../../../skills/triage.md");

/// The prompt of the triage worker's second launch: the first prompt, then
/// the issues it left unfiled.
pub const REPAIR: &str = include_str!("../../../skills/repair.md");

/// The implementation worker's prompt, with `{{…}}` placeholders the Execute
/// stage fills.
pub const IMPLEMENT: &str = include_str!("../../../skills/implement.md");

/// The prompt of an implementation worker that repairs its patch: the first
/// prompt, then what came back.
pub const IMPLEMENT_REPAIR: &str = include_str!("../../../skills/implement-repair.md");

/// The ship worker's prompt, with `{{…}}` placeholders the Execute stage
/// fills.
pub const SHIP: &str = include_str!("../../../skills/ship.md");

/// The prompt of a ship worker that rebases its patch onto a moved target:
/// the ship prompt, then the rebase.
pub const SHIP_REBASE: &str = include_str!("../../../skills/ship-rebase.md");

/// The prompt of a ship worker whose patch's latest revision already carries
/// a review by the loop's key that does not count: the ship prompt, then a new
/// revision to review.
pub const SHIP_AGAIN: &str = include_str!("../../../skills/ship-again.md");
