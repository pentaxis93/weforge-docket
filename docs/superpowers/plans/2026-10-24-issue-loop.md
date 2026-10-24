# The Issue Loop Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `dispatch`, the works of the issue loop: a Rust binary that runs the nightly fixed cycle over `weforge`'s open issues, keeps its ledger in a Radicle repository, confines its workers to opening, revising and reviewing patches, merges accepted routine changes itself, and renders the morning briefing.

**Architecture:** One binary in a new repository, `weforge-dispatch-works`, with three crates: `agent-launch` copied verbatim from weforge-gazette, `dispatch` (the works) and `dispatch-fakes` (a multi-call fake `rad`, `claude` and `codex` over a file-based fake forge). The works owns the clock and lock, the ledger store and its Git, the stdio MCP tool server that is a worker's only route to an issue or the ledger, static routing, the merge, and the briefing renderer. Judgment lives in prompts compiled in from `skills/` and in the weforge plugin's skills the workers follow. Everything is synchronous and blocking, as Gazette is.

**Tech Stack:** Rust 1.98.0 (edition 2024), serde, serde_json (`preserve_order`), schemars 1, serde_path_to_error, toml 1, clap 4.5, thiserror 2, time 0.3, signal-hook, libc, tempfile (dev). Radicle 1.10.3 CLI, Git 2.55, Claude Code and Codex CLIs as the harnesses.

**Spec:** `docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md` (in `weforge`; Task 1 copies it and this plan into the new repository under the same paths, so both travel with the code).

**Scope of this plan.** The works repository, its tests against fakes, its operations guide and its registration on WeForge. Deployment is a second plan in `weforge-infra`, in the shape of the Gazette guest plan (`weforge-infra/docs/superpowers/plans/2026-10-21-gazette-guest.md`): a `dispatch` guest with its own Radicle key and node, `dispatch-run.timer`, the harness logins, and the identity revisions that make the loop's key a delegate on `weforge`. Those are operator acts on another repository and are out of this plan.

## Global Constraints

Settled from the spec; every task's requirements include these.

