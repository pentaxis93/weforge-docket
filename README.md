# docket

Radicle repository `rad:z4De6Hp2tRvKbzFq85uyybQucNnii`.

Issues filed in a Radicle repository tend to sit. `docket` is the nightly loop
that follows `weforge`'s open issues so that none does: each night it reads
every open issue that is not a sub-issue of a change homed elsewhere and gives
it a definite outcome. A routine issue, one that adds no dependency, changes no
interface, and moves no structure, is implemented as a patch, reviewed by a second
model, checked, merged, and marked solved with nobody in the path. Every other
issue it handles is clarified, routed to the repository that owns it, deferred
until a stated condition holds, or escalated to the operator.

The operator reads one morning briefing, a Markdown page in the loop's public
ledger repository, `docket-ledger`, listing what merged, what needs an answer,
and what could not be finished. The operator answers an escalation by committing
a short file to the ledger, and records a wrong routine call the same way, so
the loop reads it the next night. Static routing on the patch's paths, a sample
of completions listed for audit, and a write bound inside the only tool that can
touch an issue keep the loop's mistakes few, visible, and reversible by one
patch.

`docket` is a Rust binary with four commands: `run` (the night's cycle),
`brief` (print a day's briefing), `inspect` (print the ledger's state), and the
internal `tools` server each worker talks to. [The operations
guide](docs/operations.md) covers deploying it, reading the briefing, and
answering it. [The design](docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md)
explains why the loop works as it does.

## Source

This repository's source is on Radicle, at `rad:z4De6Hp2tRvKbzFq85uyybQucNnii`;
read it at
<https://weforge.build/nodes/seed.weforge.build/rad:z4De6Hp2tRvKbzFq85uyybQucNnii>,
or clone it without credentials from
<https://seed.weforge.build/z4De6Hp2tRvKbzFq85uyybQucNnii.git>. GitHub holds a
read-only mirror of its main branch and tags. GitHub is not the forge this
repository is developed with: it takes no issues or pull requests. Propose a
change, or report a problem, with a patch or an issue on Radicle.

## Contributing

The decisions that bind more than one WeForge repository, this one included,
are recorded in WeForge Commons, a public Radicle repository
(`rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY`): clone it with `rad clone
rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY` or read it at
<https://weforge.build/nodes/seed.weforge.build/rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY>.
Anyone may propose a decision, or a change to one, there by opening an issue or
a patch.

## Layout

- `crates/docket`: the binary. Its modules mirror the cycle: `run/` holds the
  five stages, `ledger/` the records and briefing files, `forge/` the calls to
  `rad`, `launch/` the guarded worker launch, `tools/` the tool server, and
  `routing.rs` static routing.
- `crates/agent-launch`: the worker launcher, Gazette's, copied whole.
- `crates/docket-fakes`: fakes of `rad`, the harnesses, and the forge that the
  integration tests run against.
- `skills/`: the prompts the workers follow, compiled into the binary.
- `agent-types.toml`: the capability tiers, each bound to a harness, a model, and
  an effort, and the tier each role runs on. It is the only place a model is
  named.
- `config/docket.example.toml`: the configuration to copy and fill in.

## Checks

From the repository root:

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

On shared hosts or in worktrees with a quota, follow the
[build settings in AGENTS.md](AGENTS.md).

The tests run the real `docket` binary against the fakes; the first run on the
real tools has its own checklist in the operations guide.
