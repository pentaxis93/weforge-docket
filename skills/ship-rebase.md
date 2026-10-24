{{prompt}}

## This launch: a rebase onto the moved target

Patch {{patch}} was reviewed, but the target branch {{target}} moved before the works could merge it, so the patch no longer fast-forwards {{target}}. Fetch {{target}} from the `rad` remote, rebase the patch onto it, publish the result as a new revision of patch {{patch}}, and review that revision afresh as above, recording the review on it. A rebase that needed conflict resolution is new content: review it in full. When the patch cannot be rebased, record no review and report `failed` with why.
