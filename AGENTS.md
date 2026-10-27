# Project instructions

This repository is `docket`, the root of WeForge's nightly issue loop. It holds
the works: the `docket` binary, which triages `weforge`'s open issues, launches
workers to implement the routine ones as patches, keeps its ledger in the
Radicle repository `docket-ledger` and renders the morning briefing. The
[design](docs/superpowers/specs/2026-10-24-issue-follow-through-loop-design.md)
governs what it does. [docs/operations.md](docs/operations.md) covers running
the works: deploying it, reading its briefing, answering its escalations.

Decisions that bind more than one WeForge repository are recorded in weforge-ecosystem (`rad:z4AwmzGV2fgzyck7sCvy8cwNqeJpY`), a private repository; a change that touches such a decision cites the record there or proposes one.

Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
`cargo test` from the repository root, with `CARGO_BUILD_JOBS=2` and a
`CARGO_TARGET_DIR` outside the worktree.
Deliver Radicle patches to `main` of `rad:z4De6Hp2tRvKbzFq85uyybQucNnii`.

Repository text and commit messages describe the current work for a reader who
knows nothing of its history: state what is here and what it does. Commit
subjects are imperative sentences without a prefix; test names are sentences
in snake_case.

`crates/agent-launch`'s source is Gazette's launcher, copied whole, and its
manifest keeps Gazette's own lint table rather than the workspace's. Change it
only by copying Gazette's again.

## WeForge Method

This project works under WeForge Method. Before acting on a request, use the
`weforge:method` skill (`/weforge:method` in Claude Code, `$weforge:method` in
Codex) and follow what it gives you.