- **Name:** `dispatch`. Key alias `dispatch`; repositories `weforge-dispatch-works` (this one) and `weforge-dispatch-ledger` (created by the works on first run); MCP server name `dispatch`; Git author `Dispatch <dispatch@weforge.build>`; binary `dispatch`. (Open choice 1, default taken: a functional name, proposed by the independent review; WeForge repositories carry the `weforge-` prefix, as `weforge-gazette` does.)
- **Toolchain:** `rust-toolchain.toml` channel `1.98.0`, components rustfmt and clippy, profile minimal. `[workspace.package]` edition `"2024"`, `rust-version = "1.98.0"`, license MIT. `[workspace.lints.rust] unsafe_code = "deny"` (agent-launch's `sys.rs` keeps its `#![allow(unsafe_code)]`). `[workspace.lints.clippy] pedantic = { level = "warn", priority = -1 }`, `unwrap_used = "deny"`.
- **Checks** from the repository root: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Build with `CARGO_BUILD_JOBS=2` and a target directory outside the worktree (see the memory on the worktree quota).
- **No model names outside `agent-types.toml`.** Roles name tiers; the catalog binds tiers; code names neither a model nor a tier.
- **Workers never run `rad issue`, `rad id`, or push to a target branch.** Every worker's `PATH` begins with the `rad` shim; every clone the works makes carries the pre-push hook.
- **One worker at a time.** The works launches workers sequentially; the tool server writes ledger files directly and the works commits them at the end of each stage.
- **Writes to issues:** exactly the table in spec question 1, each bounded by the write bound in `tools/bound.rs`, which only `resolve_issue` and the works' route and clarify writes pass through.
- **Numbers (builder's choices within the spec's ranges):** timer hour 01:00 UTC; soft deadline 5 hours after it (06:00 UTC); worker timeout 45 minutes; execution cap 3 per run; audit share every completion (`audit_one_in = 1`); size bound 400 changed lines; standing-deferral age bound 90 days; stale threshold 14 days. All in the config file except the stale threshold, which is a constant.
- **Static routing paths for `weforge`:** `contracts/`, `**/Cargo.toml`, `**/Cargo.lock`, `docs/release.md`, `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING.md`, `xtask/`, `.claude/`.
- **Delivery:** `delivery = "none"` is the only value this version accepts; any other value is refused at config load with `delivery "<value>" is not supported by this version; only "none" is`. The briefing says "merged, no delivery procedure".
- **Stored JSON** is pretty-printed, two-space indent, trailing newline, written atomically (temp file, fsync, rename), and carries `"format_version": 1`.
- **Prose rules** from the repositories: text and commit messages describe the current work for a reader who knows nothing of its history; commit subjects are imperative sentences without a prefix; test names are sentences in snake_case.
- **Copy from Gazette, do not generalise:** `crates/agent-launch` whole; `tools/protocol.rs` and the `schema_for` function from `tools/args.rs`; `error.rs`, `json.rs`; the harness argv shapes from `bindings.rs`. Everything else is written for this loop.

## Review Focus

Input classes the spec implies but its text does not pin, most likely first. Each has its test in the task named.

1. **An issue whose only history is the loop's own closing write** must not be re-triaged as "changed" on the next run. Task 11 pins it: after `resolve_issue`, the record's `history_head` equals the new head and reconcile leaves the record alone.
2. **A worker that pushes a patch revision then dies** must leave an open patch the next run continues, not a second patch for the same issue. Task 13 pins it: a resumed run finds `execution.patch` set and the patch open on the forge, and launches the ship worker, not the implementer.
3. **An answer file with an unknown decision word or no `decision:` line** must appear in the briefing as unreadable, never be applied, never crash the run. Task 11 pins it.
4. **A patch whose numstat shows a binary file** (`-	-	path`) must still be routed by path, and a path under `.claude/` in any nesting must hit. Task 8 pins both.
5. **The ledger's remote moved** (the operator pushed an answer during the run) must not lose the works' commits or the operator's: fetch, rebase, push; a conflict stops the brief stage with exit 3, never a force push. Task 9 pins it.

---

### Task 1: The works repository and the copied launcher

**Files:**
- Create: `/var/home/core/src/weforge-dispatch-works/` with `Cargo.toml`, `rust-toolchain.toml`, `LICENSE` (MIT, copied from `weforge`), `README.md`, `AGENTS.md`, `CLAUDE.md` (`@AGENTS.md`), `.gitignore` (`/target`), `.weforge/method.toml` (`methodology = "superpowers"`, as weforge-gazette has), `docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md` (copy), `docs/superpowers/plans/2026-10-24-issue-loop.md` (copy of this file)
- Create: `crates/agent-launch/` copied from `/var/home/core/src/weforge-gazette/crates/agent-launch/` unchanged
- Create: `crates/dispatch/Cargo.toml`, `crates/dispatch/build.rs`, `crates/dispatch/src/main.rs`, `crates/dispatch/src/lib.rs`, `crates/dispatch/src/cli.rs`, `crates/dispatch/src/error.rs`, `crates/dispatch/src/json.rs`
- Test: `crates/dispatch/tests/cli.rs`

**Interfaces:**
- Produces: `dispatch::error::{Error, Context, Result}` (Gazette's one-string error type and its `Context` trait, copied). `dispatch::json::{write_atomic(path: &Path, value: &impl Serialize) -> Result<()>, read<T: DeserializeOwned>(path: &Path) -> Result<T>, write_text_atomic(path: &Path, text: &str) -> Result<()>}`. `cli::Command` with variants `Run { config: PathBuf, date: Option<String> }`, `Tools { session: PathBuf }`, `Brief { config: PathBuf, date: String }`, `Inspect { config: PathBuf }`. `main` checks `argv[1] == agent_launch::GATE_COMMAND` first and calls `agent_launch::gate_main`, as Gazette's does; otherwise clap. Exit code 2 for a clap or `Err` result.
- `build.rs` sets `DISPATCH_REVISION` from `git rev-parse HEAD` (or `DISPATCH_REVISION` in the environment); `dispatch --version` prints `dispatch 0.1.0 (<revision>)`.

- [ ] **Step 1: Create the repository and copy the launcher**

```bash
mkdir -p /var/home/core/src/weforge-dispatch-works && cd /var/home/core/src/weforge-dispatch-works && git init -b main
cp -r /var/home/core/src/weforge-gazette/crates/agent-launch crates/
cp /var/home/core/src/weforge/LICENSE LICENSE
mkdir -p docs/superpowers/specs docs/superpowers/plans
cp /var/home/core/src/weforge/docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md docs/superpowers/specs/
cp /var/home/core/src/weforge/docs/superpowers/plans/2026-10-24-issue-loop.md docs/superpowers/plans/
```

Workspace `Cargo.toml`: `members = ["crates/*"]`, `resolver = "3"`, the package and lints tables from Global Constraints, `[profile.dev] debug = "line-tables-only"`, and `[workspace.dependencies]` for the stack listed in the header, versions as weforge-gazette's `Cargo.toml` pins them.

`AGENTS.md` says: what the repository is (the works of the issue loop, spec path), the checks, "Deliver Radicle patches to `main`", the prose rule, and the WeForge Method pointer as weforge-gazette's `AGENTS.md` carries it.

- [ ] **Step 2: Write the failing CLI test**

```rust
// crates/dispatch/tests/cli.rs
#[test]
fn version_names_the_program_and_its_revision() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dispatch")).arg("--version").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("dispatch 0.1.0 ("), "{text}");
    assert!(text.trim_end().ends_with(')'));
}

#[test]
fn an_unknown_subcommand_exits_2() {
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_dispatch")).arg("frobnicate").status().unwrap();
    assert_eq!(status.code(), Some(2));
}
```

- [ ] **Step 3: Run it to verify it fails**

Run: `CARGO_TARGET_DIR=/tmp/dispatch-target CARGO_BUILD_JOBS=2 cargo test -p dispatch --test cli`
Expected: FAIL (no `dispatch` package).

- [ ] **Step 4: Implement the crate skeleton**

`crates/dispatch/Cargo.toml`: package `dispatch`, version `0.1.0`, `[[bin]] name = "dispatch"`, dependencies agent-launch (path), clap, serde, serde_json, thiserror, time, toml, schemars, serde_path_to_error, signal-hook, libc; dev-dependency tempfile. `error.rs` and `json.rs` copied from Gazette (`json.rs` gains `write_text_atomic`). `cli.rs` as in Interfaces; each command is a stub returning `Err("not yet")` except `--version`.

- [ ] **Step 5: Run the tests, fmt and clippy**

Run: `cargo test -p dispatch --test cli && cargo test -p agent-launch && cargo fmt --check && cargo clippy --all-targets -- -D warnings` (with the target-dir and jobs variables)
Expected: all PASS, agent-launch's own tests included.

- [ ] **Step 6: Commit**

```bash
git add -A && git commit -m "Found the works of the issue loop with its launcher"
```

---

### Task 2: Configuration and the capability catalog

**Files:**
- Create: `crates/dispatch/src/config.rs`, `crates/dispatch/src/catalog.rs`, `crates/dispatch/src/doctrine.rs`, `agent-types.toml`, `config/dispatch.example.toml`

**Interfaces:**
- Produces, in `config.rs`:

```rust
pub struct Config { pub identity: Identity, pub work: PathBuf, pub ledger: LedgerConfig, pub run: RunConfig, pub repositories: Vec<Repository>, pub harnesses: Harnesses }
pub struct Identity { pub rad_home: PathBuf, pub did: String, pub alias: String, pub ssh_auth_sock: Option<PathBuf> }
pub struct LedgerConfig { pub name: String, pub operator_did: String, pub rid: Option<String> }
pub struct RunConfig { pub timer_hour_utc: u8, pub deadline_hours: u8, pub worker_timeout_minutes: u32, pub execution_cap: u32, pub audit_one_in: u32, pub size_bound: u32, pub deferral_age_days: u32 }
pub struct Repository { pub name: String, pub rid: String, pub target: String, pub escalate_paths: Vec<String>, pub checks: Vec<Vec<String>>, pub check_env: BTreeMap<String, String>, pub delivery: Delivery }
pub enum Delivery { None }
pub struct Harnesses { pub rad_bin: PathBuf, pub method_checkout: PathBuf }
pub const STALE_DAYS: i64 = 14;
pub fn load(path: &Path) -> Result<Config>;
pub fn parse(text: &str) -> Result<Config>;
impl Config { pub fn repository(&self, rid: &str) -> Option<&Repository>; }
```

  The file has a top-level `format_version = 1`; another value fails with `configuration <path>: format_version <n> is not known; this dispatch reads 1`. Every raw struct is `deny_unknown_fields`; `rad_home`, `work`, `method_checkout`, `rad_bin` must be absolute; `did` must start with `did:key:`; `rid` with `rad:`; `escalate_paths` non-empty; `execution_cap`, `audit_one_in` at least 1; `timer_hour_utc` under 24. `[harnesses] method_checkout` is the weforge-method checkout whose `weforge/skills/<name>/SKILL.md` the Codex ship worker is told to read.

- Produces, in `catalog.rs`:

```rust
pub enum Harness { Claude, Codex }  impl Harness { pub fn program(self) -> &'static str }
pub enum Effort { Low, Medium, High, Xhigh }  impl Effort { pub fn as_str(self) -> &'static str }
pub struct Binding { pub tier: String, pub harness: Harness, pub model: String, pub effort: Effort }
pub enum Role { Triage, Implement, Ship }  impl Role { pub fn name(self) -> &'static str }
pub struct Catalog { /* tiers, roles */ }
impl Catalog { pub fn parse(text: &str) -> Result<Catalog>; pub fn compiled() -> Result<Catalog>; pub fn binding(&self, role: Role) -> Result<Binding>; pub fn require_harnesses(&self, path: &OsStr) -> Result<()>; }
```

  `agent-types.toml` is compiled in by `doctrine::AGENT_TYPES: &str = include_str!("../../../agent-types.toml")`. A role naming a tier the catalog lacks fails `parse` with `role <role> names tier <tier>, which agent-types.toml does not define`. The model string is validated as Gazette's is: non-empty, no leading `-`, no whitespace or control characters.

- [ ] **Step 1: Write `agent-types.toml` and the example config**

```toml
# agent-types.toml: the loop's capability tiers, bound to harnesses and models.
format_version = 1

[tiers.trusted]
description = "The level trusted to change repositories unattended, at high effort."
harness = "claude"
model = "claude-opus-5-5"
effort = "high"

[tiers.second_opinion]
description = "The same level on a different model family, at high effort, so a review is fresh eyes and not a cheaper pair."
harness = "codex"
model = "gpt-6-astra"
effort = "high"

[roles]
triage = "trusted"
implement = "trusted"
ship = "second_opinion"
```

`config/dispatch.example.toml` carries the Global Constraints' numbers and `weforge`'s entry: `name = "weforge"`, `rid = "rad:zyT4ocmuv2yx1aT2B9CQVwtVoFzr"`, `target = "main"`, the nine `escalate_paths`, `checks` as the six argv lists from `weforge`'s AGENTS.md (`["cargo","fmt","--check"]`, `["cargo","clippy","--all-targets","--","-D","warnings"]`, `["cargo","test"]`, `["cargo","xtask","check-versions"]`, `["cargo","xtask","check-macos"]`, `["cargo","xtask","check-publish"]`), `check_env = { CARGO_BUILD_JOBS = "2" }`, `delivery = "none"`. Identity, work and ledger paths follow the Gazette guest's shape: `/var/lib/dispatch/radicle`, `/var/lib/dispatch/work`; `operator_did = "did:key:z6Mkj8Xj5E73628Jhxv2JgTkhWqPod7LNqZsiw9JP5kC6JBD"` (babbie); `method_checkout = "/var/lib/dispatch/method"`.

- [ ] **Step 2: Write the failing tests** (unit tests in both modules)

```rust
fn the_example_configuration_loads() { let c = parse(include_str!("../../../config/dispatch.example.toml")).unwrap(); assert_eq!(c.repositories[0].name, "weforge"); assert_eq!(c.run.execution_cap, 3); assert!(matches!(c.repositories[0].delivery, Delivery::None)); }
fn another_format_version_is_refused() { let e = parse(&example().replace("format_version = 1", "format_version = 2")).unwrap_err(); assert!(e.to_string().contains("format_version 2 is not known; this dispatch reads 1")); }
fn a_delivery_other_than_none_is_refused() { ... contains(r#"delivery "ssh" is not supported by this version; only "none" is"#) }
fn an_unknown_key_is_named() { ... parse with `[run] colour = 1` ... contains("colour") }
fn a_relative_work_path_is_refused() { ... contains("work.path must be an absolute path") }
fn the_compiled_catalog_binds_every_role() { let c = Catalog::compiled().unwrap(); for r in [Role::Triage, Role::Implement, Role::Ship] { c.binding(r).unwrap(); } assert_ne!(c.binding(Role::Implement).unwrap().harness, c.binding(Role::Ship).unwrap().harness); }
fn a_role_naming_an_unknown_tier_is_reported() { ... Catalog::parse(text with `ship = "cheap"`) ... contains("role ship names tier cheap, which agent-types.toml does not define") }
fn a_missing_tier_table_is_reported() { ... remove `[tiers.second_opinion]` ... Err }
fn a_harness_is_found_only_as_an_executable_on_path() { tempdir with an executable `claude` and a non-executable `codex`; require_harnesses errs naming `codex` }
```

- [ ] **Step 3: Run to verify they fail**

Run: `cargo test -p dispatch -- config catalog`
Expected: FAIL to compile (modules missing).

- [ ] **Step 4: Implement `config.rs`, `catalog.rs`, `doctrine.rs`**

Raw `serde` structs with `deny_unknown_fields`, then a validating conversion; errors prefixed `configuration <path>: ` in `load`. `require_harnesses` searches `path` for each distinct `Harness::program()` with the executable bit, message `` `<program>`, bound to tier <tier>, is not an executable on PATH ``.

- [ ] **Step 5: Run the tests**

Run: `cargo test -p dispatch`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add -A && git commit -m "Read the configuration and the capability catalog"
```

---

### Task 3: Ledger records and store

**Files:**
- Create: `crates/dispatch/src/ledger/mod.rs`, `crates/dispatch/src/ledger/records.rs`, `crates/dispatch/src/ledger/store.rs`

**Interfaces:**
- Produces, in `records.rs` (all `Serialize, Deserialize, Clone, Debug, PartialEq`, `deny_unknown_fields`, each file-level type carrying `format_version: u32`):

```rust
pub const FORMAT_VERSION: u32 = 1;
pub struct TriageRecord { pub format_version: u32, pub rid: String, pub issue: String, pub title: String, pub author: String, pub judged_at: OffsetDateTime, pub history_head: String, pub outcome: Outcome, pub evidence: String, pub prior: Vec<PriorOutcome>, pub writes: Vec<IssueWrite>, pub execution: Option<Execution>, pub follow_ups: Vec<FollowUp>, pub status: RecordStatus, pub standing_listed: Option<Date> }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome { Routine { acceptance: String }, Clarify { question: String }, Route { destination: String, title: String, description: String }, Defer { reason: String, revisit: Revisit }, Escalate { decision: String, options: Vec<String>, escalation: String } }
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Revisit { After { date: Date }, IssueSolved { rid: String, issue: String }, PatchMerged { rid: String, patch: String }, ReleaseAtLeast { rid: String, version: String }, PathChanged { rid: String, path: String, since: String } }
pub struct PriorOutcome { pub judged_at: OffsetDateTime, pub outcome: Outcome, pub invalidated_by: Invalidation }
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum Invalidation { OtherIdentity { op: String }, RevisitMet, Answer { escalation: String }, Failure { reason: String } }
pub struct IssueWrite { pub kind: WriteKind, pub at: OffsetDateTime, pub history_head_after: String }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WriteKind { Resolved { patch: String, commit: String }, Routed { new_issue: String, destination: String }, Clarified }
pub struct Execution { pub worktree: PathBuf, pub step: Step, pub patch: Option<String>, pub reviewed_revision: Option<String>, pub merged_commit: Option<String>, pub review_rejections: u8, pub check_failures: u8, pub target_moves: u8, pub run: Date }
#[serde(rename_all = "snake_case")]
pub enum Step { Implement, Routing, Ship, Checks, Merge, Resolve, Done, Escalated, Stopped }
pub struct FollowUp { pub title: String, pub description: String, pub opened_as: Option<String> }
#[serde(rename_all = "snake_case")]
pub enum RecordStatus { Open, Resolved, Closed, SolvedByOthers, Untriaged }
pub struct Escalation { pub format_version: u32, pub id: String, pub rid: String, pub issue: Option<String>, pub raised: Date, pub decision: String, pub options: Vec<String>, pub evidence: String, pub patch: Option<String>, pub status: EscalationStatus }
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EscalationStatus { Standing, Answered { file: String, applied: Date }, Unreadable { file: String, problem: String }, Withdrawn }
pub struct RunJournal { pub format_version: u32, pub date: Date, pub started_at: OffsetDateTime, pub deadline_at: OffsetDateTime, pub stages: Vec<StageResult>, pub launches: Vec<LaunchRecord>, pub completions: Vec<Completion>, pub unfinished: Vec<String>, pub due_deferrals: Vec<String>, pub unknown_answers: Vec<String>, pub measurements: Option<Measurements>, pub complete: bool }
#[serde(rename_all = "snake_case")] pub enum Stage { Sync, Reconcile, Triage, Execute, Brief }
pub struct StageResult { pub stage: Stage, pub completed_at: OffsetDateTime, pub notes: Vec<String> }
pub struct LaunchRecord { pub role: String, pub tier: String, pub harness: String, pub model: String, pub served_model: ServedModel, pub issue: Option<String>, pub attempt_dir: PathBuf, pub outcome: String, pub seconds: u64 }
#[serde(tag = "state", rename_all = "snake_case")] pub enum ServedModel { Confirmed { model: String }, Unconfirmed, Mismatch { model: String } }
pub struct Completion { pub rid: String, pub issue: String, pub patch: String, pub commit: String, pub delivery: String, pub audited: bool }
pub struct Measurements { pub open_issues: u32, pub triaged_within_one_run: u32, pub filed_this_run: u32, pub stale_untriaged: u32, pub open_escalations: u32, pub oldest_escalation_days: Option<i64>, pub median_escalation_answer_hours: Option<f64>, pub median_filing_to_first_triage_hours: Option<f64>, pub median_filing_to_solved_days: Option<f64>, pub routine_completions: u32, pub corrections: u32, pub wrong_call_rate: Option<f64>, pub incomplete_runs: u32 }
```

- Produces, in `store.rs`:

```rust
pub struct Ledger { root: PathBuf }
impl Ledger {
    pub fn open(root: &Path) -> Result<Ledger>;              // root must hold a `.git`
    pub fn root(&self) -> &Path;
    pub fn triage(&self, rid: &str, issue: &str) -> Result<Option<TriageRecord>>;
    pub fn write_triage(&self, record: &TriageRecord) -> Result<()>;   // issues/<rid>/<issue>.json
    pub fn triages(&self, rid: &str) -> Result<Vec<TriageRecord>>;
    pub fn escalation(&self, id: &str) -> Result<Option<Escalation>>;
    pub fn write_escalation(&self, e: &Escalation) -> Result<()>;      // escalations/<id>/escalation.json + escalation.md (rendered)
    pub fn escalations(&self) -> Result<Vec<Escalation>>;
    pub fn next_escalation_id(&self, date: Date) -> Result<String>;    // "esc-YYYYMMDD-<n>", n from 1 per date
    pub fn answer_files(&self, id: &str) -> Result<Vec<(String, String)>>; // (file name, text) under escalations/<id>/answer-*.md, sorted
    pub fn journal(&self, date: Date) -> Result<Option<RunJournal>>;
    pub fn write_journal(&self, j: &RunJournal) -> Result<()>;          // runs/<date>.json
    pub fn journals(&self) -> Result<Vec<RunJournal>>;
    pub fn corrections_text(&self) -> Result<String>;                   // every corrections/*.md concatenated with a `## <file>` heading each
    pub fn corrections_count(&self) -> Result<u32>;
    pub fn write_briefing(&self, date: Date, text: &str) -> Result<()>; // briefings/<date>.md
    pub fn write_index(&self, text: &str) -> Result<()>;
    pub fn write_readme(&self, text: &str) -> Result<()>;
}
```

  The rid directory segment is the RID without `rad:`. `escalation.md` is the human form: title line `# <id>: <decision>`, then the issue, options as a list, evidence, and a closing paragraph telling the operator how to answer (the format Task 11 reads).

- [ ] **Step 1: Write the failing tests**

```rust
fn a_triage_record_round_trips_through_the_store()   // write_triage then triage equals
fn a_record_with_another_format_version_is_refused()  // file with "format_version": 2 → Err containing "format_version 2"
fn escalation_ids_count_up_within_a_date()            // esc-20261025-1 then esc-20261025-2; a new date starts at 1
fn answer_files_are_sorted_by_name()
fn corrections_text_concatenates_every_file_with_its_heading()
fn an_outcome_serialises_with_its_kind_tag()          // Outcome::Defer → {"kind":"defer","reason":..,"revisit":{"type":"after","date":"2026-12-01"}}
```

- [ ] **Step 2: Run to verify they fail** (`cargo test -p dispatch ledger`) — FAIL to compile.

- [ ] **Step 3: Implement `records.rs` and `store.rs`** using `json::write_atomic` and `json::read`; dates serialise as `YYYY-MM-DD` and instants as RFC 3339 through `time`'s serde features.

- [ ] **Step 4: Run the tests** — PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Keep the ledger's records as versioned files"
```

---

### Task 4: The fake forge and the fake `rad`

**Files:**
- Create: `crates/dispatch-fakes/Cargo.toml`, `crates/dispatch-fakes/src/main.rs`, `crates/dispatch-fakes/src/lib.rs`, `crates/dispatch-fakes/src/forge.rs`, `crates/dispatch-fakes/src/rad.rs`
- Create: `crates/dispatch/tests/support/mod.rs`

**Interfaces:**
- The fakes binary is multi-call by `argv[0]` file name: `rad` runs `rad::main`, `claude` and `codex` run `harness::main` (Task 7); any other name prints usage and exits 2.
- Environment: `DISPATCH_FAKE_FORGE=<dir>` names the fake forge; `DISPATCH_FAKE_STATE=<dir>` holds `plan.json`, `journal.jsonl`, `counts.json` (Task 7).
- Fake forge layout, in `forge.rs`:

```
<forge>/identity.json                 {"did": "did:key:…", "alias": "dispatch", "ssh_key": "ssh-ed25519 …"}
<forge>/repos/<rid>/repo.json         {"name": "weforge", "default_branch": "main", "delegates": ["did:key:…"]}
<forge>/repos/<rid>/git/              a bare repository; the works' clones use it as remote `rad` (file URL); receive.advertisePushOptions=true
<forge>/repos/<rid>/issues.json       {"<issue id>": {"ops": [{"id","author","timestamp","actions":[{"type":"comment","body":..},{"type":"edit","title":..}|{"type":"lifecycle","state":{"status":..,"reason":..}}]}]}}
<forge>/repos/<rid>/patches.json      {"<patch id>": {"title","author","target","state":{"status":"open"},"revisions":{"<rev>":{"id","oid","base","description":[{"body"}],"reviews":{"<key>":{"author":{"id"},"verdict","summary"}},"timestamp"}},"merges":{}}}
```

  `pub struct Forge` with `pub fn open(dir: &Path) -> Forge`, `pub fn create_repository(&self, rid: &str, name: &str, delegates: &[&str]) -> Result<()>` (creates the bare repo), `pub fn open_issue(&self, rid, author_did, title, body, timestamp) -> String` (id = sha1 of the content, 40 hex), `pub fn append_op(&self, rid, issue, author, actions)`, `pub fn open_patch(&self, rid, author, title, base, head, description) -> String`, `pub fn add_revision(...)`, `pub fn review(&self, rid, patch, revision, author_did, verdict, summary)`, `pub fn merged_state(&self, rid, patch) -> PatchStateView` which computes `merged` when the bare repo's `refs/heads/<target>` contains the latest revision's `oid` (via `git merge-base --is-ancestor`). Issue state is derived from the last `lifecycle` action, `open` by default.

- The fake `rad` implements, printing what the real 1.10.3 prints in the shapes Task 5 parses:
  `self --did|--alias|--ssh-key`; `sync --fetch <RID>` (journals, exits 0); `clone <RID> <PATH>` (`git clone -o rad <forge>/repos/<rid>/git <PATH>`); `cob list --repo --type` (ids, one per line); `cob log --repo --type xyz.radicle.issue --object --format json` (one op per line, fields `id, actions, author (key without did:key:), timestamp, parents`); `cob show --repo --type xyz.radicle.issue --object` (`{"title","state":{"status","reason"?},"thread":{"comments":{<id>:{"author","body","replyTo",..}}},"labels":[],"assignees":[]}`); `cob show --type xyz.radicle.patch` (the patches.json entry with `state` and `merges` computed); `issue open --repo -t -d` (prints `✓ Issue <id> opened` and the id on its own line, appends the op authored by identity.json); `issue comment <id> -m --repo`; `issue state --solved|--closed <id> --repo`; `patch review <id> --revision --accept|--reject -m --repo`; `inspect --delegates --repo` (one DID per line); `init --name --default-branch --public --no-confirm [PATH]` (creates a repo entry with a new rid `rad:z<22 random base58 chars>` and adds remote `rad`; prints the rid in a `Repository <rid> created` line); `id update --delegate <DID> --no-confirm --repo` (adds to delegates). Every invocation appends `{"argv": [...], "cwd": ..}` to `<state>/rad.jsonl` when `DISPATCH_FAKE_STATE` is set. Anything else exits 64 with `fake rad: unsupported: <argv>`.

- `tests/support/mod.rs`:

```rust
pub fn fakes() -> &'static Path;                // cargo build -p dispatch-fakes --message-format=json once per test binary (OnceLock), as Gazette's support does
pub struct World { pub dir: TempDir, pub forge: Forge, pub bin: PathBuf, pub work: PathBuf, pub config: PathBuf, pub state: PathBuf, pub agent: SshAgent }
impl World {
    pub fn new() -> World;                       // symlinks fakes as bin/rad, bin/claude, bin/codex; symlinks real git, ssh-keygen, ssh-add; starts `ssh-agent -D -a <sock>` with a fresh ed25519 key whose public half goes into identity.json; creates weforge's fake repository with one commit on main and writes a config pointing at everything, deadline far away, timer hour of now
    pub fn config_with(&self, edit: impl FnOnce(&mut toml::Table)) -> PathBuf;
    pub fn dispatch(&self) -> Command;           // env_clear, PATH=bin, HOME, GIT_CONFIG_NOSYSTEM=1, SSH_AUTH_SOCK, DISPATCH_FAKE_FORGE, DISPATCH_FAKE_STATE
    pub fn run(&self, date: &str) -> std::process::Output;   // dispatch run --config --date
    pub fn ledger(&self) -> PathBuf;             // <work>/ledger
    pub fn plan(&self, plan: serde_json::Value); // writes plan.json
    pub fn rad_calls(&self) -> Vec<Vec<String>>;
    pub fn weforge_rid(&self) -> &str;
}
```

- [ ] **Step 1: Write the failing tests** (`crates/dispatch-fakes/tests/rad.rs`)

```rust
fn cob_log_prints_one_operation_per_line_with_its_author_key()
fn cob_show_of_an_issue_derives_its_state_from_the_last_lifecycle_action()
fn cob_show_of_a_patch_reports_merged_once_the_target_contains_its_head()
fn issue_open_appends_an_operation_by_the_fake_identity_and_prints_the_id()
fn an_unsupported_command_exits_64()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement `forge.rs`, `rad.rs`, `main.rs`, and `tests/support/mod.rs`** (the support module compiles even though no test in `dispatch` uses it yet; mark unused items `#[allow(dead_code)]` only inside support).
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Fake the forge and the rad command for tests"
```

---

### Task 5: Reading the forge

**Files:**
- Create: `crates/dispatch/src/forge/mod.rs`, `crates/dispatch/src/forge/rad.rs`, `crates/dispatch/src/forge/issue.rs`, `crates/dispatch/src/forge/patch.rs`
- Create: `crates/dispatch/tests/fixtures/issue-log.jsonl`, `issue-show.json`, `patch-show.json` (captured from the real `rad` 1.10.3 against `weforge`: issue `2df00e70f4e5c30ed3211890c5b3d179e989b057` and the patch `cob list` prints first; the capture is part of this step)
- Test: `crates/dispatch/tests/forge.rs`

**Interfaces:**

```rust
pub struct Rad { pub bin: PathBuf, pub rad_home: PathBuf, pub state_journal: Option<PathBuf> }
impl Rad {
    pub fn new(config: &Config) -> Rad;
    pub fn self_did(&self) -> Result<String>;
    pub fn self_ssh_key(&self) -> Result<String>;
    pub fn sync_fetch(&self, rid: &str) -> Result<()>;
    pub fn clone(&self, rid: &str, into: &Path) -> Result<()>;
    pub fn issue_ids(&self, rid: &str) -> Result<Vec<String>>;
    pub fn issue(&self, rid: &str, id: &str) -> Result<Issue>;
    pub fn issue_history(&self, rid: &str, id: &str) -> Result<IssueHistory>;
    pub fn open_issue(&self, rid: &str, title: &str, description: &str) -> Result<String>;
    pub fn comment(&self, rid: &str, issue: &str, body: &str) -> Result<()>;
    pub fn set_state(&self, rid: &str, issue: &str, state: IssueState) -> Result<()>;
    pub fn patch_ids(&self, rid: &str) -> Result<Vec<String>>;
    pub fn patch(&self, rid: &str, id: &str) -> Result<PatchState>;
    pub fn delegates(&self, rid: &str) -> Result<Vec<String>>;
    pub fn init_repository(&self, path: &Path, name: &str) -> Result<String>;     // rad init --name --default-branch main --public --no-confirm; returns the RID
    pub fn add_delegate(&self, rid: &str, did: &str) -> Result<()>;               // rad id update --delegate --no-confirm --repo
}
pub enum IssueState { Open, Closed, Solved }
pub struct Issue { pub id: String, pub title: String, pub state: IssueState, pub author: String /* did:key:… of the first op */, pub opened_at: OffsetDateTime, pub body: String, pub comments: Vec<Comment> }
pub struct Comment { pub author: String, pub body: String }
impl Issue { pub fn render(&self) -> String }   // the Markdown the triage worker reads: title, id, state, author, opened, body, comments
pub struct Op { pub id: String, pub author: String /* did:key:… */, pub timestamp: OffsetDateTime, pub actions: Vec<String> }
pub struct IssueHistory { pub ops: Vec<Op> }
impl IssueHistory { pub fn parse(jsonl: &str) -> Result<IssueHistory>; pub fn head(&self) -> &str; pub fn ops_since<'a>(&'a self, head: &str) -> &'a [Op]; pub fn other_identity_since(&self, head: &str, me: &str) -> Option<&Op>; }
pub enum PatchStatus { Draft, Open, Merged { revision: String, commit: String }, Archived }
pub struct Review { pub author: String /* did:key:… */, pub verdict: Option<Verdict>, pub summary: String }
pub enum Verdict { Accept, Reject }
pub struct Revision { pub id: String, pub head: String, pub base: String, pub description: String, pub timestamp: OffsetDateTime, pub reviews: Vec<Review> }
pub struct PatchState { pub id: String, pub title: String, pub status: PatchStatus, pub target: String, pub revisions: Vec<Revision> /* by timestamp */ }
impl PatchState { pub fn parse(id: &str, json: &str) -> Result<PatchState>; pub fn latest(&self) -> &Revision; pub fn accepted_by(&self, did: &str) -> Option<&Revision>; pub fn rejected_by(&self, did: &str) -> Option<&Revision>; pub fn resolves(&self) -> Vec<String>; }  // issue ids from `Resolves issue <ID>.` lines in the latest description
```

  `rad cob log` orders newest first; `IssueHistory::parse` reverses so `ops[0]` is the creation and `head()` is the latest op's id. Authors in `cob log` lack the `did:key:` prefix; the parser adds it so every DID in the works is the full form.

- [ ] **Step 1: Capture the fixtures** with the real `rad` (read-only commands) and write the failing tests

```rust
fn an_issue_history_parses_the_real_log_oldest_first()         // fixture: 3 ops, head is the lifecycle op, all by babbie's DID
fn other_identity_since_ignores_operations_by_me()
fn a_patch_parses_its_revisions_reviews_and_merge()           // fixture patch: status Merged, latest revision oid, reviews map keyed by author key
fn resolves_reads_issue_ids_from_the_description()            // "Resolves issue 2521f856fda88db51a1b901db2a434ea0ed1a987." → one id
fn the_fake_rad_round_trips_an_issue_and_its_history()        // World: open issue through forge, read with Rad, history head equals last op
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement the four modules.** Every `rad` invocation runs with `RAD_HOME` set, `--repo <rid>` where the subcommand accepts it, `--no-announce` on `issue` writes (announcement is the Sync stage's `rad sync` job), and the output captured; a non-zero exit becomes `Err` carrying stderr.
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Read issues and patches from the forge"
```

---

### Task 6: The tool server and the write bound

**Files:**
- Create: `crates/dispatch/src/tools/mod.rs`, `crates/dispatch/src/tools/protocol.rs` (copied from Gazette, `serverInfo.name` = `dispatch`), `crates/dispatch/src/tools/args.rs` (`schema_for` copied; the argument types below), `crates/dispatch/src/tools/bound.rs`, `crates/dispatch/src/tools/session.rs`
- Modify: `crates/dispatch/src/cli.rs` (`Tools { session }` runs the server)
- Test: `crates/dispatch/tests/tools.rs`

**Interfaces:**
- `session.rs`: the tool server reads `<session>/tools.json`:

```rust
pub struct Session { pub format_version: u32, pub role: Role, pub ledger: PathBuf, pub rid: String, pub repository: String, pub date: Date, pub issues: Vec<String>, pub tools: Vec<String>, pub did: String, pub rad_bin: PathBuf, pub rad_home: PathBuf }
pub fn write(dir: &Path, session: &Session) -> Result<()>;  pub fn read(dir: &Path) -> Result<Session>;
```

  Tools per role: triage `["file_triage", "file_escalation"]`; implement `["record_outcome", "file_escalation"]`; ship `["record_outcome"]`. `resolve_issue` is in no role's list in this version: the works calls it in-process after it has verified the merge (spec question 7, step 6), so no worker reaches the point where its bound would pass.

- `args.rs` (each `#[derive(Serialize, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]`, every field documented; the doc comment on the struct is the tool description):

```rust
/// File the triage of one issue in this session's scope. Returns the record's path, or every problem found.
pub struct FileTriage { pub issue: String, pub outcome: TriageOutcome, pub evidence: String }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriageOutcome { Routine { acceptance: String }, Clarify { question: String }, Route { destination: String, title: String, description: String }, Defer { reason: String, revisit: Revisit }, Escalate { decision: String, options: Vec<String> } }
/// Raise an escalation that is not the triage of one issue, or that concerns a patch. Returns its identifier.
pub struct FileEscalation { pub issue: Option<String>, pub patch: Option<String>, pub decision: String, pub options: Vec<String>, pub evidence: String }
/// Report what an implementation or ship launch did for one issue.
pub struct RecordOutcome { pub issue: String, pub result: WorkResult, pub follow_ups: Vec<FollowUp> }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkResult { Patch { patch: String, head: String }, Reviewed { patch: String, revision: String, head: String, verdict: ReviewVerdict, message: String }, NotRoutine { reason: String }, Failed { reason: String } }
#[serde(rename_all = "snake_case")] pub enum ReviewVerdict { Accepted, Rejected }
pub struct FollowUp { pub title: String, pub description: String }
/// Make the one closing write to an issue the works has resolved: a comment naming the patch and merged commit, and the state solved.
pub struct ResolveIssue { pub issue: String, pub patch: String, pub commit: String }
```

  `Revisit` is `ledger::records::Revisit` with `JsonSchema` derived; `Date` fields are strings `YYYY-MM-DD` at the schema boundary.

- `mod.rs`:

```rust
pub type Problems = Vec<String>;
pub struct Server { session: Session, ledger: Ledger, rad: Rad, log: File }
impl Server { pub fn open(session_dir: &Path) -> Result<Server>; pub fn serve_stdio(&mut self) -> Result<()>; }
impl protocol::Handler for Server { ... }   // tools() lists only session.tools; call() dispatches by name; log() appends to <session>/tools.jsonl
pub fn file_triage(s: &mut Server, args: FileTriage) -> Result<String, Problems>;
pub fn file_escalation(s: &mut Server, args: FileEscalation) -> Result<String, Problems>;
pub fn record_outcome(s: &mut Server, args: RecordOutcome) -> Result<String, Problems>;
pub fn resolve_issue(ledger: &Ledger, rad: &Rad, did: &str, rid: &str, args: &ResolveIssue, now: OffsetDateTime) -> Result<String, Problems>;   // also the works' in-process entry
pub fn started(session_dir: &Path) -> bool;   // tools.jsonl has an initialize line
```

  Problems are complete lists, not the first failure: an issue outside `session.issues` (`issue <id> is not in this session's scope`); a defer date not after the session date (`revisit after <date> is not after today`); a route destination that is neither `rad:…` nor `loop:<name>` (`destination must be a repository RID or loop:<name>`); empty `decision`, `acceptance`, `question`, `reason` or `evidence` (`<field> must not be empty`); a second `file_triage` for an issue already filed this session (`issue <id> is already filed this session; the first filing stands`); a `WorkResult::Patch` whose `patch` is not 40 hex (`patch must be a full patch ID`). `file_triage` writes the `TriageRecord` with `history_head` taken from the issue file the works staged (`<session>/issues/<id>.head`), `judged_at` now, `prior` carried over from the existing record. `Escalate` and `file_escalation` allocate `next_escalation_id` and write the escalation. `record_outcome` writes `<session>/outcome-<issue>.json` for the works to read; follow-ups go into the record's `follow_ups` with `opened_as: None`.

- `bound.rs`:

```rust
pub enum Permit { Allowed, Refused(String) }
pub fn may_write(record: &TriageRecord, history: &IssueHistory, me: &str, answered_since: Option<OffsetDateTime>) -> Permit;
```

  Allowed when `record.writes` is empty; otherwise when `history.other_identity_since(last.history_head_after, me)` is some, or `answered_since` is after `last.at`. Refusal text: `the loop already wrote to issue <id> on <date> (<kind>); no other identity has written to it since and no answer names it`. `resolve_issue` loads the record, computes the permit against the live history, and on `Allowed` runs `comment` then `set_state(Solved)`, then re-reads the history and appends the `IssueWrite` with the new head, sets `status: Resolved`, and returns `resolved issue <id>: comment and state solved`. The comment text is exactly `Resolved by patch <P>, merged as <C>.`

- [ ] **Step 1: Write the failing tests**

Schema tests (unit, in `args.rs`), copied in form from Gazette: every tool schema has `additionalProperties: false`, a description on every property, no `$ref` or `$defs`.

```rust
// tests/tools.rs, driving `dispatch tools --session <dir>` over stdio with newline-delimited JSON-RPC
fn initialize_then_tools_list_names_only_the_roles_tools()        // triage session → file_triage, file_escalation; no record_outcome
fn file_triage_writes_the_record_and_answers_its_path()
fn file_triage_outside_the_sessions_scope_lists_every_problem()  // two problems in one answer, isError true
fn a_defer_whose_date_is_not_after_today_is_refused()
fn an_escalate_outcome_allocates_an_identifier_and_writes_the_escalation()
fn a_second_filing_of_the_same_issue_is_refused_and_the_first_stands()
fn record_outcome_with_a_short_patch_id_is_refused()
fn the_write_bound_allows_a_first_write()
fn the_write_bound_refuses_a_second_write_while_nobody_else_wrote()
fn the_write_bound_allows_a_write_after_another_identitys_operation()
fn the_write_bound_allows_a_write_after_an_operator_answer()
fn resolve_issue_comments_marks_solved_and_records_the_new_head()  // World + fake forge; afterwards history.head == record.writes[0].history_head_after
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement the module**, wiring `cli::Command::Tools` to `Server::open(&session).serve_stdio()`.
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Serve the workers' tools and bound every write to an issue"
```

---

### Task 7: Launching a worker: bindings, guards, timeout, served model

**Files:**
- Create: `crates/dispatch/src/launch/mod.rs`, `crates/dispatch/src/launch/bindings.rs`, `crates/dispatch/src/launch/guards.rs`, `crates/dispatch/src/launch/attempt.rs`
- Create: `crates/dispatch-fakes/src/harness.rs`, `crates/dispatch-fakes/src/tools.rs` (MCP client, copied in shape from gazette-fakes)
- Test: `crates/dispatch/tests/launch.rs`

**Interfaces:**
- `bindings.rs` (from Gazette's, server name `dispatch`):

```rust
pub struct ToolServer { pub command: PathBuf, pub args: Vec<String> }   // dispatch tools --session <dir>
impl ToolServer { pub fn for_session(dispatch: &Path, session: &Path) -> ToolServer; pub fn claude_config(&self) -> serde_json::Value; }
pub fn argv(binding: &Binding, attempt: &Path, tools: &ToolServer) -> Vec<OsString>;
```

  Claude: `claude --print --dangerously-skip-permissions --model <m> --effort <e> --output-format stream-json --verbose --mcp-config <attempt>/mcp.json --strict-mcp-config`. Codex: `codex exec --dangerously-bypass-approvals-and-sandbox --model <m> -c model_reasoning_effort="<e>" --json --output-last-message <attempt>/last-message.txt -c mcp_servers.dispatch.command=<json string> -c mcp_servers.dispatch.args=<json array> -c mcp_servers.dispatch.required=true`. Prompt on stdin.

- `guards.rs`:

```rust
pub struct Guards { pub bin: PathBuf, pub hooks: PathBuf }
pub fn install(work: &Path, real_rad: &Path) -> Result<Guards>;   // <work>/guards/bin/rad (mode 755) and <work>/guards/hooks/pre-push (mode 755), rewritten every run
impl Guards { pub fn path_env(&self, inherited: Option<&OsStr>) -> OsString; pub fn arm(&self, clone: &Path) -> Result<()>; }   // arm: git -C clone config core.hooksPath <hooks>
pub const UNGUARDED_HOOKS: &str = "/var/empty";   // the works' own pushes pass `-c core.hooksPath=/var/empty`
```

  The shim, exact text:

```sh
#!/bin/sh
# dispatch's rad shim: issue and identity writes are the works' own acts.
for a in "$@"; do
  case "$a" in
    -*) continue ;;
    issue|id)
      echo "dispatch: 'rad $a' is refused in a worker. The works makes issue and identity writes from your filed result; report what you needed in your result instead." >&2
      exit 125 ;;
    *) break ;;
  esac
done
exec "__REAL_RAD__" "$@"
```

  The hook, exact text:

```sh
#!/bin/sh
# dispatch's pre-push hook: a worker opens and revises patches; merging is the works' act.
status=0
while read -r local_ref local_sha remote_ref remote_sha; do
  case "$remote_ref" in
    refs/patches|refs/heads/patches/*) ;;
    *)
      echo "dispatch: pushing to $remote_ref is refused in a worker; only refs/patches and refs/heads/patches/* may be pushed. Report this refusal in your result." >&2
      status=1 ;;
  esac
done
exit $status
```

- `attempt.rs` and `mod.rs`:

```rust
pub struct Launch { pub role: Role, pub binding: Binding, pub cwd: PathBuf, pub prompt: String, pub session: PathBuf, pub env: Vec<(OsString, OsString)>, pub timeout: Duration, pub issue: Option<String> }
pub enum Finished { Done { last_message: String, served: ServedModel }, Failed { reason: String }, Stopped { after: Duration } }
pub fn run(launch: &Launch, dispatch: &Path, interrupt: &Interrupt, record: &mut Vec<LaunchRecord>) -> Result<Finished>;
pub fn served_model(stdout_jsonl: &str, harness: Harness, requested: &str) -> ServedModel;
pub fn clear_stale_git_locks(worktree: &Path) -> Result<Vec<PathBuf>>;   // removes *.lock under `git rev-parse --git-dir` and `--git-common-dir`
```

  `run` writes `<session>/attempt-<n>/{prompt.txt,mcp.json}` and a `LaunchSpec` whose `env` carries `PATH` from `Guards::path_env`, `RAD_HOME`, `HOME`, `SSH_AUTH_SOCK` when configured, and nothing else from the parent but `TERM`; `facts` records role, tier, model. A per-launch `Interrupt::new()` is triggered with `SIGTERM` by a watcher thread when either the run's registered `Interrupt` fires or `timeout` elapses; `Err(Interrupted)` with the run's interrupt unfired is `Finished::Stopped`, after `clear_stale_git_locks(cwd)`. A non-zero exit or signal relaunches once in `attempt-2`; a second failure is `Finished::Failed` with `; the tool server was never initialized` appended when `tools::started` is false. For Claude, `served_model` reads the first `{"type":"system","subtype":"init"}` event's `model`: equal gives `Confirmed`, different gives `Mismatch` and `run` returns `Failed { reason: "the harness served <m> for tier <t>, which asks for <requested>" }` without relaunching. For Codex, `Unconfirmed`. `last_message` is Codex's `last-message.txt` or the Claude `result` event's `result` field.

- Fake harness (`harness.rs`): reads the prompt from stdin, finds the line `- session: <dir>`, appends `{program, argv, prompt, cwd, pid}` to `<state>/journal.jsonl`, picks its plan from `<state>/plan.json[role]` (role from the line `- role: <role>`), where the plan is an array of launches each an array of actions, consumed in order per role through `counts.json`. Actions:

```json
{"call": "file_triage", "arguments": {...}}
{"commit": {"path": "docs/x.md", "content": "..."}, "message": "..."}
{"push_patch": {"title": "...", "description": "Resolves issue <ID>.\n..."}}   // git push -o no-sync rad HEAD:refs/heads/patches/<new id>; registers the patch in patches.json with base = merge-base with target; records the id for the next `call` as "$PATCH"
{"push_revision": "$PATCH"}                                                       // a new revision on the patch the session's prompt names under `- patch: <id>`
{"push_ref": "refs/heads/main"}                                                   // expected to be refused by the hook; the exit status is journaled
{"rad": ["issue", "list"]}                                                        // runs rad through PATH; journals exit status and stderr
{"review": "accept" | "reject", "message": "..."}                                 // forge.review by identity.json on the latest revision
{"exit": 7}
{"wait_for": "release"}                                                           // blocks until <state>/release exists (timeout tests)
{"served_model": "some-other-model"}                                              // the init event names this model instead of the requested one
```

  Then prints the harness's output: Claude `{"type":"system","subtype":"init","model":…,"mcp_servers":[{"name":"dispatch","status":"connected"}]}` then `{"type":"result","result":"<text>"}`; Codex `{"type":"thread.started"}`, `{"type":"turn.completed"}` and writes `--output-last-message`.

- [ ] **Step 1: Write the failing tests**

```rust
fn claude_argv_passes_the_strict_mcp_config()
fn codex_argv_passes_the_dispatch_server_as_config_overrides()
fn the_shim_refuses_rad_issue_and_rad_id_with_exit_125()          // run <guards>/bin/rad issue list with a fake real rad; also `rad -q id list`
fn the_shim_passes_patch_and_other_subcommands_through()
fn the_hook_refuses_a_push_to_the_target_branch()                 // an armed clone pushing HEAD:refs/heads/main to the bare remote: exit non-zero, remote ref unchanged
fn the_hook_allows_pushes_to_refs_patches_and_patch_heads()
fn a_served_model_that_differs_fails_the_launch_without_relaunch() // plan served_model; journal shows one launch; Finished::Failed names both models
fn a_crashing_worker_is_relaunched_once_then_fails()              // plan [[exit 7],[exit 7]] → two journal lines, Failed
fn a_worker_past_its_timeout_is_stopped_and_stale_locks_are_removed()  // plan wait_for release, timeout 2 s; a planted .git/index.lock is gone; Stopped
fn codex_launches_record_the_served_model_as_unconfirmed()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement the modules and the fake harness.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Launch guarded workers and check the model they were served"
```

---

### Task 8: Static routing

**Files:**
- Create: `crates/dispatch/src/routing.rs`
- Test: unit tests in the module, plus `crates/dispatch/tests/routing.rs` for the Git part

**Interfaces:**

```rust
pub struct Routing { pub patterns: Vec<String>, pub size_bound: u32 }
pub enum Verdict { Clear { changed_lines: u32 }, Hit { paths: Vec<String> }, TooLarge { changed_lines: u32 } }
pub fn matches(pattern: &str, path: &str) -> bool;
impl Routing { pub fn from(repo: &Repository, size_bound: u32) -> Routing; pub fn check(&self, clone: &Path, base: &str, head: &str) -> Result<Verdict>; }
```

  Pattern rules: a pattern ending in `/` matches every path under that directory; a pattern starting `**/` matches a path whose file name equals the rest at any depth; otherwise the path must equal the pattern. `check` runs `git -C clone diff --numstat --no-renames <base> <head>`; a binary line (`-	-	path`) counts 0 lines and is still matched; `Hit` wins over `TooLarge`; lines = added + removed over all paths.

- [ ] **Step 1: Write the failing tests**

```rust
fn a_directory_pattern_matches_everything_under_it()          // "contracts/" vs "contracts/registry.md"; not "contracts.md"
fn a_double_star_pattern_matches_the_file_name_at_any_depth() // "**/Cargo.toml" vs "Cargo.toml" and "crates/x/Cargo.toml"; not "Cargo.toml.bak"
fn a_plain_pattern_matches_only_its_exact_path()
fn a_nested_claude_directory_hits()                           // ".claude/" vs ".claude/settings.json"
fn a_binary_change_under_a_routed_path_hits()                 // repo fixture with a binary blob under contracts/
fn a_change_over_the_size_bound_is_too_large()                // 401 added lines in a clear path
fn a_clear_change_reports_its_size()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Route a patch by the paths it changes and its size"
```

---

### Task 9: The ledger's Git: creation, signed commits, fetch, rebase, push

**Files:**
- Create: `crates/dispatch/src/ledger/git.rs`, `crates/dispatch/src/ledger/readme.rs`
- Test: `crates/dispatch/tests/ledger_git.rs`

**Interfaces:**

```rust
pub struct LedgerGit { clone: PathBuf, rad: Rad, signing_key: String /* ssh public key line */, ssh_auth_sock: Option<PathBuf> }
impl LedgerGit {
    pub fn open_or_create(config: &Config, rad: &Rad) -> Result<(LedgerGit, Ledger)>;   // <work>/ledger; absent and config.ledger.rid None → create; absent and rid Some → rad clone
    pub fn rid(&self) -> Result<String>;                                                // rad inspect --rid
    pub fn commit_all(&self, message: &str) -> Result<Option<String>>;                   // git add -A; nothing staged → None; else commit -S, returns the sha
    pub fn fetch(&self) -> Result<()>;                                                   // git fetch rad main
    pub fn publish(&self) -> Result<Published>;                                          // fetch; rebase onto rad/main; push rad main
}
pub enum Published { Pushed { head: String }, Conflict { paths: Vec<String> } }
pub fn readme_text(loop_name: &str, works_rid: &str) -> String;
```

  Creation: `git init -b main <work>/ledger`, write `README.md` (how to read the briefing, how to answer an escalation, how to record a correction: the formats Task 11 and the spec's question 6 fix), `index.md` placeholder, an initial signed commit `Found the dispatch ledger`, `rad.init_repository` for `weforge-dispatch-ledger`, then `rad.add_delegate(rid, config.ledger.operator_did)`. Every git command runs with `-c gpg.format=ssh -c user.signingkey=key::<signing_key> -c user.name=Dispatch -c user.email=dispatch@weforge.build -c maintenance.auto=false -c gc.auto=0`, `RAD_HOME`, and `SSH_AUTH_SOCK` when set. `publish`: `git fetch rad main`; if `rad/main` is not an ancestor of `HEAD`, `git rebase rad/main`; on conflict `git rebase --abort` and return `Conflict` with `git diff --name-only --diff-filter=U` taken before the abort; then `git push -o no-sync rad main:main`, read back `git ls-remote rad refs/heads/main` equals `HEAD`.

- [ ] **Step 1: Write the failing tests**

```rust
fn a_first_run_creates_the_ledger_with_two_delegates()        // World: open_or_create; forge repo exists with name weforge-dispatch-ledger; delegates = [dispatch, operator]
fn commits_are_signed_by_the_loops_key()                       // git verify-commit with an allowed-signers file naming dispatch@weforge.build
fn publish_rebases_onto_an_operator_commit_and_pushes_both()   // operator clone adds escalations/esc-x/answer-1.md and pushes; works commits index.md; publish → Pushed; remote log has both
fn a_conflicting_answer_file_stops_publication_without_force() // both sides edit the same path → Conflict naming it; remote head unchanged
fn commit_all_with_nothing_changed_commits_nothing()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Keep the ledger in a signed, two-delegate Radicle repository"
```

---

### Task 10: The run: lock, journal, deadline, sync, and a quiet-night briefing

**Files:**
- Create: `crates/dispatch/src/run/mod.rs`, `crates/dispatch/src/run/lock.rs`, `crates/dispatch/src/run/clock.rs`, `crates/dispatch/src/run/sync.rs`, `crates/dispatch/src/run/brief.rs` (minimal: counts and standing items; Task 14 completes it)
- Modify: `crates/dispatch/src/cli.rs` (`Run`, `Inspect`)
- Test: `crates/dispatch/tests/run.rs`

**Interfaces:**

```rust
pub struct Run { pub config: Config, pub catalog: Catalog, pub date: Date, pub journal: RunJournal, pub ledger: Ledger, pub ledger_git: LedgerGit, pub rad: Rad, pub guards: Guards, pub interrupt: Interrupt, pub dispatch_bin: PathBuf }
pub fn run(config_path: &Path, date: Option<Date>) -> Result<u8>;       // exit code
impl Run { pub fn past_deadline(&self) -> bool; pub fn stage_done(&self, stage: Stage) -> bool; pub fn finish_stage(&mut self, stage: Stage, notes: Vec<String>) -> Result<()>; /* writes journal, commit_all("Record the <stage> stage of <date>") */ }
pub mod lock { pub struct Lock(File); pub fn take(work: &Path) -> Result<Option<Lock>>; }   // <work>/.dispatch.lock via File::try_lock; None when held
pub mod clock { pub fn deadline(date: Date, run: &RunConfig) -> OffsetDateTime; pub fn today_utc() -> Date; }
pub mod sync { pub fn run(r: &mut Run) -> Result<()>; }   // for each repository: rad sync --fetch; clone into <work>/repos/<name> if absent (then guards.arm); git -C clone fetch rad; record open issue ids in the stage notes; `ledger_git.fetch()` and a fast-forward of the ledger checkout to `rad/main` when it is behind
```

  Exit codes: 0 every stage complete; 1 complete with unfinished work (`journal.unfinished` non-empty, or the deadline stopped launches); 2 configuration or command error before the run began; 3 the briefing could not be committed and pushed. A held lock prints `a dispatch run holds <work>/.dispatch.lock; this firing does nothing` and exits 0. `run` for a date whose journal is complete re-renders nothing and exits with the journal's code. Resume: an incomplete journal continues at the first stage not in `journal.stages`. `inspect` prints the config path, work path, ledger RID, the last journal's date and completeness, and whether the lock is held.

  The Brief stage in this task renders the fixed six headings with "None." and the header line, writes `briefings/<date>.md`, `index.md`, `commit_all`, `publish`; a `Conflict` or push failure sets exit 3.

- [ ] **Step 1: Write the failing tests**

```rust
fn a_run_over_a_repository_with_no_issues_leaves_a_journal_and_a_briefing()   // exit 0; runs/<date>.json complete with five stages; briefings/<date>.md has the six headings; ledger remote has the commits
fn a_second_firing_while_the_lock_is_held_does_nothing()                       // hold the lock from the test; exit 0, message on stdout, no journal
fn a_rerun_of_a_complete_date_changes_nothing()
fn a_run_resumes_at_the_first_incomplete_stage()                               // write a journal with Sync done; run; Sync not repeated (rad.jsonl shows no second sync)
fn a_run_started_after_the_deadline_still_briefs()                             // timer hour so that deadline passed; exit 1; briefing says launches were not made; journal.complete true
fn inspect_names_the_ledger_and_the_last_run()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement**, with Reconcile, Triage and Execute as stages that record "nothing to do" until Tasks 11–13 fill them.
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Run the fixed cycle under a lock with a journal and a briefing"
```

---

### Task 11: Reconcile: answers, invalidation, deferral conditions, solved by others

**Files:**
- Create: `crates/dispatch/src/run/reconcile.rs`, `crates/dispatch/src/run/answers.rs`, `crates/dispatch/src/run/revisit.rs`
- Test: `crates/dispatch/tests/reconcile.rs`

**Interfaces:**

```rust
// answers.rs
pub struct Answer { pub decision: Decision, pub text: String }
pub enum Decision { Routine, Defer(Revisit), Route { destination: String }, Close { reason: String }, Withdraw }
pub fn parse(text: &str) -> Result<Answer, String>;
// revisit.rs
pub fn met(revisit: &Revisit, r: &Run, today: Date) -> Result<bool>;
pub fn parse_condition(text: &str) -> Result<Revisit, String>;   // "after 2026-12-01" | "issue-solved <rid> <issue>" | "patch-merged <rid> <patch>" | "release-at-least <rid> <version>" | "path-changed <rid> <path> <commit>"
// reconcile.rs
pub fn run(r: &mut Run) -> Result<()>;
```

  Answer file format, fixed here and documented in the ledger README: header lines `key: value` until the first blank line, then prose. `decision:` is required and one of `routine`, `defer`, `route`, `close`, `withdraw`; `defer` requires `revisit:` in `parse_condition`'s syntax; `route` requires `destination:`; `close` takes the prose as its reason. Anything else is `Err` with the problem (`no decision line`, `decision "<w>" is not one of routine, defer, route, close, withdraw`, `defer needs a revisit line`).

  `reconcile::run`, in order, for every served repository: (1) for each standing escalation with answer files not yet applied: parse; unreadable → `EscalationStatus::Unreadable`, listed in the briefing; readable → apply to the issue's record (`Routine` sets outcome Routine with `acceptance` = the prose; `Defer` sets a deferral; `Route` sets a route; `Close` closes the issue through the write bound with the reason as comment and state closed; `Withdraw` marks withdrawn), status `Answered`, `prior` gains the old outcome with `Invalidation::Answer`. An answer under an escalation already answered is left in place and ignored. An answer directory whose id matches no escalation goes to `journal.unknown_answers`. (2) for each record: if the issue is no longer open on the forge and the record is not `Resolved` or `Closed`, set `SolvedByOthers`; else if `issue_history.other_identity_since(record.history_head, me)` is some, move the outcome to `prior` with `OtherIdentity { op }` and set `status: Untriaged`. (3) for each `Defer` record: `revisit::met` → `prior` with `RevisitMet`, `Untriaged`, listed in `journal.due_deferrals`. (4) open issues with no record get a stub record `Untriaged` (history head, title, author) so Triage has its list. Finish the stage.

  `met`: `After` → today ≥ date; `IssueSolved` → `rad.issue(rid, issue).state == Solved`; `PatchMerged` → `rad.patch(...).status` is `Merged`; `ReleaseAtLeast` → any tag from `git -C clone tag --merged rad/<target>` whose last `-`-separated segment, with an optional leading `v`, parses as `MAJOR.MINOR.PATCH` and is ≥ version; `PathChanged` → `git -C clone diff --quiet <since> rad/<target> -- <path>` exits 1.

- [ ] **Step 1: Write the failing tests**

```rust
fn an_answer_parses_its_decision_and_prose()
fn an_answer_without_a_decision_line_is_unreadable()
fn an_answer_with_an_unknown_decision_word_is_unreadable_and_names_it()
fn a_routine_answer_makes_the_issue_routine_and_marks_the_escalation_answered()
fn an_answer_to_an_answered_escalation_is_ignored()
fn an_answer_under_an_unknown_identifier_is_listed_for_the_briefing()
fn an_operation_by_another_identity_invalidates_the_triage()
fn the_loops_own_closing_write_does_not_invalidate_the_record()     // Review Focus 1: resolve_issue then reconcile; status stays Resolved, prior empty
fn a_solved_issue_is_marked_solved_by_others()
fn each_revisit_condition_is_met_only_by_its_fact()                  // one case per variant, met and unmet
fn a_met_deferral_returns_the_issue_to_triage_with_its_record_as_prior()
fn an_unmet_deferral_is_not_read_or_mentioned()                      // rad.jsonl has no cob show for it beyond the open-issue listing
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Reconcile answers, changed issues and due deferrals before triage"
```

---

### Task 12: Triage: the worker, coverage, and the works' route and clarify writes

**Files:**
- Create: `crates/dispatch/src/run/triage.rs`, `skills/triage.md`, `skills/repair.md`
- Modify: `crates/dispatch/src/doctrine.rs` (`TRIAGE: &str`, `REPAIR: &str` via `include_str!`)
- Test: `crates/dispatch/tests/triage.rs`

**Interfaces:**

```rust
pub fn run(r: &mut Run) -> Result<()>;
pub fn stage_session(r: &Run, repo: &Repository, issues: &[Issue], histories: &[IssueHistory], prior: &[TriageRecord]) -> Result<PathBuf>;   // <work>/runs/<date>/triage/<name>/: tools.json, issues/<id>.md, issues/<id>.head, prior/<id>.json, corrections.md
pub fn prompt(repo: &Repository, session: &Path, worktree: &Path, issue_ids: &[String]) -> String;
pub fn apply_writes(r: &mut Run, repo: &Repository) -> Result<()>;   // route and clarify writes from the records filed this run
```

  The triage worker runs on `Role::Triage` in a fresh worktree of the clone at `rad/<target>` (`<work>/worktrees/<name>/triage-<date>`, removed after the stage). The prompt (`skills/triage.md` with `{{…}}` placeholders filled by `prompt`) opens with the print-mode notice from the claude-worker skill, then the lines `- role: triage`, `- session: <dir>`, `- repository: <name> (<rid>) at <worktree>`, the issue files to read, the corrections file, the prior records, and the triage doctrine: the five outcomes with their evidence (spec question 3), the routine line's seven criteria (question 6), the typed revisit conditions (question 4), the rule that anything needing the operator's word is an escalation, the `file_triage` tool as the only way to file, and "file a record for every issue listed; the works refuses nothing you file but relaunches you once for any issue left unfiled". The worker gets `file_triage` and `file_escalation`.

  Coverage: after the launch, issues in scope with no record filed this session get one relaunch with `skills/repair.md` (the original prompt plus the list of unfiled issues); still unfiled → `journal.unfinished` gains `triage of <id> was not filed`.

  `apply_writes`: for each record filed this run with `Outcome::Route`: `destination` `rad:…` → `rad.open_issue(destination, title, description)` (the description names the source issue and repository, as the radicle skill asks), then, through `bound::may_write`, `comment` naming the new issue and `set_state(Closed)`, append `IssueWrite::Routed`; `loop:<name>` → no issue is opened, the record stays as a route and the briefing lists it under unfinished as `route to loop:<name> has no destination repository`. `Outcome::Clarify`: author is a WeForge identity when it is the loop's own DID, the operator's DID, or a delegate of any served repository (`rad.delegates`); outside identity → `comment` with the question through the bound, `IssueWrite::Clarified`; WeForge identity → `file_escalation`-shaped escalation `decision: <question>`, no write. A refused permit goes into the stage notes.

- [ ] **Step 1: Write the failing tests**

```rust
fn the_triage_worker_receives_every_untriaged_issue_as_a_file()            // plan files all; session dir has issues/<id>.md for each; prompt names them
fn an_unfiled_issue_triggers_one_repair_launch_then_is_listed_unfinished() // plan: first launch files none, second files one of two
fn a_route_to_a_repository_opens_the_issue_there_and_closes_this_one()     // fake forge: destination repo gains an issue; source has comment + closed; writes recorded
fn a_clarify_for_an_outside_author_writes_one_question()
fn a_clarify_for_a_weforge_identity_becomes_an_escalation_and_writes_nothing()
fn a_second_route_on_the_same_issue_is_refused_by_the_bound()
fn the_triage_prompt_carries_the_corrections_file_and_prior_records()
fn the_worker_cannot_run_rad_issue()                                       // plan action {"rad": ["issue","list"]} → journal exit 125
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement, and write `skills/triage.md` and `skills/repair.md`.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Triage every new or invalidated issue and make the route and clarify writes"
```

---

### Task 13: Execute: implement, route, ship, merge, verify, resolve

**Files:**
- Create: `crates/dispatch/src/run/execute.rs`, `crates/dispatch/src/run/merge.rs`, `crates/dispatch/src/run/checks.rs`, `skills/implement.md`, `skills/implement-repair.md`, `skills/ship.md`, `skills/ship-rebase.md`
- Modify: `crates/dispatch/src/doctrine.rs`
- Test: `crates/dispatch/tests/execute.rs`

**Interfaces:**

```rust
// execute.rs
pub fn run(r: &mut Run) -> Result<()>;                       // routine records, oldest judged_at first, up to execution_cap, skipping none past the deadline
pub fn step(r: &mut Run, repo: &Repository, record: &mut TriageRecord) -> Result<()>;   // advances record.execution through Step until Done, Escalated or Stopped, writing the record after every step
pub fn implement_prompt(repo, issue: &Issue, record, worktree, session, corrections: &str) -> String;
pub fn ship_prompt(repo, patch: &str, worktree, session, method_checkout: &Path) -> String;
// merge.rs
pub enum Pushed { Done, Refused(String), TargetMoved { target_head: String } }
pub fn fast_forward(clone: &Path, head: &str, target: &str) -> Result<Pushed>;    // git -c core.hooksPath=/var/empty push -o no-sync rad <head>:refs/heads/<target>
pub fn confirmed(rad: &Rad, clone: &Path, rid: &str, patch: &str, head: &str, target: &str) -> Result<bool>;   // PatchStatus::Merged{commit==head} and ls-remote target == head
// checks.rs
pub struct CheckFailure { pub argv: Vec<String>, pub status: i32, pub tail: String }
pub fn run_all(repo: &Repository, worktree: &Path, timeout: Duration) -> Result<Result<(), CheckFailure>>;   // each argv in order, env from check_env plus PATH, HOME; first failure stops
```

  Steps, each a `Step` value persisted before the next begins:

  1. `Implement`: `git -C clone fetch rad`; `git worktree add <work>/worktrees/<name>/<issue short> -b dispatch/<issue short> rad/<target>` (reuse when it exists); launch `Role::Implement` with `skills/implement.md`: print-mode notice, `- role: implement`, `- session:`, `- issue: <id>` and its file, the triage record, the corrections, the repository's instructions by path, and the brief from spec question 7 step 1 (documentation in the same patch, `Resolves issue <ID>.` in the description, the description carries what was asked, why routine under the line, what changed and why that way, how to reverse it; stop at the open patch; report through `record_outcome`; `rad issue`, `rad id` and pushes to the target are refused and must be reported, not retried). Outcome `Patch` → `execution.patch`, `Step::Routing`. `NotRoutine` → escalate with the reason, `Step::Escalated`. `Failed`, `Finished::Failed` → escalate `routine attempt failed: <reason>`, `Escalated`. `Stopped` → `Step::Stopped`, listed unfinished.
  2. `Routing`: `Routing::check(clone, base, head)` on the patch's latest revision. `Hit`/`TooLarge` → escalation naming the patch and paths, `Escalated`, patch left open. `Clear` → `Step::Ship`.
  3. `Ship`: launch `Role::Ship` with `skills/ship.md`: codex-worker's required-skill lines for `<method_checkout>/weforge/skills/{method,ship,radicle,reshape}/SKILL.md`, then `- role: ship`, `- session:`, `- patch: <id>`, and the brief: run ship to the endpoint "reviewed, not merged" on this patch in this worktree; where the repository names no review practice, review the change yourself against the issue, the routine line (quoted) and the repository's instructions and checks; record an accepting or rejecting review on the revision; report through `record_outcome`. Then the works reads the forge: `accepted_by(me)` on the latest revision and no `rejected_by(me)` on it → `reviewed_revision`, `Step::Checks`; a rejection → `review_rejections += 1`; first → relaunch `Implement` in the same worktree with `skills/implement-repair.md` (the review message as the brief), then back to `Routing`; second → escalate naming the patch and the review. No review recorded → treat as a failed launch.
  4. `Checks`: `Routing::check` again on the reviewed head (a hit escalates); `checks::run_all`; failure → `check_failures += 1`; first → `Implement` repair with the failure's tail; second → escalate naming the patch and the check.
  5. `Merge`: `fast_forward`. `TargetMoved` → `target_moves += 1`; first → `Ship` with `skills/ship-rebase.md` (rebase onto the current target, publish the revision, review again); second → leave open, unfinished. `Refused` → unfinished with the message. `Done` → `confirmed` must be true, else unfinished `merge not confirmed by the forge`; then `merged_commit`, `Step::Resolve`. Then `git -C clone fetch rad`.
  6. `Resolve`: `Delivery::None` → delivery text `merged, no delivery procedure`; `tools::resolve_issue` in-process; a refused bound is unfinished (the merge stands); `Completion` appended with `audited: completions_this_run % audit_one_in == 0` (every one when `audit_one_in` is 1); `Step::Done`, `status: Resolved`; worktree removed, branch deleted.

  Resume: a record with `execution` not `Done`/`Escalated` is picked up first, at its `step`, and before continuing the works reads the forge: a `Step::Implement` with the patch already open under this issue (`PatchState::resolves` names it) moves to `Routing` without a launch (Review Focus 2).

- [ ] **Step 1: Write the failing tests**

```rust
fn a_routine_issue_is_implemented_reviewed_merged_and_resolved()           // plans: implement → commit + push_patch + call record_outcome; ship → review accept + record_outcome; forge: patch merged, target at head, issue solved with the exact comment; journal has one completion audited
fn a_patch_touching_a_routed_path_leaves_the_patch_open_and_escalates()    // commit under contracts/
fn a_rejecting_review_relaunches_the_implementer_once_in_the_same_worktree()
fn a_second_rejection_escalates_naming_the_patch_and_the_review()
fn a_failing_check_gets_one_repair_and_a_second_failure_escalates()        // repo check argv ["sh","-c","test -f ok"]; repair plan adds the file
fn a_moved_target_sends_the_patch_back_to_ship_once()                      // test moves main on the bare repo between review and merge
fn a_second_move_leaves_the_patch_open_for_the_next_run()
fn the_cap_bounds_executions_per_run_oldest_first()                        // cap 1, two routine issues; the older one executes
fn a_stopped_implementer_is_listed_unfinished_and_resumed_from_its_patch() // Review Focus 2: first run plan pushes a patch then wait_for release; worker stopped; second run skips Implement and launches ship
fn a_not_routine_report_escalates_without_a_patch()
fn no_launch_begins_past_the_deadline()
fn the_closing_comment_names_the_patch_and_the_merged_commit()
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement the modules and the four skill texts.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Carry a routine issue from implementation to the closing write"
```

---

### Task 14: The briefing, the index and the measurements

**Files:**
- Modify: `crates/dispatch/src/run/brief.rs`
- Create: `crates/dispatch/src/run/measure.rs`, `crates/dispatch/src/ledger/index.rs`
- Modify: `crates/dispatch/src/cli.rs` (`Brief` re-renders from the ledger)
- Test: `crates/dispatch/tests/brief.rs`

**Interfaces:**

```rust
pub fn render(ledger: &Ledger, config: &Config, journal: &RunJournal, previous: Option<&RunJournal>) -> Result<String>;
pub fn render_index(ledger: &Ledger, config: &Config, last: &RunJournal) -> Result<String>;
pub fn measure(ledger: &Ledger, config: &Config, rad: &Rad, journal: &RunJournal, today: Date) -> Result<Measurements>;
pub fn measurements_line(m: &Measurements) -> String;
```

  Briefing text, fixed order and headings:

```
# Dispatch briefing, <date>

<Served: weforge (N open issues, T triaged this run, D deferred). Run began <HH:MM> UTC and completed every stage. | …did not complete every stage: <reasons>.>

## 1. Routine changes completed
- weforge <issue short> <title>: patch <P short>, merged as <C short>; merged, no delivery procedure.
## 2. Escalations
### New this run
- <id>: <decision> (weforge <issue short>). Options: …  Answer: escalations/<id>/
### Standing
- <id> (since <date>): <decision>
## 3. Deferrals that came due
## 4. Unfinished work
## 5. Audit sample
## 6. Measurements
<one line>
```

  Empty sections print `None.` Standing escalations are rendered from their files unchanged every morning. A deferral with an `After` condition whose `judged_at` is older than `deferral_age_days` appears once under section 3 as `standing since <date>`; the render sets the record's `standing_listed` to the briefing date and later runs skip records where it is set. Unreadable answers and unknown identifiers go under section 4. Section 5 lists every `Completion` with `audited: true` as `glance: weforge <issue short>, patch <P short>, commit <C short>`. The measurements line prints the `Measurements` fields in order, `key=value`, with `-` for `None`.

  `index.md`: served repositories, open escalations with ids, deferred issues with their conditions, the last run's date and completeness, and a link to the latest briefing.

- [ ] **Step 1: Write the failing tests**

```rust
fn a_quiet_night_prints_the_counts_and_none_under_every_section()
fn completed_changes_name_issue_patch_commit_and_delivery()
fn new_escalations_come_before_standing_ones_and_standing_text_is_unchanged()   // two runs; the standing entry's text is byte-equal
fn a_standing_deferral_is_listed_once()                                        // deferral 91 days old: appears in run 1, not in run 2
fn unreadable_answers_and_unknown_identifiers_appear_under_unfinished()
fn every_completion_is_in_the_audit_sample_when_the_share_is_one()
fn the_measurements_line_counts_stale_untriaged_issues_and_incomplete_runs()
fn brief_rerenders_the_same_text_from_the_ledger()                             // dispatch brief --date equals briefings/<date>.md
```

- [ ] **Step 2: Run to verify they fail** — FAIL to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests** — PASS.
- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Render the morning briefing, the index and the measurements"
```

---

### Task 15: Operations guide, README, and the first local trial

**Files:**
- Create: `docs/operations.md`
- Modify: `README.md`, `config/dispatch.example.toml` (final values), `AGENTS.md` ("Where the work stands")

**Interfaces:** none new.

- [ ] **Step 1: Write `docs/operations.md`**: prerequisites (rad 1.10.3, git, claude and codex logged in, a weforge-method checkout at `method_checkout`); the config file by table; `dispatch run`, `brief`, `inspect` and their exit codes; where the ledger, clones, worktrees and run sessions live under `work`; how to read the briefing (weforge.build page of the ledger or `briefings/<date>.md` in a checkout); how to answer an escalation (the answer file format, committed signed by the operator's key and pushed); how to record a correction (`corrections/<date>-<n>.md`: issue, change, what was wrong, what the criterion should have caught); the guards and what a refused `rad issue` or push looks like in a worker's result; that a recurring correction is a patch to the routine line or `escalate_paths`; the delegate prerequisite (the loop's key on each served repository and the operator's on the ledger); and that deployment follows the Gazette guest's arrangement in weforge-infra.

- [ ] **Step 2: Write `README.md`**: what dispatch is, the spec, the layout (three crates, `skills/`, `agent-types.toml`, `config/`), the checks, and a link to operations.

- [ ] **Step 3: A local trial against the fakes**: `World`-style but by hand: run `cargo test -p dispatch --test execute a_routine_issue_is_implemented_reviewed_merged_and_resolved -- --nocapture` and read the produced `briefings/<date>.md` from the test's temp dir (keep it with `TMPDIR` set) to check the prose reads well on a narrow terminal (`fold -w 60`). Fix wording in `brief.rs` as needed.

- [ ] **Step 4: Run every check**

Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "Describe how dispatch is run, answered and corrected"
```

---

### Task 16: Register the works repository on WeForge

**Files:** none in the tree.

- [ ] **Step 1: Register** from the repository root, as the host's key (babbie), following the existing command grammar:

```bash
weforge init --name weforge-dispatch-works --description "The works of the issue loop: the clock, ledger, tool server and merge of dispatch"
```

Expected: a public Radicle repository seeded by this node and by WeForge; the report names the RID.

- [ ] **Step 2: Record the RID** in `README.md` and `AGENTS.md`, commit (`Name the repository's RID`), and push `main` with `git push -o no-sync rad main`.

- [ ] **Step 3: Hand over.** The next plan is the `dispatch` guest in weforge-infra: grant, accounts, key creation and escrow, node, `dispatch-run.service` and `.timer` at 01:00 UTC, harness logins, the identity revisions adding the loop's DID as a delegate on `weforge` (signed from babbie and oreb, as the delegate-hosts memory describes), the ledger's registration on WeForge after the first run creates it, and the two-week credibility run from the spec's "Smallest credible first version".

---

## Self-review

**Spec coverage.** Question 1 (comment discipline): Tasks 6, 7, 12, 13. Question 2 (ledger): Tasks 3, 9. Question 3 (outcomes): Tasks 6, 12. Question 4 (revisit conditions): Task 11. Question 5 (escalations, briefing, answers): Tasks 6, 11, 14. Question 6 (routine line, static routing, audit, corrections): Tasks 8, 12, 13, 14. Question 7 (implementation path, run time): Tasks 7, 13. Question 8 (scope, cadence, fixed cycle): Tasks 2, 10. Question 9 (identity): Task 9 for the ledger; the served repositories' delegate work is deployment (Task 16 hand-over). Question 10 (measurements): Task 14. "The works" section, Models: Task 2 (catalog), Task 7 (served-model check). Repositories: Tasks 1, 16. "Where it runs": out of scope by declaration, handed over in Task 16. Smallest credible first version: every item but the two-week run and the phone reading, which follow deployment. Left to the builder: every bullet is settled in a task's Interfaces block (JSON shapes in 3; prompts in 12 and 13; numbers in Global Constraints; shim and hook text in 7; fetch-and-rebase in 9; "operation by another identity" in 5 and 6; fakes in 4 and 7; container and timer handed over).

**Gaps found and fixed while reviewing:** the spec's `escalations/<id>.md` became a directory `escalations/<id>/` so answers are files beside the escalation and never conflict with the works' files (Task 3, Review Focus 5). The spec lists `resolve_issue` among the server's tools; the plan registers it as a tool but gives it to no role, since the works alone reaches the point where its bound passes (Task 6 says why). Delivery accepts only `none`, since the first version serves `weforge`, which has no delivery procedure; a wider `Delivery` is a later change to `config.rs` and a third launch in `execute.rs`.

**Type consistency.** `Role`, `Binding`, `Harness`, `Effort` come from `catalog.rs` and are used by `launch`, `tools::session` and `run`. `Revisit` is defined once in `ledger::records` and reused by `tools::args` and `run::revisit`. `IssueHistory::other_identity_since(head, me) -> Option<&Op>` is what `bound::may_write` and `reconcile` call. `ServedModel` and `LaunchRecord` live in `records.rs` and are filled by `launch::run`. `Step` names match between `records.rs` and `execute.rs`.

**Proportion.** The plan is of a size with the spec; code blocks are signatures, exact copy the spec or the guards fix, and test names with their assertions.
