//! The ledger's `README.md`: what a reader who opens the ledger on
//! weforge.build finds there and how to act on it.

use super::store::ANSWER_GUIDE;

/// The README of the ledger of the loop `loop_name`. `works_rid` is the RID of
/// the repository holding the loop's works, which bears the loop's name, or
/// empty when it is not known.
#[must_use]
pub fn readme_text(loop_name: &str, works_rid: &str) -> String {
    let works = if works_rid.is_empty() {
        format!("the repository `{loop_name}`")
    } else {
        format!("the repository `{loop_name}` (`{works_rid}`)")
    };
    format!(
        "\
# The {loop_name} ledger

This repository is the memory of {loop_name}, the loop that goes through the
open issues of WeForge's repositories each night. It records what the loop
judged, what it did and what it needs answered. The loop commits here signed
with its own key; its operator is a second delegate. The loop's works are in
{works}. The ledger carries no secrets.

## What is here

- `briefings/<date>.md`: one morning briefing per run.
- `index.md`: the current state, with a link to the latest briefing.
- `issues/<rid>/<issue>.json`: the judgment of one issue and what was done
  about it.
- `escalations/<id>/`: one question for the operator, as `escalation.json` and
  `escalation.md`, and the operator's `answer-*.md` files.
- `runs/<date>.json`: the journal of one run.
- `corrections/<date>-<n>.md`: a wrong call and what it teaches.

## Reading a briefing

Open `index.md`, follow its link to the latest briefing and read the
numbered sections in order.

1. Routine changes completed: each names the issue, the patch and the commit
   that merged it.
2. Escalations: the new ones first, each with its options and the directory
   to answer in, then the ones still standing, unchanged.
3. Deferrals that came due: issues the loop set aside until a condition held,
   and that condition now holds.
4. Unfinished work: what a run could not finish, including answers it could
   not read.
5. Audit sample: completed changes to glance at, whatever the night looked
   like.
6. Measurements: one line of counts.

A section with nothing to report says `None.`

## Answering an escalation

Open `escalations/<id>/escalation.md`. It states the decision needed and the
options. {ANSWER_GUIDE}
The loop reads the answer on its next run and says in the briefing what it did
with it. An answer it cannot read is listed under unfinished work and is not
applied.

## Recording a correction

When an audit or a chance reading shows a routine call was wrong, write
`corrections/<date>-<n>.md`, where `<n>` counts that day's corrections from 1.
It states:

- the issue;
- the change that was made;
- what was wrong with it;
- what the criterion for a routine call should have caught.

The loop reads every correction in each run. A correction that recurs is a
change to the loop's routine line or path list, made as a patch to its works.
"
    )
}
