# D039: Submit consumer refreshes to a busy merge queue

[← Decision Index](INDEX.md)

**Date**: 2026-12-03

**Status**: Active

**Research**: [KEN-6263](https://linear.app/vanillagreen/issue/KEN-6263) records the Hyprtrade deferrals and the approval by Jarvis, the owner's delegate, in decision 1796331132-378184-7057.

**Supersedes**: [D033](D033-landing-app-proved-commit.md) in part, the busy-queue route for consumer renders.

**Decision**: When a consumer refresh that qualifies for direct landing reads a busy queue, publish and arm its exact head through the existing rolling pull request route with the repository token. Leave a rolling head already in the queue for GitHub to merge. Direct landing to an empty queue and the landing token's scope follow D033.

**Why**: A direct push into a busy queue makes GitHub rebuild running merge groups. The rolling pull request lets GitHub admit the render in the current refresh and retains normal consumer approval and render checks. Measured renders skip product jobs.

**Rejected**: Waiting for a later refresh can hold a merged package fix all day. Retrying after the queue empties needs a new trigger and still depends on the queue becoming empty.

**Revisit when**: A busy consumer queue repeatedly prevents the rolling refresh pull request from merging on the UTC day it is published.
