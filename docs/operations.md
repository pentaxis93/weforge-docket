# Operating docket

**Docket is given up. Do not deploy or run it.** The [README](../README.md) says
why, and where its work is done. This guide is kept for reading the code: it
describes how the program was built to be deployed and operated.

`docket` is the nightly issue loop's binary. Once a night it reads the open
issues of the repositories it serves, sets aside sub-issues, judges the rest as
routine, clarify, route, defer or escalate, carries the routine ones through
implementation, review and merge, and writes a morning briefing. This guide is
for the operator who deploys it, reads its briefing, answers its escalations and
corrects its mistakes. [The design](superpowers/specs/2026-10-24-issue-follow-through-loop-design.md)
explains why the loop works as it does.

An issue labelled `sub-issue` is part of a change homed in another repository
and worked from that home. The loop skips it, neither triaging nor implementing
it, and lists it by ID in the Sync notes of `runs/<date>.json` in the ledger:
`<name>: sub-issues <id> <id>…`, or `<name>: no sub-issues` when there are none.
It stays in the open issue list; an existing record is kept and another
identity's operations invalidate its judgment as usual. Removing the label
returns it to the loop at the next run: a new issue gets a record, and an
existing one awaits fresh triage when its prior judgment was invalidated.

The operator has three jobs, each described below:

