# Oversee lanes

Read from [oversee.md § 4](../workflows/oversee.md#4-watch-and-advance) to park a hosted lane's wait, or to answer, direct, type into or resume a lane.

## Parking a merge wait

A hosted lane can wait for its own queued pull request, for another pull request in a watched repository, or for the owner's answer to its own ask. It can also stay on hold with no wait.

- Park it to stop sandbox billing; the park keeps its disk and session.
- Park when the lane's notice names its queue wait, a dependency hold, its ask or a hold with no wait.
- A `heartbeat` also shows queue waits from the lane's status file ([oversee-reads.md § Bounded lane reads](oversee-reads.md#bounded-lane-reads)).
- The park is a `close-lane` request with a park `mode`. Write it with the harness file tool and run it as [lane-reach.md § Lane close](lane-reach.md#lane-close) states.
- The close's own reads decide admission.

| Wait | `mode` |
|---|---|
| The lane's own pull request in the queue | `{"park":{"pr":[PR_NUMBER]}}` |
| A blocking pull request | `{"park":{"until_pr":[BLOCKING_PR],"until_repo":"[OWNER/REPO]"}}` |
| The lane's open ask | `{"park":{"ask":"[ASK_ID]"}}` |
| A hold with no pull request or ask wait | `{"park":{"hold":true}}` |

- A blocking pull request's park names `until_repo` only where it is not the lane's repository.
- It adds `"pr":[OWN_PR]` where the lane also has its own pull request.

```json
{"op":"close-lane","item":"[ITEM_KEY]","mode":{"park":{"pr":[PR_NUMBER]}}}
```

- The named `until_repo` must be the lane's repository or listed in `ORCH_CONNECTED_REPOS`.
- A park names a pull request, an ask or a hold; a hold names no wait field.

### The lane's steps before a park

- At merged close-out, use only the recovery pushes and drops under step 2 of [Proof for a dependency, ask or hold park](#proof-for-a-dependency-ask-or-hold-park).
- For the lane's own queue wait, start [Queue wait](merge-contracts.md#queue-wait). `queue-watch` writes `tmp/park-status.json` atomically on hosted startup after it verifies a clean tree, an empty stash list and HEAD on `origin`'s remote-tracking ref. It logs `queue-park-ready head=[SHA]` once the record is ready. Use the full proof procedure for a dependency, ask or hold park.

Once the proof is ready, write a notice to `tmp/park-request.md`. Name the repository, the lane's own pull request if any, and the queue wait, blocking pull request and the step it holds, ask or hold that the lane waits on. Send it with `.agents/skills/mailbox/scripts/lane-mail notice --item [ITEM_KEY] --file tmp/park-request.md`. Then change no file while waiting.

### Proof for a dependency, ask or hold park

1. Commit the work and push the branch to `origin`. Exception: for a private item, commit or drop each stash entry, save as [skill-rules.md § Private findings](skill-rules.md#private-findings) states, and ask for the overseer's copy.
2. In the worktree, read `git status --porcelain` and `git stash list`. Continue once both commands succeed and both outputs are empty.
   - Clear a nonempty stash list from oldest to newest. Drop an entry directly if its work is already merged. For each other entry, resolve its commit with `git rev-parse --verify 'stash@{N}^{commit}'`. Use that SHA as `[STASH_SHA]`.
   - Create a fresh scratch directory under the lane worktree's `tmp/` and use its absolute path as `[SCRATCH_WORKTREE]`. Run `git worktree add --detach "[SCRATCH_WORKTREE]" [STASH_SHA]` from the lane worktree so the push hook can check the stash commit and its index.
   - Choose an unused numeric suffix `M` for the recovery ref. From the lane worktree, run `.agents/skills/github/scripts/git-https-auth -C "[SCRATCH_WORKTREE]" push origin HEAD:refs/heads/recovery/[ITEM]/stash-M`. The exception of step 1 holds here too.
   - Read the recovery ref with `.agents/skills/github/scripts/git-https-auth ls-remote --exit-code origin refs/heads/recovery/[ITEM]/stash-M` and check that it names `[STASH_SHA]`. Remove only the scratch checkout with `git worktree remove "[SCRATCH_WORKTREE]"`.
   - Drop the original entry with `git stash drop 'stash@{N}'` only after the push succeeds, the remote ref names `[STASH_SHA]` and `git rev-parse --verify 'stash@{N}^{commit}'` still names that SHA. If a push or verification fails, keep the stash.
   - Read `git rev-parse HEAD`, `git branch --show-current` and `date -u +%Y-%m-%dT%H:%M:%SZ`.
3. With the harness file tool, write `tmp/park-status.json` as `{ "head": "[SHA]", "branch": "[BRANCH]", "porcelain": "", "at": "[UTC_TIME]" }` from those readings.

### The judge

The close judges a park before it signals anything, and refuses one that fails a reading as `park-refused reason=[REASON]`. Park only where:

- the provider can stop and start the disk again (`stop-sandbox --check`); a local lane never parks;
- an ask park's ask is the lane's oldest open one;
- a named pull request is OPEN; a dependency park needs only the blocking pull request open;
- the lane's head stands on the sandbox's `origin`, or for a private item the overseer holds a copy of exactly that head, and its common Git directory holds no stash. On `reason=unpushed`, tell the lane to push, then park again. Where that refusal carries `copy=`, take [§ Copying a private save](#copying-a-private-save) instead;
- `tmp/park-status.json` under the lane's `mail_root` names that branch and head with an empty status and a time.
  - File reads cannot prove current cleanliness: the lane owns the status reading and its quiet wait after the notice.
  - A hold park needs this pushed-head and clean-status proof too.
  - On `clean-status-unread` with `cause` starting with `missing`, or on `clean-status-invalid`, ask the lane to renew its proof through [The lane's steps before a park](#the-lanes-steps-before-a-park). For a queue wait, read the new wait's `queue-park-ready` line before retrying the park. For other waits, park again after the lane's notice.
  - On `clean-status-unread` with a provider read failure, resolve the reported `cause` and retry.
- for a queue park:
  - the pull request's head branch and commit match the lane;
  - GitHub holds the pull request in the merge queue, or has auto-merge armed with `mergeStateStatus=CLEAN`;
  - and the github skill's reducer prints no attention line;
- a pull-request or hold park has no unanswered ask, and the record no longer reads `preparing`.

### What a park records

The park ends the lane's harness through its provider, then stops its sandbox. The provider has 900 seconds to archive the lane's records and stop the sandbox. On confirmation, the reply's `result.word` reads `parked`. A hold keeps the item's state and work.

A failed sandbox stop reports `park-failed session=ended status=stopped park=owed`. The kept sandbox alone holds no worker place.

- The watch asks for an owed park each pass and reports `park-owed [ITEM] result=` once per distinct result ([oversee-events.md § `park-owed`](oversee-events.md#park-owed)).
- A confirmed park, relaunch or close clears it.

The `result` reads:

| `result` | Meaning |
|---|---|
| `parked` | The park completed: the record reads `parked`. |
| `teardown-busy` | The provider reports another operation holds the sandbox's teardown lock. The park remains owed. |
| A refusal key with its fields, such as `park-refused reason=attention pr= kinds=` | The close refused the park, or its effect failed or stood open, naming its key or cause. |
| `deferred` | The tracker's quota hold refused the verdict the close needs. |
| `refused path=[PATH]` | The provider refused its close, naming the checkout it kept (`unknown` without one). |
| `unanswered [CAUSE]` | The close gave no answer and may have acted. |

- After `teardown-busy`, the watch asks again next pass without reporting a failed park. Providers without the teardown lock may receive overlapping requests.
- After another refusal key, the watch asks again next pass. Answer the cause as § The judge says.
- After `deferred`, nothing closed; the watch asks again once the hold ends.
- After `unanswered`, the watch leaves the lane to the operator. Read the lane's record and intents before acting.

A parked lane keeps its record, its `mail_root`, its pull-request watch rows, and its disk with the harness transcript, the mailbox and its `tmp`. It gives up its window, its pane reads and its mail pass, and holds no fleet slot ([lane-directive.md § Parked record](lane-directive.md#parked-record)).

### What ends a park

Only a hand relaunch of the parked lane ends a hold park. The watch wakes nothing for it, even when the tracker leaves hold.

The other ends, each per [oversee-events.md § Event kinds](oversee-events.md#event-kinds):

- The wait pull request merges in its repository, [`parked-merged`](oversee-events.md#parked-merged).
  - `until_pr` selects it for a dependency park, `pr` for a queue park.
  - The lane's own merge does not clear a dependency wait.
  - Recovery relaunch changes the record before it creates the harness, so a replay cannot launch a second copy.
- The dependency pull request closed without merging: [`parked-closed`](oversee-events.md#parked-closed).
- A `pr-watch` line on the parked pull request, `threads-open`, `changes-requested`, `ci-failed`, `disarmed`, `awaiting-stale`, `head-moved` or `error`: the lane is needed again.
- For an `open-pr-idle` line, run the [heartbeat idle check](oversee-events.md#heartbeat) in that pass. Keep the lane parked while its live hold stands.
- An ask park's answer: resume the lane through Recovery relaunch, then send the answer.

Resume through [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch), with no separate provider `start` call. Its [§ Parked record](lane-directive.md#parked-record) states what the relaunch does for a parked lane.

## Talking to a lane

Answering and directing a mailbox lane take the same two commands on every harness and every surface, inside tmux or not.

```bash
.agents/skills/mailbox/scripts/lane-mail send --item [ISSUE_ID] --re [MESSAGE_ID] --file [PATH]
```

```bash
.agents/skills/mailbox/scripts/lane-mail send --item [ISSUE_ID] --directive --file [PATH]
```

- For a hosted mailbox, set `ORCH_LANE_HOST` to the lane record's `host`, and add `--root [MAIL_ROOT] --host`, where `[MAIL_ROOT]` is the record's `mail_root`.
- For a local lane whose `mail_root` is another repository's worktree, add `--root [MAIL_ROOT]` alone, and run the send from a checkout of that repository.
- A directive answers no ask.
- `--halt` in place of `--directive` halts the lane.
- [skill-rules.md § Lane mail](skill-rules.md#lane-mail) says when each reaches the lane.

After a directive, wait for the watch's `directive-read` for its id, on every harness and on a hosted lane.

- Never read a pane to confirm a delivery.
- `directive-unread` means the directive is still unread past `ORCH_DIRECTIVE_UNREAD_SECS`: reach the lane by its state under [lane-reach.md § Lane states](lane-reach.md#lane-states).
- A lane state is no remedy: mail that cannot wait takes [lane-reach.md § Mail the wake cannot deliver](lane-reach.md#mail-the-wake-cannot-deliver).

### Saving an open round

Direct a lane to save its round when its commits must reach `origin` before the round returns, such as before a long step or on a seat near its limit. In a fix round a branch push still refuses `live-round`, and the save leaves the pull request and the item branch unchanged. For a private item, the same request writes a file in place of the push and answers `outcome: filed` ([§ Copying a private save](#copying-a-private-save)).

1. The lane binds `[HEAD]` to `git -C [WORKTREE_PATH] rev-parse HEAD` and `[DEV_ROUND_ID]` to its delegation's `Round ID:`.
2. The lane writes `[WORKTREE_PATH]/tmp/round-save-[ISSUE_ID].json` with the harness file tool and runs it:

   ```json
   {"op":"record-push","mode":"checkpoint","worktree":"[WORKTREE_PATH]","round":{"id":"[DEV_ROUND_ID]","head":"[HEAD]"}}
   ```

   ```bash
   .agents/skills/orch/scripts/orch-runtime op --item [ISSUE_ID] --request [WORKTREE_PATH]/tmp/round-save-[ISSUE_ID].json
   ```

3. The lane requires `result.attempt.outcome: confirmed` with `commit` equal to `[HEAD]` and `ref` equal to `refs/heads/recovery/[LOWERCASE_ISSUE_ID]-save-[DEV_ROUND_ID]`. For a private item, accept `result.attempt.outcome: filed` with `result.attempt.commit` equal to `[HEAD]`.

- The request saves in any open dev round, build or fix, until the dev return of a fix round begun with `checkpoint_base`. After that return, the same request is the round's review checkpoint ([review-pr.md § Fix Round Checkpoint](../workflows/review-pr.md#fix-round-checkpoint)).
- A later save moves the save ref only from the commit the item's record last confirmed there. A `worktree-push-rejected` line means the save ref does not hold the commit the record last confirmed there, and the save leaves it as it is. Check whether the ref exists on `origin`; when it does, read its commit before deciding what to keep.
- On exit 75, take the retry route in [merge-pr-restack.md](../workflows/merge-pr-restack.md) step 3 with the save ref as `ref`.
- The merged item's close-out releases the save ref with its review checkpoints.

### Copying a private save

A lane under [skill-rules.md § Private findings](skill-rules.md#private-findings) marks its item, and its notice opens `private-set item=[ITEM]`. The `private` commands run in the overseer's checkout, for a local and a hosted lane alike:

1. On that notice, before any park or close of that lane, run `.agents/skills/orch/scripts/orch-runtime private set --item [ITEM]` at once. It checks the standard `worktree` program for mark support. It puts the mark on the lane record, so that a relaunch writes it into a new checkout too. For an item that is private from the start, run it once the lane record stands.
2. For each new save, run `.agents/skills/orch/scripts/orch-runtime private copy --item [ITEM]`. It takes the newest file the lane's push record names, checks its hash, base commit and head, and keeps it as `private-[HEAD].bundle` in the item's state folder. On `cause=base-missing`, fetch the base branch in that checkout and run it again. On `cause=file-missing` or `cause=hash-mismatch`, tell the lane to save again.
3. Once the repair can be public, run `.agents/skills/orch/scripts/orch-runtime private clear --item [ITEM]`, then tell the lane to push its branch. The pull request, the review and the merge follow as for any item.
   - On `cause=sandbox-unread`, the provider still lists the lane's sandbox, but the mark there cannot be emptied, as in a stopped sandbox. Start it with `.agents/skills/orch/scripts/orch-runtime host --host [HOST] start --item [ITEM]`, or relaunch the lane, then run the command again.
   - Where the provider lists no sandbox for the item, the command takes the mark off the lane record alone.

While the mark stands:

- A park needs the copy of exactly the lane's head, unless `origin` holds that head. The full close of a local lane needs the same copy, unless the base branch holds the head. On `copy=missing`, `copy=old`, `cause=copy-missing` or `cause=copy-old`, take step 2 for the newest head.
- For a hosted full close, follow [lane-reach.md § What the close does](lane-reach.md#what-the-close-does). The mark remains on the lane record after the sandbox closes. Take step 3 once the repair can be public.
- If a hosted close reports a failed copy, run `.agents/skills/orch/scripts/orch-runtime private copy --item [ITEM]` again. With the sandbox gone it reads the newest close's bundle receipt. Fleet's archive retains bundles for five days by default.
- A relaunch that reports `private_unread` got no answer for the mark in the checkout. If the item is private, take step 1.
- A Claude cloud session does not launch.

A lane whose checkout has no `private` command sends the path, SHA-256 hash and head of a bundle by lane mail. Copy it by hand into the item's state folder, the parent of the `result.path` that `orch-runtime state path --item [ITEM]` prints: with `cp` for a local lane, and for a hosted lane with the `host ... cat --item` read of [oversee-reads.md § Bounded lane reads](oversee-reads.md#bounded-lane-reads), redirected to the file. Name the copy `private-[HEAD].bundle`, since a park and a close look for that name. Check the hash, then run `git bundle verify [FILE]` and `git bundle list-heads [FILE]` in a checkout that holds the base commit. Keep the lane until the newest head has a checked copy or the provider can preserve it as part of the close.

### Cloud session lanes

A `session` lane, a Claude cloud session, takes only a directive, through the runtime. The runtime records the send on the lane record as `directive_send` before it sends:

```bash
.agents/skills/orch/scripts/orch-runtime send --item [ISSUE_ID] --file [PATH]
```

- The watch's stall close reads that record (`cloud-stall-closed` in [oversee-events.md § Event kinds](oversee-events.md#event-kinds)).
- No `directive-read` follows a session send: the lane's next push or its pull request body shows it acted.
- A session that does not act shows as `lane-stalled`.
- A send whose outcome the runtime could not read stands owed: settle it as [oversee-events.md § `directive-send-unsettled`](oversee-events.md#directive-send-unsettled) directs.
- `--re` and `--halt` have no session form.

### The wake duty

The watch's wake duty wakes a lane. The overseer sends the mail and wakes nothing.

- For a running lane whose mailbox holds mail it has not read, the duty reads the lane idle and types one line that runs `lane-mail inbox`, on every harness; a hosted lane's line goes through its window or its provider's `send`.
- For a walled lane whose reset has passed, the duty types the resume sentence before the inbox line.
- The duty resumes no hosted lane this way.
- The duty's lines are the `wake-` entries of [oversee-events.md § Event kinds](oversee-events.md#event-kinds).

### Typing into a lane

- Never type mail into a lane's pane, and never paste a shell command into it.
- A harness dialog's answer reaches the pane as [lane-reach.md § Per harness](lane-reach.md#per-harness) states.
- A hosted lane whose host declares `pane=verb` takes input through its provider: `orch-runtime host --host [HOST] send --item [ITEM] --file [PATH]`, or `--key [KEY]` for one key.
- Stop a process inside a hosted sandbox with `orch-runtime host --host [HOST] stop --item [ITEM] --harness [HARNESS]`.
- Never type a process-name kill at a prompt that can belong to the control host.

A lane never arms the shared git hooks from its worktree. The overseer sequences a guard-script pull request whose new chain refuses the branch under main's installed scripts, as a one-time transition.

### Resuming a lane

Resume a dead or walled lane through [lane-directive.md § Recovery relaunch](lane-directive.md#recovery-relaunch). Its brief file carries the continuation, so nothing is typed after the relaunch.
