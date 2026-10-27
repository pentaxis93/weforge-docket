# The issue loop: design

**Status:** approved 2026-10-24. Written from the design briefing of
2026-10-23 and the conversation that followed it, with an independent review
folded in. Supersedes the briefing's proposed constraints where this document
says so. The next step is an implementation plan.

**Working name:** "the issue loop". The agent's name, and so its repository
names, is an open choice (see [Open choices](#open-choices)).

## Intent

Filing an issue in a WeForge repository reliably leads to its resolution,
with nobody remembering it. The loop returns to every open issue on a clock
and gives each one a definite outcome. For a routine issue the outcome is the
whole life cycle: implemented, reviewed, merged, rolled out by the project's
delivery procedure, documented, and marked solved, with no human gate on the
path. Everything else gets clarified, routed, deferred with a revisit
condition, or escalated.

The loop is WeForge's first autonomous development work, and with it comes
the first **morning briefing**: a written report, one per morning, of what the
loop did and what it needs. The briefing is the operator's end of the loop's
inbox.

**Why.** The strategic direction favours work that raises how much WeForge can
absorb over work that adds features. Routine changes made routinely, without
asking anyone, is capacity. The demanding part is discernment: deciding which
issues are routine, and routing the rest well.

## Goals

- Every open issue in a served repository has a current triage record within
  one run of being filed or changed, unless it is labelled `sub-issue`, which
  marks a part worked from its home.
- A routine issue is resolved end to end by the loop, with the reasoning for
  the change laid out where repository history already keeps reasoning, so a
  wrong call can be reversed by one patch and learned from.
- The operator reads one briefing a morning, on a phone or in a terminal, and
  answers escalations whenever convenient. The loop never waits.
- Issue histories stay quiet. The loop writes to an issue only to change its
  state or to reach someone the briefing cannot reach.
- Deferred work is not reconsidered until its revisit condition changes.

## Non-goals

- Dependency updates. They are a separate loop that waits for CI and a merge
  gate. The issue loop treats any dependency change as outside the routine
  line.
- Custodial tidying, which progresses on its own.
- Extracting the shared Runtime in advance. The loop takes two pieces from
  Gazette and builds nothing generic.
- Building CI or a merge gate. Until they exist, the project's own checks and
  the review inside the ship path are the only checks. Once CI exists, the
  works is changed to use it before it merges; that change is a plan of its
  own, and nothing here prepares for it beyond keeping the merge in one place.

## Anti-goals

Things that would make this a failure even if it worked:

- Issue comments becoming a discussion surface again, as in WeForge v4, where
  they permanently polluted repository history.
- A routine change landing whose reasoning has to be reconstructed.
- The loop asking the operator about routine work, or re-raising the same
  escalation every morning.
- A silent night. A briefing that did not appear must mean the loop did not
  run, never that it had nothing to say.

## Constraints

Settled by the operator in the design conversation:

- **No human gate on routine work.** Implement, review, merge, roll out,
  document, solve. This replaces the briefing's "merge stays human" proposal
  and its placing of unattended merging after the merge gate. Merge gates for
  dependency updates are unaffected.
- **Protection sits behind the change.** A wrong routine call is found with
  its reasoning mapped out, the change documented, reversible by one patch,
  and recorded so both the operator and the loop learn from it.
- **Escalations reach the operator in the morning briefing**, which this loop
  produces. The briefing is a written report, readable equally at a terminal
  and on a phone, with an optional chat session beside it.
- **Writes to issues are rare and bounded.** One state-changing write per
  issue until someone else writes to it or the operator answers.
- **The loop never blocks** on the operator. It records what it needs and
  moves on.
- **Stay small.** Reuse what Gazette provides where it comes out cleanly;
  add nothing speculative.
- Execution details and records stay in repositories and coding-agent
  workflows, not in the strategy outline.

Facts about the ground the design stands on:

- Issues are Radicle collaborative objects. Every action on one, whether a
  comment, a label, an assignee or a state change, is a commit in its
  history. No write is lighter than another.
- Radicle has no merge gate. A merge is a delegate's fast-forward push. The
  loop needs a key that is a delegate on each repository it serves.
- `weforge` has three delegates with a threshold of one, so a single
  delegate's fast-forward push moves its canonical `main`.
- The registry admits public repositories only, so a repository reaches
  weforge.build only if it is public.
- About 66 issues are open across the WeForge repositories (2026-10-24):
  `weforge` 9, `weforge-weforge-ops` 19, `weforge-work` 16,
  `weforge-speckit-weforge` 9, `weforge-infra` 3, and two each in
  `weforge-commons`, `weforge-explorer`, `weforge-gazette`,
  `weforge-internal` and `weforge-method`. Nearly all were filed by this
  host's own key during agent sessions, most about a month ago. Their
  histories hold a median of one operation after creation.
- The ship skill already carries a patch to merge and delivery inside an agent
  session: reshape, review, project checks, fast-forward merge, delivery.
  Reviews count when they come from the running identity or a delegate.

## Approaches

Three were considered after dropping those that work against the intent.

1. **Skills and a thin runner.** A timer launches a coding-agent worker whose
   whole cycle is skills, with a ledger repository it commits to. Fastest to
   build. Its weakness is the v4 risk: the worker holds the Radicle tooling
   directly, so only a prompt stands between it and a chatty or repeated
   write.
2. **A full Rust works in Gazette's image.** A binary owns the cycle, a
   write-once ledger, typed hand-overs, launch with one repair and one
   relaunch, and record-derived resume, lifting the generic parts out of
   Gazette now. It puts judgment in code, where it does not belong, and it is
   the Runtime extraction the outline says should wait for a second
   consumer's design.
3. **A small Rust works around the writes, judgment in skills.** The binary
   owns only what must be enforced: the clock and lock, the ledger, the
   briefing, and a tool server that is a worker's only route to an issue or
   to the ledger. Qualification, implementation and the ship path are skills
   run by workers through the launch Gazette already has.

**Chosen: 3.** The v4 lesson is about writes. A write bound that lives in a
prompt is a hope; one that lives in the only tool that can write is a fact.
This is also the smallest Runtime consumer that can answer the outline's
open question about what belongs in the Runtime, without extracting anything
first. The operator chose it in conversation.

## The design

The ten questions of the briefing, answered in the order the briefing gave
them, each with its reason.

### 1. Comment discipline

The rule: **the loop writes to an issue only to change its state, or to reach
someone the briefing does not reach.** Everything else it produces lives in
its ledger.

Writes the loop may make, each at most once per issue until someone else
writes to the issue or the operator answers:

| Outcome | Write to the issue |
| --- | --- |
| Routine, completed | One closing write: a comment `Resolved by patch <P>, merged as <C>.` and the state `solved`. This is the convention the radicle skill already follows. |
| Route | Open the issue in the repository that owns the change, as the radicle skill describes, then close this one with a comment naming the new issue and the state `closed`. |
| Clarify, author is an outside identity | One comment asking the specific question. |
| Clarify, author is a WeForge identity | No write. The question goes in the briefing as an escalation, since the briefing reaches the operator and the issue does not reach anyone the briefing misses. |
| Defer | No write. The deferral, its reason and its revisit condition live in the ledger, which is public and linked from the briefing. |
| Escalate | No write. |
| Routine, failed | No write. The failure is recorded in the ledger and the issue is re-triaged as defer or escalate. |

Reasons. Every operation on an issue is permanent history, so the budget is
operations, not comments. A reader of the issue needs the outcome, which the
state and the patch give; the reasoning for a change lives in the patch
description and commit messages, where repository history already keeps it.
Nearly every open issue today was filed by a WeForge identity, so "ask the
author" would mostly be a comment addressed to the operator, who reads the
briefing instead.

Enforcement. Workers never run `rad issue`. The works' tool server exposes one
issue-writing tool, `resolve_issue`, and the works itself performs the route
and clarify writes from a worker's filed triage. Before any write the works
checks the ledger for a prior write to that issue and refuses unless the
issue's history shows an operation by another identity, or an operator answer,
since that write.

Workers hold the loop's key, because opening and revising a patch needs it,
and the harnesses run without permission prompts, as Gazette's do. So the
bound cannot rest on the tool server alone. Two guards the works installs
confine a worker to opening, revising and reviewing patches:

- Each worker's `PATH` begins with a `rad` shim that refuses the `issue` and
  `id` subcommands and `patch merge`, and passes everything else to the real
  command.
- Each worktree the works creates carries a pre-push hook, through the
  worktree's own hooks path, that allows pushes to the rad remote only when
  every destination is `refs/patches` or under `refs/heads/patches/`, which
  is how the radicle skill opens and revises a patch, and refuses any push
  to another branch, in particular the target branch.

The plugin skills a worker follows do name issue writes and the merge push,
in the radicle skill's merge section and in reshape's handling of deferred
work; the guards turn those into refusals the worker reports, and the
worker's prompt says so. Follow-up work a worker would have filed as a new
issue goes through `record_outcome` as a follow-up, and the works opens that
issue once. Opening a new issue is the convention every open issue today came
from; it is not a write to an existing issue's history.

Merging is the works' own act, never a worker's. See question 7. After the
closing write the works records the issue's new history head in the triage
record, so its own write never counts as a change to the issue.

### 2. Its own state: the ledger

The loop's state is a Radicle repository, **the loop's ledger**, with the
loop's key as a delegate. This is the first per-agent ledger. Files are the
source of truth, with a derived index page, as the Vane notes lean.

```
ledger/
  index.md                       current state: served repositories, open
                                 escalations, deferred issues, last run
  briefings/<date>.md            one morning briefing per run
  runs/<date>.json               run journal: stages, counts, failures,
                                 measurements
  issues/<rid>/<issue>.json      the issue's triage record: outcome, evidence,
                                 the issue history it was judged against,
                                 prior outcomes, writes made
  escalations/<id>.md            what needs deciding and why, with options;
                                 answers are appended under it
  corrections/<date>-<n>.md      a wrong call and what it teaches
```

How it stays out of repository history: the ledger is its own repository. The
served repositories receive only the writes in the table above and the
patches themselves. Workers get a checkout of the ledger read-only; writes to
it go through the tool server and the works commits them, signed by the
loop's key, at the end of each stage.

Resume. A run writes each stage's result to the run journal as it completes.
A restarted run reads the journal and continues at the first incomplete
stage; an implementation that was mid-flight is inspected by its patch and
worktree state, as the ship skill already does on resume, before it is
continued or abandoned.

Visibility: public, like Vane's ledger. Escalations concern WeForge's own
repositories. The ledger carries no secrets and no private correspondence.

### 3. Triage outcomes

The set is **routine, clarify, route, defer, escalate**. "Implement within
scope" became "routine" because the operator's requirement is the whole life
cycle, not a patch. "Request a decision" became "escalate".

Evidence for each, filed by the triage worker through `file_triage`:

- **Routine.** The issue meets the routine line (question 6) in full, the
  worker can state acceptance before implementing, and the issue's text agrees
  with the repository as it stands.
- **Clarify.** The issue cannot be acted on without an answer the repository
  does not hold: what is wanted, or which of two readings. The record names
  the question.
- **Route.** The change belongs to another repository, or to a loop that
  owns the class of change, such as dependency updates. The record names the
  destination.
- **Defer.** The issue is sound but cannot proceed now: it waits on another
  issue, a release, a migration, or a design that is not settled. The record
  names the reason and a typed revisit condition.
- **Escalate.** The issue meets one or more significance criteria, or the
  worker's reading of it is contested by the repository's own documents, or
  the issue proposes something the project's instructions do not cover, or a
  routine attempt on it failed (question 7). The record names what must be
  decided and the options the worker sees. Anything that needs the
  operator's word to proceed is an escalation, never a deferral, so that it
  stands in the briefing until answered.

A triage is invalidated when the issue's history gains an operation by
another identity, when its deferral condition is met, or when an operator
answer names it. Only then is it triaged again.

### 4. Not reconsidering unchanged work

A deferral records a reason in prose and a **revisit condition** chosen from
a small typed set the works can check without judgment:

- `after <date>`
- `issue-solved <rid> <issue>`
- `patch-merged <rid> <patch>`
- `release-at-least <rid> <version>`
- `path-changed <rid> <path>` since a recorded commit

Every condition is a fact about the repositories. Waiting on the operator is
never a deferral condition; that is an escalation (question 5), because a
deferral is silent in the briefing and an escalation stands in it.

The reconcile stage evaluates each open deferral's condition from the
repositories' state. An unmet condition means the issue is not read, not
triaged and not mentioned in the briefing, beyond a count. A met condition
invalidates the triage, and the issue is triaged afresh with the deferral's
record as context. An operator answer naming a deferred issue lifts the
deferral the same way. A deferral older than a bound (builder's choice,
around ninety days) with an `after` condition is listed once in the briefing
as standing, so an indefinite deferral is visible without being re-raised.

Reason: the condition is checked, not the issue, so unchanged deferred work
costs nothing per run and cannot drift back into triage through a worker's
changing mood.

### 5. Escalations and the morning briefing

An escalation is a file in the ledger: the issue, what must be decided, the
options the worker saw, and the evidence. It gets a short identifier the
operator can name in an answer.

**The morning briefing** is rendered by the works from the ledger at the end
of every run, committed to `briefings/<date>.md`, and linked from the
ledger's index. It reports, in a fixed order:

1. Routine changes completed since the last briefing, each with its issue,
   its patch and the merged commit, and whether delivery was verified.
2. Escalations: new this run first, standing ones after, each with its
   identifier and the decision needed. A standing escalation appears
   unchanged until answered or withdrawn; the loop writes nothing new for it.
3. Deferrals whose condition came due and what happened to them.
4. Work the loop could not finish: failed checks, a refused push, an
   unverified delivery, a worker that died.
5. The audit sample: a fixed share of routine completions, chosen at random,
   listed for a glance (question 6).
6. One line of measurements (question 10).

A quiet night produces a short briefing with the counts and the standing
items. The briefing holds no state of its own; it is a view over the ledger
and can be rendered again.

**Reading it.** The ledger is a public repository, so the briefing is a page
on weforge.build like any repository file, readable on a phone, and a file in
a checkout, readable in a terminal.

**Answering.** An answer is a file appended under the escalation in the
ledger, written by the operator's chat session: a Claude Code or Codex
session with the ledger checked out, which reads the briefing, discusses, and
commits the answer signed by the operator's key. The ledger therefore has two
delegates, the loop's key and the operator's, with a threshold of one. The
reconcile stage reads new answers, applies them (an answer makes an issue
routine, deferred, routed, or closes it with the reason given), and marks the
escalation answered. Late, duplicate and batched answers are harmless: an
answer to an escalation already answered is recorded and ignored; an answer
naming an unknown identifier is listed in the next briefing.

The phone path for answering is the open part. Reading on a phone and
answering at the terminal later is acceptable for the first version, since
lateness costs nothing by design. See the open choices.

### 6. Autonomy limits: the routine line

An issue is routine when **resolving it has none of the significance
properties and is reversible by one patch.** Following Harmel-Law's criteria
for architecturally significant decisions, inverted for an actor that has
nobody to seek advice from inside its cycle, the change must:

- add, remove or upgrade no dependency;
- change no interface a consumer relies on: the contracts, a command's
  grammar, a file format, a protocol, a public API;
- move no structure: no new crate, service, or module boundary;
- alter no cross-functional characteristic: security, key handling,
  availability, performance budgets, data retention;
- introduce no new construction technique: no new build step, check,
  release procedure or pipeline;
- stay within one repository and its documented conventions;
- be undoable by one revert patch, including its delivery.

Anything meeting one criterion escalates. The size of the change and who
filed the issue are not criteria; an accidental significant change is as
significant as a deliberate one.

Two checks sit outside the worker's judgment, following Nassery's point that
an actor's own confidence never catches the class it is confidently wrong
about:

- **Static routing on the change.** The works holds, per repository, a list
  of paths whose change always escalates: the contracts directory, every
  manifest and lock file in full, since any change to them is a dependency or
  construction change and whole files match deterministically, release and
  delivery procedures, build and check code, identity and key material, the
  repository's own instructions and harness configuration, and the delivery
  configuration.
  After the implementation worker has a patch and before anything merges, the
  works diffs the patch against the target and refuses the merge on a hit,
  leaving the patch open and filing an escalation that names it. A change
  larger than a bound (builder's choice, around four hundred changed lines)
  is treated the same way.
- **A blind audit.** A fixed share of routine completions is listed in the
  briefing for the operator's glance regardless of how clean the run was.
  While the loop serves one repository and completes a handful of issues,
  the share is every completion, since a sample of one in five could pick
  nothing in the whole trial; it drops to one in five once volume across
  repositories makes a sample meaningful. A disagreement becomes a
  correction.

**Corrections.** When the operator finds a wrong routine call, by audit or by
chance, the chat session records it in `corrections/` with the issue, the
change, what was wrong and what the criterion should have caught. The triage
worker reads the corrections file in every run. A correction that recurs is a
change to the routine line or the path list, made as a patch to the works.

### 7. Implementation path

A routine issue passes through two worker launches and the works' own merge.
The static routing check sits between them and again before the merge, so it
can refuse a merge rather than undo one.

1. **The implementation worker.** Launched in a fresh worktree of the
   repository with the issue's text, the triage record, the corrections
   file and the repository's own instructions. It follows the repository's
   practices and the weforge plugin's skills: it implements the change with
   its documentation in the same patch and opens the patch with
   `Resolves issue <ID>.` in its description. The patch description carries
   the reasoning: what the issue asked, why the change is routine under the
   line, what changed and why that way, and how to reverse it. Commit
   messages describe the work for a reader who knows nothing of its history,
   as the repositories already require. The worker stops at the open patch.
2. **The static routing check** (question 6) on the patch head against the
   target. A hit leaves the patch open and files an escalation naming it.
3. **The ship worker.** A second launch, on a different model family from
   the implementer, as Gazette's reflective role differs from its writers.
   It runs the ship skill with the endpoint "reviewed, not merged": reshape,
   then review by the repository's review practice, recording an accepting
   or rejecting review on the patch. Where the repository names no review
   practice, as `weforge` does not today, the ship worker reviews the change
   itself against the issue, the routine line and the repository's
   instructions and checks, and records that review. The review counts
   because the loop's key is a delegate. On a rejecting review the works
   relaunches the implementation worker once, in the same worktree, with the
   review as its brief; the repaired revision goes through step 2 and a
   fresh ship launch. A second rejection leaves the patch open and
   escalates the issue, naming the patch and the review.
4. **The works merges.** On the revision the review accepted, the works
   re-runs the static routing check, runs the project's documented checks on
   that head, fast-forwards the target branch to it with a push signed by the
   loop's key, and reads the forge back: the patch recorded as merged and
   the target at the patch head. A target that moved meanwhile sends the
   patch back to step 3 for a rebase and a fresh review, once per run; a
   second move leaves the patch open for the next run.
5. **Delivery**, where the project names a delivery procedure: a third
   launch runs the ship skill from the merged commit at its delivery step,
   and the works verifies the delivered identity at the target. For
   `weforge` there is none in the first version.
6. **`resolve_issue`**, the single closing write, only after the works has
   verified the merge and any delivery itself.

Reason for the shape: a check that can refuse must run in the process that
merges, so the works merges. Fresh eyes on the review cost one launch and
give the audit something other than the implementer's own account. Two
launches rather than one also give resume a clean seam: a restarted run finds
an open patch and continues from the step its state shows.

Where a project names no delivery procedure, the run ends at the merge and
the briefing says "merged, no delivery procedure". For `weforge` itself,
delivery is a command release, which is a construction step and never
routine; routine changes there land on `main` and reach users with the next
release, as the repository's instructions say.

The patch and the issue are linked by the patch description's `Resolves`
line and the closing write's patch reference, both of which the radicle skill
already specifies. The ledger record links both. No other comment is made.

A worker that dies gets one relaunch, as in Gazette. A patch whose checks
fail twice is left open, the issue is escalated with the patch and the
failure named, and the briefing lists it under unfinished work.

**Run time.** A run has two bounds, both the builder's to set within these
ranges. A soft deadline, around five hours after the timer hour, after which
the works launches nothing new. A per-worker timeout, around forty-five
minutes, after which the works stops that worker. Stopping is a termination
with a grace period, as `agent-launch` already does, followed by removal of
stale Git lock files in the worktree; the patch and worktree are inspected
and continued by the next run, as the ship skill already does on resume.
Stopped work is listed under unfinished. A timer firing while a run holds
the lock does nothing, as Gazette's does. The next run is a new dated run;
one that reached its soft deadline with work outstanding counts in the
measurements as a run that did not complete every stage.

### 8. Scope and cadence

**First repository: `weforge`** (`rad:zyT4ocmuv2yx1aT2B9CQVwtVoFzr`). Its nine
open issues are small, concrete and agent-filed, its conventions are
documented, and its checks are a single documented sequence. Next:
`weforge-gazette`, `weforge-infra`, `weforge-explorer`, `weforge-commons`,
`weforge-method`, `weforge-internal`. `weforge-weforge-ops` is excluded
because that host arrangement is temporary and work on it is kept minimal.
`weforge-work` and `weforge-speckit-weforge` are earlier-era repositories;
whether their issues are still wanted is itself an escalation, raised once
when those repositories are added. Repositories outside WeForge are out of
scope.

**Cadence: one run per night**, started by a timer at a fixed UTC hour chosen
so the briefing is ready by the operator's morning. The run follows the
**fixed cycle**: every run touches every stage in order, and judgment decides
depth and breadth within a stage, under caps.

1. **Sync.** Fetch each served repository and the ledger. Read open issues and
   their histories. Read operator answers and corrections since the last run.
2. **Reconcile.** Apply answers. Invalidate triages whose issue changed.
   Evaluate deferral conditions. Confirm issues solved by others.
3. **Triage.** One triage worker per repository with invalidated or new
   issues, filing a record per issue through `file_triage`. The works makes
   the route and clarify writes from the records.
4. **Execute.** For routine issues, oldest first, up to a cap per run (three
   to begin with): implementation worker, static routing check, ship worker,
   the works' merge and verification, delivery where named, closing write.
5. **Brief.** Render the briefing, update the index, commit and push the
   ledger. Exit.

Start damped: small caps, one repository, the audit share high. Raise them
from evidence in the measurements.

### 9. Identity

The loop has **its own Radicle key and node**, in the arrangement Gazette
uses: a container with its own `RAD_HOME`, the key held locally for signing
and escrowed for recovery as the Guest work decides. The key is a **delegate
on every served repository** and on the ledger. Adding it is an identity
revision needing a delegate majority on each repository, performed from a
host that holds a delegate key. Commits and merges are signed by the same key,
so a reader can tell the loop's work from anyone else's in every history it
touches.

Reason: merging is a delegate push, so a non-delegate loop cannot resolve
anything. Using the operator's host key instead would make the loop's work
indistinguishable from the operator's own, which defeats the audit and the
corrections.

### 10. Measuring capacity

The run journal records, per run and per repository:

- time from an issue's filing to its first triage, and the share triaged
  within one run;
- time from filing to solved for routine issues;
- open issues older than a threshold (fourteen days) without a current
  triage, which should go to zero and stay there;
- open escalations and their age, and the time from escalation to answer;
- routine completions, audit disagreements and corrections, giving a wrong-
  call rate;
- runs that did not complete every stage.

The briefing prints one line of these each morning. The loop has raised
capacity when the stale count stays at zero, routine issues close within days
of filing, and the wrong-call rate is low enough that the audit share can be
lowered. The observatory can take these records later.

## The works

What the binary owns, and only that:

- **Clock and lock.** One run per invocation, one at a time, resume from the
  run journal.
- **Ledger store.** Files under the ledger checkout, written atomically,
  committed and pushed by the works.
- **Tool server.** A stdio MCP server the works serves to each worker, with
  tools generated from Rust types with validation, each answering at once with
  what it filed or every problem it found: `file_triage`, `file_escalation`,
  `record_outcome` for an implementation worker's report, and `resolve_issue`,
  the only tool that writes to an issue, with the write bound inside it.
  Route and clarify writes are made by the works from filed triages.
- **Launch.** `agent-launch` from Gazette, with the claude and codex bindings
  copied, not shared, until a second consumer makes a crate worth having.
  Each worker's `PATH` starts with the works' `rad` shim (question 1).
- **Static routing.** The per-repository path list and the size bound,
  applied to a patch before the ship launch and again before the merge.
- **Merge.** The fast-forward push of an accepted, checked revision, signed
  by the loop's key, and the read-back that confirms it (question 7). No
  worker merges.
- **Briefing renderer.** Markdown from the ledger.
- **Configuration.** Served repositories, caps, audit share, timer hour,
  paths, harness and model bindings, in a `format_version`'d file.

**Models.** The works names no model anywhere in its code or its role
definitions. It follows WeForge Method's ADR 0007, capability tiers separate
work from models: a `format_version`'d capability catalog, `agent-types.toml`
in the root repository, names tiers in the loop's own vocabulary and binds
each to a harness, a model and an effort; roles name tiers. A model change
edits only the catalog. An unknown tier or a missing catalog is reported,
never substituted. The loop keeps its own catalog rather than borrowing
Superpowers' `cheap`, `standard` and `most_capable`, as the ADR directs for
consumers with their own vocabulary and as Gazette does.

The first version's catalog has two tiers:

- `trusted`: the level trusted to change repositories unattended, at high
  effort. The Opus level today.
- `second_opinion`: the same level on a different model family, at high
  effort, so a review is fresh eyes and not a cheaper pair.

Roles: triage and implementation run on `trusted`, because discernment is
the hardest judgment in the loop and because implemented changes land with
no gate; the ship worker runs on `second_opinion`. No role runs at a lower
level in the first version. Cost is bounded by the execution cap and the
nightly cadence, not by model choice. A launch checks that the harness
served the model the tier requested, as WeForge Method's worker launch specs
require, and a mismatch fails the task rather than running it on whatever
was served. Lowering a role's level later is a catalog edit made from the
measurements, not a default.

Taken from Gazette as they are: `crates/agent-launch`, the MCP protocol loop
and the schema generation from Rust types. Everything else is written for
this loop, deliberately without generalising.

**Repositories.** Two, named after the loop. The root, `docket`, holds the
works: the binary and its configuration examples. It is the root because the
other serves it: `docket-ledger`, created by the works on first run, is the
loop's memory, its channel to the operator and its audit trail. Skills the workers need come from the weforge plugin and from a
`skills/` directory in the root repository compiled into the binary, as Gazette
does; a separate craft repository waits until there is a reason.

**Where it runs.** Beside Gazette, as a container of the same kind, on the
host the operator names.

## Smallest credible first version

Serves `weforge` only. Runs nightly. Does the full fixed cycle. Triage is
uncapped: the one triage worker per repository files a record for every new
or invalidated issue, so all nine have an outcome after the first night.
Execution is capped at three per run. Produces the briefing in the ledger,
readable on weforge.build. Answers are files committed by a terminal chat
session. Static routing uses this repository's path list: `contracts/`,
every `Cargo.toml` and `Cargo.lock`, the toolchain file `rust-toolchain.toml`,
the build configuration under `.cargo/`, every build script `build.rs`,
`docs/release.md`, every `AGENTS.md` and `CLAUDE.md` at any depth,
`CONTRIBUTING.md`, `xtask/` and `.claude/`. Audit share: every completion.
It is credible when it has run for two weeks, the nine issues each have an
outcome, at least one routine issue was resolved end to end with no
hand on it, and the briefing has been read on a phone.

## Open choices

Choices the design leaves open, each with a default and the reason for it.
They are settled by engineering reason like everything else here, by whoever
plans or builds, and none waits on anyone's authority. Most important first.

1. **The loop's name**, which names its key alias and its two repositories,
   so it is chosen before the first run. Default: a functional engineering
   name, as WeForge prefers for infrastructure. The loop is named `docket`:
   the docket of issues it follows.
2. **The loop's key as a delegate** on `weforge` and on the ledger, and on
   each repository as it is added, keeping the threshold of one. Reason:
   merging is a delegate push. Each addition is an identity revision signed
   by a delegate majority, performed from a host that holds a delegate key.
3. **Where it runs.** Default: beside Gazette on its current host, with the
   same container, timer and key-custody arrangement.
4. **Answering from a phone.** Default: terminal only in the first version.
   Reason: the design tolerates late answers, so reading on a phone and
   answering at a terminal later costs nothing.
5. **Ledger visibility.** Default: public. Reason: the registry admits public
   repositories only, so a private ledger never reaches weforge.build, and
   the ledger carries no secrets.
6. **Repository order** after `weforge`. Default: as in question 8, with the
   earlier-era repositories last and one repository-level escalation each
   before their issues are triaged.

## Left to the builder

- The exact JSON shapes of triage records, escalations, answers and the run
  journal, given the fields named above and `format_version` on each.
- The triage worker's prompt and skills, given the routine line, the
  corrections file and the outcome definitions.
- The implementation worker's prompt, given that it uses the repository's
  instructions and the weforge plugin's skills and must put the reasoning in
  the patch description.
- The timer hour, the run deadline, the caps' exact values, the size bound
  and the deferral age bound, within the ranges given.
- The `rad` shim's and the pre-push hook's exact refusals beyond those named,
  how a refusal is reported back to the worker, and how the hook is installed
  per worktree.
- Keeping the ledger's two delegates from diverging: fetch and rebase before
  every push by the works.
- Container, timer and key-custody arrangement, following Gazette's.
- How `resolve_issue` and the works detect "an operation by another
  identity since the loop's last write" from the issue's history.
- Test doubles for the Radicle node, the harnesses and the forge, following
  `gazette-fakes`.

## Sources read for this design

From the reference library, each section read in full at the member cited;
archives verified against their cards.

- *Facilitating Software Architecture*, Andrew Harmel-Law, 9781098151867,
  `facilitatingsoftwarearchitecture.epub` (sha256 `17614a485de9375f`):
  `OEBPS/ch02.html#ch02_architecturally_significant_decisions_1728359992982658`
  "Architecturally Significant Decisions" and `#id35` "What Makes an
  Architectural Decision Significant?"; `OEBPS/ch04.html#ch04_the_architecture_advice_process_one_rule_two_adv_1728363027178156`;
  `OEBPS/ch07.html#ch07_teams_are_not_obligated_to_decide_1728359588780258`.
  Source of the five significance criteria and the point that a pipeline
  check can make an accidental decision non-significant.
- *The Software Architect Elevator*, Gregor Hohpe, 978-1-492-07754-1,
  `softwarearchitectelevator.epub` (sha256 `5033c5d7aa5d74b4`):
  `OEBPS/ch27.html#ControlIsAnIllusion` whole chapter;
  `OEBPS/ch13.html#idm46778098395128` "Automation Is Not a One-Way Street".
  Source for feedback over approval and the outer loop that watches the
  inner one.
- *AI Model Evaluation*, Leemay Nassery, 9781633435674 (MEAP v5),
  `AI_Model_Evaluation_v5_MEAP.epub` (sha256 `81be735750443d43`):
  `OEBPS/Text/chapter-10.html#p212` through `#p265`, "Escalation,
  abstention, and tiered judging". Source for static routing on the input's
  properties and the blind audit of confident verdicts.
- *Agentic AI for DevOps Engineers*, Trevoir Williams, 978-1-80808-357-0,
  `agenticaifordevopsengineers.epub` (sha256 `eb34fc17313f40ac`):
  `EPUB/Chapter_5.xhtml#h2_126`, `#h1_132`, `#h2_133`;
  `EPUB/Chapter_8.xhtml#h1_188`. Read as the convention this design departs
  from: the author keeps merge behind approval, and promotes autonomy on
  measured acceptance and override rates, which informs question 10.
- *"Looks Good to Me"*, Adrienne Braganza, 9781633438125,
  `Looks_Good_to_Me.epub` (sha256 `29e3cec787c4ce39`):
  `OEBPS/Text/chapter-3.html#sigil_toc_id_48` "What's our approval policy?".
  Read as convention; describes no zero-approval policy.

Other inputs: the Vane brainstorm notes
(`vane/docs/superpowers/specs/2026-10-18-vane-brainstorm.md`), Gazette's
runtime (`weforge-gazette`, surveyed 2026-10-24), the weforge plugin's
radicle and ship skills, the open-issue inventory above, and the strategy
outline's issue-loop proposal.