- deploy the works and its timer ([Deploying](#deploying));
- read each morning's briefing and answer what it asks
  ([Reading the briefing](#reading-the-briefing),
  [Answering an escalation](#answering-an-escalation));
- record a routine call that was wrong
  ([Recording a correction](#recording-a-correction)).

## Prerequisites

The host needs:

- `rad` and its matching `git-remote-rad`, with a Radicle home for the loop (its
  own key and node), so that the loop's commits and merges are signed by an
  identity that is plainly the loop's;
- `git`;
- `claude` and `codex`, both logged in as the account that runs the works. The
  logins are files under that account's `HOME`; the works needs no API key in
  its environment;
- an ssh-agent holding the loop's key. The works signs the ledger's commits
  through it;
- a readable checkout of weforge-method at `harnesses.method_checkout`.
  Use a checkout with the pack layout introduced in `bafbc8c9`. The ship
  prompt requires `skills/ship/SKILL.md`, `skills/radicle/SKILL.md` and
  `skills/reshape/SKILL.md` there;
- whatever programs the served repositories' `checks` run, such as `cargo`.

The CLI parsers and test fakes follow Radicle 1.10.3, the tested release.
For other releases, the loop needs the same commands, options and output
formats. The [first live run](#first-live-run) checks the behavior of the
installed tools. If their output changes, update the parsers and fakes together.

The loop's key must be a delegate of each served repository, because a merge is
a delegate's fast-forward push to the target branch. Adding it is an identity
revision that needs a delegate majority, made from a host that holds a delegate
key:

```
rad id update --repo <rid> --delegate <the loop's did:key>
```

The ledger needs two delegates, the loop's key and the operator's. The works
founds the ledger on its first run and adds `ledger.operator_did` to it; the
operator does nothing for the ledger beyond naming their own key in the
configuration.

## Deploying

The works is one invocation, `docket run --config <file>`, started once a night
by a timer at `run.timer_hour_utc`. It runs as its own account with its own
`RAD_HOME`, a node service beside it and the key escrowed for recovery, in the
arrangement weforge-infra describes for the Gazette guest (`docs/operations.md`
there, "Gazette's day"). Docket is a second tenant of that arrangement, not a
different one.

Three invariants of the deployment protect the loop's boundaries.

**The real `rad` lives outside every PATH that a login or interactive shell
profile adds.** Workers hold the loop's key, so the works puts a `rad` shim at
the front of each worker's `PATH`, and the shim refuses issue and identity
writes. A worker's command shell reads the shell profile, though, and a profile
that adds the real `rad`'s directory in front of the shim would hand the worker
the unguarded command. So before each launch the works runs the worker's shell
as `-lc` and `-ic` with `command -v rad` and refuses the launch unless both
name the shim. Install the real `rad` somewhere no profile and no default
`PATH` reaches, such as `/opt/radicle/bin/rad`, and point `harnesses.rad_bin`
at it; a `/usr/local/bin/rad` fails the check on most hosts. A refused launch
comes to no result, with a reason naming the shell and the `rad` it found.
Triage is the first launch each night, so a misconfigured profile shows there
first: a refused triage launch is listed under unfinished work in the
briefing's section 4, and its issues stay untriaged until the profile is fixed.
A refused implementation or ship launch leaves its issue at the step it had
reached and is listed in section 4 with the issue, each night until the profile
is fixed; nothing is escalated for it. The same holds for the other faults of
the works' environment: a harness that served another model than the tier asks
for, and one that crashed twice before it started its tool server, as a harness
whose login has lapsed does. A worker's own `failed` or `not_routine` result,
and a worker that crashed twice after its tool server started, escalate the
issue as before. A crashed worker is relaunched once, but never after the soft
deadline.

**The service gives the works a minimal environment.** The launcher passes the
works' whole environment to each worker, with only `PATH` replaced, so every
variable the works holds reaches every worker. Give the service exactly this:

- `HOME`, the account's home, where `claude`, `codex`, `git` and `rad` find
  their logins and configuration;
- `SHELL`, the shell the harnesses' command tools run commands in, as an
  absolute path. The profile check asks the shell `SHELL` names, and falls back
  to `/bin/sh` when it is unset; a check made in a shell the workers do not use
  proves nothing about the shell they do. Set it to the account's login shell,
  and set the same value in the service unit so the check and the harnesses
  agree;
- `PATH`, holding `git`, `sh`, `claude`, `codex`, `git-remote-rad` and the
  programs the repositories' checks run, and not the real `rad`'s directory.
  Radicle installs `git-remote-rad` beside `rad`, so the directory that holds
  one holds the other: link `git-remote-rad` into a directory on the service
  `PATH` that holds no `rad`, such as
  `ln -s /opt/radicle/bin/git-remote-rad /usr/local/libexec/docket/git-remote-rad`
  with `/usr/local/libexec/docket` on `PATH`, and leave `/opt/radicle/bin` off
  it;
- `TERM`, if the harnesses want one (it is passed through when set).

Name the agent socket in `identity.ssh_auth_sock`, not in the environment: the
works hands it to the processes that sign and to each worker itself. The works
sets `RAD_HOME` from `identity.rad_home`. Anything else in the environment, an
API token above all, would reach every worker. systemd adds variables of its
own to every service: `USER` and `LOGNAME`, which hold the account's name,
and `INVOCATION_ID`, `SYSTEMD_EXEC_PID` and `JOURNAL_STREAM`, which name the
service's invocation, its process and its log stream. They carry nothing
secret and are the only variables beyond the list that the service environment
holds. Each run records the names of the variables it holds, never their
values, in its journal's `environment` list, and the briefing's section 6 repeats
them.

**Checks and calls are bounded in time.** A project check that runs past its
limit is stopped together with everything it started: the works signals the
check's whole process group, so no build it spawned keeps running in the
worktree. Each `rad` and `git` call the works makes is bounded the same way:
ten minutes for one that reaches the network (a sync, fetch, push or clone) and
two minutes for any other. A call still running at its limit is killed with
everything it started, and fails with an error naming the command.

**The service unit bounds the whole run.** A run is meant to end a few hours
after the timer fires, at the soft deadline plus the last worker's timeout. Give
the unit a limit well below a day, so a run that hangs is stopped before the
next night's firing: `RuntimeMaxSec=12h` on a `Type=exec` or `Type=simple`
unit. systemd ignores `RuntimeMaxSec=` on a `Type=oneshot` unit, whose limit is
`TimeoutStartSec=12h`. Either way systemd ends the run with SIGTERM, the run
stops between steps, and the next firing resumes the day. A firing that finds
the lock held by a run that began more than twenty hours ago exits 1 and names
the lock and its age, so a hung run is not mistaken for a run in progress.

## The configuration

`config/docket.example.toml` is the template. The file is TOML with
`format_version = 1`; unknown tables and keys are refused at load, and so is
every relative path where an absolute one is required.

| Table | Keys | Meaning |
| --- | --- | --- |
| `identity` | `rad_home`, `did`, `alias`, `ssh_auth_sock` | The loop's Radicle home, public key and alias, and the socket of the ssh-agent holding its key. |
| `work` | `path` | The work area ([Where things live](#where-things-live)). |
| `ledger` | `name`, `operator_did`, `rid` | The ledger repository's name, the operator's key and, once known, the ledger's RID. |
| `run` | `timer_hour_utc`, `deadline_hours`, `worker_timeout_minutes`, `execution_cap`, `audit_one_in`, `size_bound`, `deferral_age_days` | The night's limits, below. |
| `harnesses` | `rad_bin`, `method_checkout` | The real `rad` and the weforge-method checkout. |
| `repositories` | `name`, `rid`, `target`, `escalate_paths`, `checks`, `check_env`, `delivery` | One entry per served repository. |

Leave `ledger.rid` out for the first run, which founds the ledger. Then copy
the RID that `docket inspect` prints into the file: with no `rid` and no ledger
checkout the works founds a second ledger, and with the `rid` it clones the
first one back.

The `run` limits:

- `timer_hour_utc` is the hour the timer fires, and the date a run is for is
  the UTC day it starts on.
- `deadline_hours` after that hour is the soft deadline. After it the works
  launches no worker, records the launches it skipped as unfinished and goes on
  to the briefing. A reviewed and checked patch waiting at its merge still
  merges, and a merged change still gets its closing write, since neither
  launches anything.
- `worker_timeout_minutes` ends one worker, and bounds the project's checks as
  a whole. A stopped worker's patch and worktree are inspected and continued by
  the next run.
- `execution_cap` is how many routine issues one run carries through
  implementation. Triage is not capped.
- `audit_one_in` lists one completion in this many in the briefing's audit
  sample; `1` lists every completion.
- `size_bound` is the number of changed lines above which a patch is escalated
  instead of merged.
- `deferral_age_days` is how old a date-conditioned deferral may grow before
  the briefing lists it once as standing.

Each repository entry sets what the works enforces for that repository:

- `escalate_paths` lists the paths whose change is never routine. A pattern
  ending in `/` names every path under that directory at the repository root;
  a pattern starting `**/` names a file by name at any depth; any other pattern
  names exactly that path. `*` means nothing elsewhere, so a pattern with any
  other `*`, or a `**/` pattern ending in `/`, would match nothing and is
  refused at load. The works diffs each patch against its merge base
  with the target and escalates a patch that touches a listed path, whatever
  the patch's reviewer thought.
- `checks` are commands, each an argument vector, run in order on the reviewed
  head before the merge, in a worktree, with an environment of `check_env`,
  `PATH` and `HOME` only. The first failure stops the rest. At least one is
  required.
- `delivery` is `"none"`, the only value this version accepts: a merged change
  is done, and the briefing says "merged, no delivery procedure".

The loop uses the project's own `checks` and the ship worker's review as its
only checks before it merges.

The model each role runs on is not in the configuration. It is bound in
`agent-types.toml` and compiled into the binary, so a model change is a new
build.

## Commands

`run`, `brief` and `inspect` take `--config <file>`; `tools` takes
`--session <dir>`.

`docket run [--date YYYY-MM-DD]` runs or resumes a night's cycle: sync,
reconcile, triage, execute, brief. It writes each stage to the day's journal as
it finishes, so a run that is interrupted, or that hits SIGTERM or SIGINT, is
resumed by running the same day again. The date defaults to today in UTC. A
run for a past date is already past its deadline and launches nothing; it still
completes the stages that need no worker, and the briefing.
A firing that finds another run holding the work area's lock prints that and
does nothing, unless that run began more than twenty hours ago: then it exits 1
with a message naming the lock and how long it has been held. A day that is already complete is not rendered again; running it
repeats only the network steps, which is how a briefing that never reached the
network gets there.

| Exit code | Meaning |
| --- | --- |
| 0 | Every stage finished and nothing is unfinished, or another run holds the lock. |
| 1 | Every stage finished, with work or launches left unfinished. The briefing says which. Also a firing that finds the lock held by a run that began more than twenty hours ago. |
| 2 | The command failed: an unreadable or invalid configuration, an `identity.did` that is not the DID `rad self --did` prints under `identity.rad_home`, a stage that failed after it was recorded, a signal, or a usage error. The message is on standard error. |
| 3 | The briefing was written and committed but could not be put on the network. Standard error names the step: the fetch, the push, the announcement, or a conflict with a newer push. |

After exit 3, fix what standard error names and run the day again. A conflict
means the works' commits and a newer push changed the same file; reconcile that
file in the ledger checkout, then rerun. The works never force-pushes.

`docket brief --date YYYY-MM-DD` prints that day's committed briefing, byte for
byte. When the ledger holds no briefing for the day it renders one from the
day's run records and writes nothing. It exits 0, or 2 when the ledger has
neither.

`docket inspect` prints the configuration and work paths, the ledger's RID,
the last run's date and whether it completed, and whether a run holds the lock.
It reads only. It exits 0, or 2 when the configuration or ledger cannot be
read.

`docket tools --session <dir>` is the tool server that the works starts for
each worker. The operator does not run it.

## Where things live

Everything the works keeps is under `work.path`:

| Path | Holds |
| --- | --- |
| `ledger/` | The checkout of the ledger repository. |
| `repos/<name>/` | The works' clone of each served repository, fetched each run. |
| `worktrees/<name>/` | One worktree for each issue being implemented, named by its short id, and one for each triage. Each carries the pre-push hook, and a merged or escalated issue's is removed. |
| `runs/<date>/` | The sessions of the night's workers: for each launch, the issue text, the triage record and the tool session, and for each attempt the prompt, `stdout.jsonl`, `stderr.log` and the exit facts. |
| `guards/` | The `rad` shim and the pre-push hook, written afresh at the start of each run. |
| `.docket.lock` | The run lock. |

The ledger is the loop's memory and a repository in its own right. It is public,
so its pages are readable on weforge.build:

| Ledger path | Holds |
| --- | --- |
| `briefings/<date>.md` | The morning briefing of one run. |
| `index.md` | The served repositories, the open escalations, the deferred issues and the last run, with a link to the latest briefing. |
| `issues/<rid>/<issue>.json` | The triage record of one issue: its outcome and evidence, the history it was judged against, any execution under way and the writes made to it. |
| `escalations/<id>/` | `escalation.json`, `escalation.md` and the operator's `answer-*.md`. |
| `runs/<date>.json` | The night's journal: stages, launches, completions, unfinished work and measurements. |
| `corrections/<date>-<n>.md` | A wrong call and what it teaches. |

The ledger's own `README.md` repeats how to read a briefing and how to answer,
for a reader who opens it on weforge.build.

## Reading the briefing

The ledger is public, so its `briefings/<date>.md` is a page on weforge.build,
readable on a phone, and a file in any checkout, readable in a terminal. The
works also puts the same text on standard output through `docket brief`.

The briefing has six sections, always in this order, and a section with nothing
to report says `None.`:

1. **Routine changes completed**: each with its issue, its patch, the merged
   commit and whether anything was delivered.
2. **Escalations**: the new ones first, each with its identifier, the decision
   needed, the options the worker saw and the directory to answer in; then the
   standing ones, unchanged until answered.
3. **Deferrals that came due**: issues set aside until a condition held, which
   now holds, and what the loop did next; also deferrals that have stood past
   `deferral_age_days`, listed once.
4. **Unfinished work**: failed checks, a refused push or merge, a worker that
   died or was stopped, a launch the works' environment refused, an unverified
   merge, an execution that ended because its issue changed and was judged
   anything but routine (with the patch it left open), answers the loop could
   not read and answers naming an identifier it never raised. Notices that
   leave nothing unfinished follow, such as a Claude launch that named no
   served model.
5. **Audit sample**: completions to glance at, whatever the night looked like.
6. **Measurements**: one line of counts, among them the issues older than
   fourteen days with no current triage, the open escalations and their age,
   and the wrong-call rate. Open issue counts and age measurements include
   sub-issues, so a skipped sub-issue can contribute to the count without
   current triage; check the run journal's Sync notes for its ID.

A quiet night still produces a short briefing with the counts and the standing
items. A run that stops before its briefing, by a signal, a crash or a failure
of the briefing itself, leaves that night without one. The next run's briefing
then carries what the stopped run recorded: its completions, its unfinished
work and its audit sample, each under "From the interrupted run of
<date>" in sections 1, 4 and 5. When several nights in a row stop, the next
night that briefs carries every one of them. A stopped night that is run again
after a later briefing carried it briefs on its own as well, and its summary
names the briefing that already reported it; run such a night to the end, since
what it records after that briefing reaches no other. No briefing for a night,
and no such block the morning after, means the loop did not run, or that a run
still holds the lock.

An issue that changes while its execution is under way is judged afresh. When
the new judgment is routine, nothing the execution did under the old one
counts: a patch already reviewed goes back to the ship worker, which reviews a
new revision of it against the issue as it now stands, before the checks and
the merge run again. When it is not routine, the execution ends and its patch
is left open and named in section 4, and in the escalation when the new
judgment is one. A merge that already landed still gets its closing write.

## Answering an escalation

An escalation is a question the loop cannot settle: an issue that fails the
routine line, a patch static routing refused to merge, a patch a review
rejected twice, or a clarification a WeForge author should give. It stands in
the briefing until it is answered or withdrawn, and the loop writes nothing new
about it.

To answer, open the ledger in a checkout (`rad clone <ledger rid>`), read
`escalations/<id>/escalation.md` and write `escalations/<id>/answer-<anything>.md`.
Commit it signed with the operator's key and push to the ledger. The loop reads
it at the start of its next run, applies it and says in that briefing what it
did.

An answer is `key: value` header lines up to the first blank line, then prose:

```
decision: defer
revisit: after 2026-12-01

The release comes first.
```

`decision:` is required and is one of:

| Decision | Also needs | Effect |
| --- | --- | --- |
| `routine` | The acceptance as prose | The issue becomes routine, with the prose as what must hold when it is done. |
| `defer` | `revisit:` | The issue waits until the condition holds. The prose is the reason. |
| `route` | `destination:`, a repository RID | The change is opened as an issue in that repository, and this one is closed with a comment naming it. |
| `close` | The reason as prose | The issue is closed with that reason. |
| `withdraw` | Nothing | The question no longer needs deciding. |

A `revisit:` is one of `after YYYY-MM-DD`, `issue-solved <rid> <issue>`,
`patch-merged <rid> <patch>`, `release-at-least <rid> <version>` or
`path-changed <rid> <path> <commit>`. Each is a fact the works checks without
judgment. `release-at-least` reads the tags of the served repository's `rad`
branch in the works' clone, and takes the version from the tag's last
`-`-separated segment, so `weforge-v1.4.0` counts as 1.4.0 and `v1.4.0-rc1`
counts as nothing.

No other header key is read. An answer with an unknown key or decision word, no
`decision:` line, a missing `revisit:` or `destination:`, or no prose where the
decision needs it cannot be read: it is never applied, and it is listed under
unfinished work with the reason. Correct the file and push again. Where several
answer files stand, the first in name order that can be read is applied.
Answers to an escalation already answered, late or batched, are recorded and
ignored. A `routine` answer cannot apply to an escalation about a patch, since
the works never merges a patch it escalated; merge the patch yourself and
answer `close`, or answer `defer`, `route` or `withdraw`.

The loop never waits on an answer. It records what it needs, goes on with the
rest of the night, and an answer that arrives hours or days late costs nothing.

## Recording a correction

When an audit or a chance reading shows that a routine call was wrong, write
`corrections/<date>-<n>.md` in the ledger, where `<n>` counts that day's
corrections from 1, commit it signed and push. The note states:

- the issue;
- the change that was made;
- what was wrong with it;
- what the criterion for a routine call should have caught.

The triage worker reads every correction in each run, so a correction changes
the next night's judgments at once. A correction is also what the
measurements' wrong-call rate counts. One that recurs shows a gap in the routine
line or the path list: close it with a patch to this repository, to the
routine line in `skills/triage.md` or to `escalate_paths` in the configuration.

## The guards

Workers hold the loop's key, since opening and revising a patch needs it, and
their harnesses run without permission prompts. Two guards confine them to
opening, revising and reviewing patches; merging and every issue write belong to
the works.

- The `rad` shim, first on a worker's `PATH`, refuses `rad issue`, `rad id` and
  every `rad cob` command except `show`, `list` and `log`, exiting 125 with a
  message that begins `docket: 'rad issue' is refused in a worker` and tells the
  worker to report what it needed in its result. It passes everything else to
  the real `rad`.
- A pre-push hook in every clone and worktree the works makes allows a push
  only when each destination is `refs/patches` or under `refs/heads/patches/`.
  A push to the target branch fails with `docket: pushing to refs/heads/main is
  refused in a worker`. The works makes its own merge push with the hook
  disabled.

The worker prompts tell a worker to report a refusal in its closing message and
not to retry. That message is the last `result` event of the attempt's
`stdout.jsonl` under `runs/<date>/` (for Codex, `last-message.txt` beside it),
which the journal's `launches` list names by directory. A refusal in a result is
usually a skill reaching for a step the loop reserves, such as the radicle
skill's merge; it is information, not a fault. A worker that needed the write
for a reason the loop should support is a request for a change to this
repository.

## First live run

The tests run against fakes of `rad`, the harnesses and the forge. The first run
on the real tools must confirm what the fakes only assume. Run it by hand
(`docket run --config <file>`, from the same service environment the timer will
use), starting it near the timer hour: 01:00 UTC with the template's
`timer_hour_utc`. The works checks the soft deadline, `deadline_hours` later
(06:00 UTC), before each launch, so a run started late may make its triage
launches and miss the implementation and ship launches, and one started after
the deadline makes none. A run that makes no launch leaves the served model and
the profile check below unconfirmed, and one that misses the implementation and
ship launches leaves a patch's push and fast-forward unconfirmed. Check, in
order:

- The Claude harness reports the served model exactly as `claude-opus-5-5`, the
  name `agent-types.toml` binds. A launch whose served model differs from the
  requested one comes to no result, so a different spelling shows up in
  section 4 as launches that came to nothing, and the journal's launch records
  name the model that was served. A Claude launch that names no model at all is
  listed in section 4 as unconfirmed, without counting as unfinished. Codex
  names none, so its ship launches are recorded as unconfirmed and not listed.
  The loop handles routine work. A review counts as another family's only
  when the run records the actual model.
- Pushes and fast-forwards go through `git-remote-rad`. The tests use a plain
  bare remote; a patch opened, a fast-forward of `main` and the ledger's push
  must all complete against a real node.
- `release-at-least` sees the served repositories' tags in the works' clones.
  Confirm with `git -C <work>/repos/<name> tag --merged rad/main`; the
  repository's release tags must appear, or no deferral on a release can come
  due. While a `release-at-least` deferral waits on a clone with no tags on its
  target branch, each briefing says so once in section 4.
- The profile check passes: no launch is refused with a worker shell that finds
  another `rad` than the shim.
- The service environment is the minimal one above. Read the environment line
  at the end of the briefing's section 6, or the journal's `environment` list,
  and compare: it names `HOME`, `PATH`, `SHELL` and, if set, `TERM`, plus the
  `USER`, `LOGNAME`, `INVOCATION_ID`, `SYSTEMD_EXEC_PID` and `JOURNAL_STREAM`
  that systemd sets, and nothing else. `SHELL` must name the shell the
  harnesses' command tools use, since the profile check above runs in it.
