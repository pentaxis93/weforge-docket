# Project instructions

This repository is `docket`, the root of WeForge's nightly issue loop. It holds
the works: the `docket` binary, which triages `weforge`'s open issues, launches
workers to implement the routine ones as patches, keeps its ledger in the
Radicle repository `docket-ledger` and renders the morning briefing. The
[design](docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md)
governs what it does. [docs/operations.md](docs/operations.md) covers running
the works: deploying it, reading its briefing, answering its escalations.

Decisions that bind more than one WeForge repository are recorded in weforge-commons (`rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY`), a public repository; a feature that touches such a decision cites the record there or proposes one.

Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
`cargo test` from the repository root. On shared hosts, set
`CARGO_BUILD_JOBS=2` to limit build concurrency. On sessions with a
worktree quota, set `CARGO_TARGET_DIR` outside the worktree so Cargo's
build artifacts do not consume that quota.
Deliver Radicle patches to `main` of `rad:z4De6Hp2tRvKbzFq85uyybQucNnii`.

Repository text and commit messages describe the current work for a reader who
knows nothing of its history: state what is here and what it does. Commit
subjects are imperative sentences without a prefix; test names are sentences
in snake_case.

`crates/agent-launch`'s source is Gazette's launcher, copied whole, and its
manifest keeps Gazette's own lint table rather than the workspace's. Change it
only by copying Gazette's again.

## Branches

Kind: delivery. The canonical home is `rad:z4De6Hp2tRvKbzFq85uyybQucNnii` on
Radicle, as `seed.weforge.build` serves it. GitHub holds a read-only mirror of
`main` and the tags, which only the mirror writes.

A change lands by a patch to `main`, once the three Cargo checks above pass
and a model of another family than its author's has reviewed it.

Work is saved once it is on `main` there, or in an open patch there that says
when it lands. A change still in work is on its branch there, owned by an open
bead of the city's that says what lands it. Push before you end, hand off, or
restart. A branch that `main` lacks and that no such patch or bead owns is
stranded, and is discarded only on the Mayor's recorded decision.

Only a tool writes `patches/<id>`: Radicle makes it for a patch's head. There
are no submodules. weforge-commons ADR 0054
(`rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY`) records the rule.

## Sessions

WeForge's sessions start through the weforge city on Babbie: `gc session new
claude` in `~/cities/weforge`, or `gc session new <rig>/claude` for a session in
a rig's scope. The city gives a session the WeForge pack's skills and its scope
in the planning store; weforge-commons' CONTRIBUTING.md
(`rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY`) says how the work runs.
