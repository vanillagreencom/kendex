# Lane host

Read when writing a lane host provider, or when a step reads what `orch-runtime` asks a provider and how it reads the answer. A provider is an executable that runs lanes on a machine other than the control machine. The orch runtime calls it once per verb, with the verb as its first argument.

## Host selection

`ORCH_LANE_HOST` names the host for every lane launch, watch pass and close: empty or unset for `local` tmux windows on this machine, `claude-cloud` for Claude Code cloud sessions, or a provider's executable path, read from the working directory and never looked up on `PATH`.

`ORCH_VALIDATE_HOST` names, in the same forms, the host a `validate entry --host` run goes to. Unset, host runs are off.

A program outside the runtime calls a host through `orch-runtime host`:

```bash
orch-runtime host [--host HOST] resolve
orch-runtime host [--host HOST] capabilities
orch-runtime host [--host HOST] VERB ARGS...
```

- `--host` overrides `ORCH_LANE_HOST`.
- `resolve` prints the host, and `capabilities` its capability line (§ Host kinds).
- Any other verb takes a slot of its pool (§ Call bound), then the process becomes the provider, with `ORCH_LANE_HOST` naming itself.
- A refusal before any provider starts is one stderr line `orch-runtime: KEY FIELD=VALUE...`. Tell it from a provider's answer by that line, never by the status: a provider also exits `2`.

## Host kinds

A host declares its kind in one capability line of tab-separated `key=value` fields. Include each required key once and use a value from its set.

- The runtime answers the line itself for `local` and `claude-cloud`; `orch-runtime host --host HOST capabilities` prints any host's line.
- For a provider, the runtime runs the `capabilities` verb, which takes no slot.
- It refuses a malformed line or a non-zero exit and guesses none; every read of a lane on that host is then unreadable.

Each key, its values, and what the runtime does with it:

- `kind`: `local`, `ssh`, `claude-cloud`, `codex-cloud`. Nothing: callers act on the other keys.
- `launch`: `window`, `ssh`, `cloud-session`, `cloud-task`.
  - A provider launch runs only on `ssh`.
  - The account judge admits an account on a `cloud-session` host only with access to this checkout's repository.
  - The wake reaches a hosted lane only where `launch=ssh`.
- `channel`: `mailbox`, `session`, `task`. Declared, read by no caller.
- `files`: `local`, `verb`, `none`.
  - `verb`: the watch and the close read lane files through the provider. They use `cat` for session rows and their prompt digests. See [Who calls each verb](#who-calls-each-verb) for the checkout and handoff reads.
  - `none`: no lane file is read.
- `status`: `pane`, `verb`, `task`, `none`. `verb`: the watch, the wake and the close ask `status`.
- `pane`: `local`, `verb`.
  - `local`: the lane's window on the control machine holds the ssh client its harness runs under.
  - `verb`: the provider owns the harness's session; the runtime reads it through `capture` and types into it through `send`.
- `stop`: `window`, `verb`, `none`. The close's stop: `window` and `verb` end the harness by its record and its provider, `none` stops nothing.
- `relaunch`: `resume`, `fresh`. Declared, read by no caller.
- `park`: `verb`, `none`.
  - `verb`: the provider holds the `stop-sandbox` and `start` pair.
  - A relaunch that is not a park asks `list` and `start` only of a `verb` host.
  - A park asks `stop-sandbox --check`.
- `accounts`: `verb`, `none`. Declared, read by no caller: the account listing asks the `accounts` verb and reads exit `2` as absent.
- `pool`: `plan`, `cloud-credit`. The account judge's tier: a Claude row on a `cloud-credit` host is judged on cloud credit.
- `land`: `lane`, `handoff`. The `pr-watch` `disarmed` rule in [oversee-events.md](../references/oversee-events.md).
- `peer-mail`: optional, `verb` only. It selects `peer-append` for a hosted peer send or ask. A valid line with `files=verb` and no `peer-mail` selects legacy `append`.
- `validate`: optional, `verb` only. `verb`: the provider serves `validate`. `validate entry --host` refuses `host-validate-undeclared` for a host whose line names no `validate`.
- `preserve-branch`: optional, `verb` only. Its `close` accepts `--preserve-branch` for writing lanes whose harness ended.
- `preserve-file`: optional, `verb` only. Its `close` accepts `--preserve-file` and it serves `archive-read`.
- `admission`: optional, `verb` only. Its `create` accepts `--admission`, its `admit` binds a harness start to that handoff, and its `ownership` and `close --if-unstarted` use the same sandbox generation. The provider also declares `preserve-branch=verb`. Upgrade each Kendex consumer before its provider advertises `admission=verb`. Older consumers refuse capability keys they do not recognize.
- `session-rows`: optional, `verb` only. It selects `cat --session-rows` when the runtime reads a lane's session rows.
- `worktree-status`: optional, `verb` only. It selects `status --worktree` when the runtime needs to prove the root of a running lane.
- `status-activity`: optional, `verb` only. It permits `status --activity` for the overseer’s lane status read.

## Provider protocol

Exit statuses:

- Exit `0` is the verb done.
- Exit `2` is an absent verb, and for `cat` a missing file.
- Other non-zero exits report failures on stderr. The `peer-append`, `start` and `stop` entries below describe their specific outcomes.

The recorded cause:

- A failed `capabilities`, `create`, `wait`, `start`, `admit`, `cat`, `touch`, `put`, `status`, `ownership`, `capture`, `send`, `list`, `close`, `stop`, `stop-sandbox`, `validate` or `viewer-prefix` records one stderr line as its cause: the last line carrying a `fix=` field, else the first non-blank line, else `stderr=empty`.
- A `stop-sandbox` refusal with `teardown-busy` records that line instead of using the general stderr rule. This exception does not apply to `--check`.
- A `create` that exits `75` without `state=preparing` records `item-owned exit=75` and no stderr line, unless its stderr holds `lane-host-ssh: ownership-busy`, the ssh provider's lock: that create records `host-create-busy create exit=75` and its cause line.
- An `ownership` refusal records the verb, exit status and the selected stderr line. A named foreign reply uses its answer line when stderr is empty. Exit `2` and an exit `75` without the named foreign answer are unread results.
- A `close` that exits `3` or returns one of the named Fleet exit-`75` refusals uses the same stderr selection for its `cause`. The cause keeps at most 2048 UTF-8 bytes. A longer line keeps its beginning and end with ` … ` between them.
- Under the general rule, print any notice before a `fix=` refusal; a refusal without `fix=` that follows other stderr output is not recorded.
- A `create` that answers, exit `0` or an accepted preparation, keeps its stderr in the launch observation's `create_stderr`, whatever later step of the launch fails. Each line is trimmed and blank lines are dropped, with no line parsed. Over 20 lines, it keeps the first 10 and the last 10, and `create_stderr_elided` counts the lines between.

The runtime reads a status of `128` or more, or no answer within its bound, as a call that may have acted. A launch that meets one on `create`, `wait` or `start` stays held at that step until a close supersedes it.

Each verb, its arguments, and its answer:

- `no-change-round read-open|inspect|close --item ID --repo OWNER/REPO --worktree PATH --round-id ID`.
  - The actions check the provider's item and worktree ownership. On exit `0`, the reply is `{"protocol":"orch-runtime-v1","ok":true,"result":{"kind":"item","report":REPORT}}`. The provider conveys observations. The fleet controller owns the binding and confirmation.
  - For `read-open`, `REPORT` is `{"state":"round-read","delegation":{"issue":ID,"round_id":ROUND,"launch_attempt":ATTEMPT,"commit":SHA,"start":START,"sandbox":SANDBOX}}`. It reads the named open implementation round before delegation and its clean checkout HEAD. When present, `launch_attempt` is the attempt recorded at minting.
  - For `inspect`, `REPORT` is `{"state":"inspected","proof":PROOF}` with `"end":END` when the stage closed provisionally. `PROOF` is `{"issue":ID,"round_id":ROUND,"launch_attempt":ATTEMPT,"commit":SHA,"branch":BRANCH,"start":START,"sandbox":SANDBOX,"clause":TEXT,"summary":TEXT}`. It matches the implementation stage, a bare no-change receipt, checkout HEAD and a clean tree. When present, `launch_attempt` is the attempt recorded at minting.
  - `SANDBOX` is `{"root":FILE_ID,"git":FILE_ID}` for the checkout directory and its `.git` entry. `FILE_ID` carries `device`, `inode` and `created` as `{"secs_since_epoch":SECONDS,"nanos_since_epoch":NANOSECONDS}`. The controller checks the observation against the current launch's binding.
  - For `close`, stdin is the same `PROOF` object. The hosted record owner checks it again in the stage transition. `REPORT` is `{"state":"closed","proof":PROOF,"stage":{"round_id":ROUND,"kind":KIND,"start":START,"end":END,"outcome":"no-change","closed_now":BOOLEAN}}`. `KIND` is `dev` or `implement`. `START` and `END` are epoch seconds. A repeat returns the original stage start, end and outcome, with `closed_now: false`.
  - A runtime refusal on exit `1` retains its structured `orch-runtime-v1` refusal reply. A missing or invalid close reply leaves the result unconfirmed. Retry the same round on the launch that owns the binding so the owner can read the recorded result. A retained relaunch holds hosted approved completion with `hosted-no-change-relaunch`.
- `capabilities`, no arguments.
  - The host kind's capability line on stdout, exit `0`.
  - It reads no host state.
- `capabilities --watch-changes-v1` opts in to change reports. A supporting provider appends a tab and `watch-changes=verb` to its normal line. Callers that pass no arguments receive the original line. Exit `2` or the original line means the extension is unavailable.
- `create --item ID --repo OWNER/REPO --harness claude|codex|pi|copilot --account CONFIG_DIR [--relaunch] [--admission]`.
  - One stdout line of tab-separated fields.
  - Required and non-empty: `ssh-target=TARGET`, `path=WORKTREE`, `remote-prefix=PREFIX`.
  - Optional: `state=preparing` where the create returns before its preparation ends.
  - On an `admission=verb` host the launcher passes `--admission`. On handover the provider makes admission mandatory for the returned prefix and adds `proof=SANDBOX_ID.GEN` to the create line. The proof identifies the instance and generation that supplied its target and prefix. An accepted preparation gets its proof from `wait`.
  - `pi-root=DIR` for a Pi lane: the root the launch reads Pi's home files through (§ Launch on a provider). It is Pi's root, or the provider's in-root read path for that root. It is required on a provider that confines transfers and optional otherwise.
  - Optional: `pi-home=DIR` for a Pi lane: the absolute Pi root Pi starts from, where it differs from `pi-root`. Without it, Pi starts from `pi-root`. With neither field, Pi starts from `.pi/agent` under the host home.
  - Optional: `copilot-home=DIR` where a Copilot lane runs under a Copilot home other than `.copilot` under the host home.
  - Optional: `read-prefix=PREFIX` for a Copilot lane: the `remote-prefix` environment, its account and credential, without the step that records the lane's process group. The launch reads the host's Copilot model list under it (§ Launch on a provider).
  - Optional: `tree=unrebased` for a pending restack, an aborted rebase or replay after a conflict, or uncommitted work or detached HEAD on a head without the current base. A clone whose committed worktree command predates `--keep-published` can also return it for a clean tree kept at its published head. The launch refuses these trees (`tree-unrebased`).
  - On `--relaunch`, reuse the worktree the host holds for the item.
  - Hold the item under a durable repository and item identity, so a retry reaches the same host.
  - Exit `75` with `state=preparing` is an accepted preparation; exit `75` without it is an item another session owns.
- `wait --item ID`.
  - Blocks until the preparation of an accepted `create` ends.
  - Exit `0` when preparation ends with the worktree in place.
  - Optional: `tree=unrebased` for a pending restack, an aborted rebase or replay after a conflict, or uncommitted work or detached HEAD on a head without the current base. A clone whose committed worktree command predates `--keep-published` can also return it for a clean tree kept at its published head. The launch refuses these trees (`tree-unrebased`).
  - For a create that opted into admission, exit `0` also returns `proof=SANDBOX_ID.GEN` for that handoff. The fields on the line are tab-separated.
  - Any other status is a failed preparation, its cause on stderr.
- `cat --item ID PATH`.
  - The file's exact bytes on stdout, exit `0`.
  - A missing file exits `2`; any other failure exits non-zero and not `2`.
  - The provider may confine transfers to its development root.
  - With `--session-rows`, stdout starts with `SKIPPED<TAB>BYTES<LF>` followed by exactly `BYTES` bytes from the end of the session-row file. `SKIPPED` is the number of complete lines omitted. The window starts at a line boundary and preserves an unterminated last line. Both counts use decimal digits. A final row too large for the provider's bound fails the read.
- `touch --item ID`.
  - Exit `0` when the host answers.
  - The runtime asks it after a `cat` exits `2`, and reads that `2` as a missing file only once `touch` answers.
- `put --item ID PATH`.
  - Uses the same path policy as `cat`.
  - Writes stdin to the file with private permissions, creating its parent directory.
  - Stage the bytes beside the target and rename them over it only once the whole transfer has arrived.
  - A provider that crosses a network compares the staged byte count with the count the sender declared.
- `append --item ID PATH`.
  - Adds stdin to the file under the lock every writer of that file on that host takes, creating the file with private permissions.
  - A provider reaching a kendex checkout adds the bytes through that checkout's mailbox `scripts/lib/mailbox-append.sh`.
  - Close an unterminated last line first.
  - Count the staged bytes as `put` does.
  - A repeated mail envelope exits `4` with `duplicate id=FIRST` on stderr and adds nothing.
  - A failed append adds nothing.
  - Only append to a file several machines write; never read it and `put` it back.
- `peer-append --item overseer --repo PATH`, optional, takes one newline-terminated peer envelope on stdin.
  - The recipient's installed mailbox validates the checkout, envelope and controller, then appends using its mailbox lock. A network provider verifies that it received the complete envelope before appending.
  - Static SSH calls `lane-mail peer-receive --root PATH` on the recipient. Its stdin starts with the decimal byte count and a newline, then the envelope bytes.
  - Exit `0` prints `monitor=live` or `monitor=none` on stdout, followed by any reader notice. Exit `3` carries a mailbox refusal on stdout. Exit `4` prints `duplicate id=FIRST` on stdout, followed by the original envelope for a repeated answer. These outcomes keep transport diagnostics on stderr.
  - A validated `peer-mail=verb` declaration selects this operation and its failure route, including exit `2`.
- `read-many`, no arguments; stdin is a JSON array of `{"item": "ID", "path": "PATH"}` rows.
  - One JSON array on stdout, one row per request, in request order.
  - Each row holds the request's `item` and `path`, an integer `status` from `0` to `255` other than `69`, `data` with the file's bytes in padded standard base64, and an optional `error` string.
  - `status` `0` is a read file, an empty one included; `2` is a missing file; any other status is a failed read with empty `data`.
  - A failed transport to one host fails only that host's rows.
  - Exit `0` only after every row is written.
  - Read each path as `cat` does, under the mailbox rule below.
- `watch-changes [--since GENERATION:SEQUENCE]` returns one JSON object on exit `0`. `since` echoes the requested position or is null. `position` is the provider's high-water mark taken before the mailbox read. The provider uses a new generation when its history restarts and increasing unsigned decimal sequence numbers within a generation.
  - Mail can start the report call two seconds before its ordinary recheck. The call has a two-second budget in the short pool. A call that exceeds this budget is unanswered. Mail takes the ordinary read when a usable report is still unavailable at the read decision.
  - Each kind has `complete`, `items` and `as_of`. One answer covers all repositories on the provider. `items` lists item identifiers and the watch only uses identifiers from its own fleet. A complete answer requires gap-free history since the requested position and an open connection to each covered worker that supplies heartbeats. A running tmux worker appears in every answer, including at the same position. Its name can appear in a complete answer and its heartbeat does not count toward `as_of`.
  - `as_of` is the oldest worker heartbeat the answer relies on, in Unix epoch seconds. If no heartbeat counts, `as_of` is the time of the answer. Engine heartbeats run every 15 seconds. The watch accepts `as_of` through age 35 seconds inclusive. A missing or future timestamp, a backwards clock or older heartbeat makes coverage unknown.
  - `mail` covers mail in both directions, including cursors and receipts. For example, `{"since":"a:41","position":"a:45","mail":{"complete":true,"items":["KEN-1"],"as_of":1769700000}}`. The same position and empty list can establish quiet mail when backed by a fresh heartbeat. A repeated answer must still cover the position the caller requested. The provider includes an event in flight on a subsequent call under a later sequence.
  - The first request, a changed generation, a gap or a lost worker connection returns incomplete coverage. A silent lost connection can take up to 35 seconds to detect. The next ordinary pass reads mail at the existing pace once coverage is unknown.
  - Exit `2` means the verb is absent. Another nonzero exit has empty stdout and one keyed stderr cause. An unavailable, incomplete, malformed, replayed or older answer leaves the ordinary reader in charge. A new complete answer resumes selecting workers. Wake and screen reads keep their own cadence and evidence.
- `status --item ID --harness claude|codex|pi|copilot`.
  - `running` on stdout while a process of the named harness of the item's lane runs, else `exited`, exit `0`, signalling nothing.
  - An item the host holds nothing of answers `exited`.
  - Exit `75` with `status-unowned item=ID` on stderr is a host whose sandbox for the item is not the lane's own.
  - With `--worktree`, `running` is followed by one line holding the absolute root proved by the running attempt. `exited` carries no root. If the provider cannot prove a root for a running attempt, it exits nonzero.
  - With the negotiated `--activity` option, `running` may be followed by `last_activity=SECONDS` (unsigned integer Unix epoch seconds), or `last_activity=unknown`. An omitted or unreadable activity field reads as unknown. `exited` carries no activity. Providers without the capability continue to answer the original process word. `--activity` and `--worktree` are mutually exclusive. Pi, Copilot and `status=none` have unknown activity.
- `stop --item ID --harness claude|codex|pi|copilot`.
  - Ends the named harness's processes of the item's lane and prints `stopped item=ID processes=COUNT`; `processes=0` where none ran.
  - Leaves the item worktree's validation runs running.
  - Exit `4` with `stop-worktree-removed item=ID` on stderr is an item whose own close-out removed its worktree.
  - Exit `75` with `stop-unowned item=ID` is an item whose sandbox the host does not hold for the lane.
  - Never type a shell command into the lane's session.
- `close --item ID [--merged] [--preserve-branch|--preserve-file] [--if-unstarted PROOF]`.
  - Ends the item's sandbox and removes its worktree.
  - Ends the item worktree's validation runs before removing the worktree.
  - Exit `0` is the provider's word that the sandbox ends, even where its teardown has yet to show in `list`. The close asks no `list` after it.
  - Exit `0` with `kept=PATH` on stdout names the archive of the lane's records. The file-preservation reply also names bundles as described below. With no records archive the runtime reads `kept=none`.
  - An item the host holds no sandbox for answers exit `0` with `closed=absent item=ID`.
  - Exit `3` with `close-refused path=PATH` on stderr or stdout refuses and keeps the checkout at `PATH`.
  - On exit `3`, the close record and reply carry `host_close: refused`, the `path` from the first `close-refused path=` line (stderr before stdout, `unknown` without one), and the bounded stderr `cause` described above. The close stays unconfirmed.
  - `--merged` is the caller's word that the item's pull request merged; a provider may then keep less of the archive, and every provider accepts the flag.
  - A provider that offers `--preserve-branch` runs `.agents/skills/worktree/scripts/worktree preserve-branch --checkout /path --item ID` from the repository that owns the checkout. It holds the same ownership lock through the proof and teardown. The command checks ancestry on the origin default branch first. A same-repository pull request for the checkout's branch that merged into the default branch with the exact tip as its head also proves the merge. `worktree preserve-branch --help` defines the merge-check exits and when the command must publish the tip to origin. A provider that needs the removal disposition can pass `--report-disposition` and read `worktree-preserve-disposition: merged|pushed|absent` on stderr.
  - SSH uses legacy preservation only when the new verb's help probe exits `1` with empty stdout and exactly one `worktree-command-unknown: preserve-branch` line on stderr. The legacy route requires one matching origin destination that resolves independently of the checkout and equivalent Git transport settings before it can send. An unproved origin gives `worktree-preserve-host-upgrade` and keeps the checkout. After a legacy push, SSH also reads back the exact tip from the owning checkout's trusted origin before teardown.
  - On a preservation request, exit `0` confirms closure only with one of these stdout lines: `preserved=SHA` with a 40- or 64-digit hexadecimal object ID, `preserved=absent` if the worktree was already absent, or `closed=absent item=ID` if the provider held no sandbox for the item. An exit `0` without that receipt leaves the close unconfirmed.
  - With `--preserve-file` the provider holds the item's teardown lock from the head read through sandbox deletion. It refuses while a harness runs, while a checkout holds uncommitted changes, or when it cannot read a branch, checkout or remote. It writes and verifies bundles on the overseer's control machine before deleting the sandbox. Each bundle contains commits that no remote holds. The provider keeps the sandbox if writing, downloading or verifying a bundle fails.
  - A file-preservation success names the item branch's head as `preserved=SHA`. Each `kept-sha256=HEX path=PATH` line identifies a bundle by path and 64-digit lowercase hexadecimal SHA-256. The first `kept=` line that names a path outside the bundle list names the records archive. With `preserved=SHA` and no bundles, a remote holds every commit. With `preserved=absent` the item has no worktree.
  - A failed bundle archive can give exit `1` with `archive-bundle-failed` on stderr. An unread head can give the exit-`75` refusal `close-preserve-failed` with `cause=head-unread`. Both keep the sandbox.
  - A preservation refusal keeps the worktree and disk. The SSH provider answers exit `3`. If mailbox settlement fails after Git removes the worktree, the SSH provider keeps its item marker, reports the held mailbox, and retries settlement on the next close before reporting success.
  - `--if-unstarted` requires the instance and generation from `ownership` and no admitted start. Under the same teardown lock the provider checks the proof, runs any requested preservation check, and releases the sandbox. On a changed proof it exits `75` with `close-proof-changed item=ID expected=P found=P2|none started=yes|no|unknown fix=lane-host-daytona ownership --item ID`. On a Fleet preservation refusal it exits `75` with `close-preserve-failed item=ID cause=C fix=REPAIR`. Either refusal keeps the sandbox.
- `archive-read BUNDLE`.
  - Takes the bundle path from the file-preservation reply. Exit `0` writes the bundle's bytes alone to stdout. Exit `1` reports the failure on stderr and may leave partial bytes on stdout. The caller checks the exit status and SHA-256 before it accepts a copy.
  - Fleet retains bundles for five days by default and removes them only after a snapshot holds them.
- `stop-sandbox --item ID` or `stop-sandbox --check --item ID`.
  - Stops the sandbox's compute and keeps its disk whole: worktree, harness session store, mailbox and `tmp`.
  - Print exactly `sandbox-stopped item=ID`, including when the sandbox is already down.
  - A provider with a teardown lock can refuse a stop at once if a stop, close or create already holds the item's lock. This request stops nothing. Exit nonzero and print `teardown-busy` on stderr, after any provider prefix, naming the holder's PID and verb. This reply is optional; providers without it remain valid.
  - `--check` changes nothing and prints `sandbox-stoppable item=ID` where the provider implements `stop-sandbox` and `start` for the item; a provider without the pair exits `2`.
  - A park ends a running harness before it stops compute.
- `start --item ID`.
  - Brings a sandbox `stop-sandbox` stopped back up on the same disk and prints `sandbox-started item=ID`, also for a sandbox already up, as a relaunch asks of one a close kept up.
  - `start` brings up compute without starting a harness. A relaunch asks `create --relaunch` for the target and prefix, then starts the harness through that prefix after any required admission. See [Launch on a provider](#launch-on-a-provider).
  - An item the host holds no sandbox for exits non-zero with `item-unknown item=ID` on stderr, after any provider prefix. The relaunch then asks `create` without `--relaunch` for a fresh sandbox.
- `admit --item ID --proof PROOF`.
  - Immediately before starting the harness, the launcher submits the proof from its own create or wait. The provider checks it under the teardown lock, records that the instance admitted a start, and returns exit `0` with `admit item=ID proof=P2` for the new generation.
  - A changed proof exits `75` with `admit-proof-changed item=ID expected=P found=P2|none fix=lane-host-daytona ownership --item ID`.
  - The opted-in prefix starts the harness only if `/home/dev/.fleet/admitted` holds the instance's current proof. A missing or stale marker exits `75` with `admission-missing item=ID proof=P`.
- `ownership --item ID`.
  - Reads the managed sandbox for the item through the provider's ownership checks, including the calling overseer's ownership. It changes nothing.
  - An owned sandbox answers exit `0` with an `ownership` line carrying `item=ID`, the labelled `repo=OWNER/REPO`, `proof=SANDBOX_ID.GEN`, `handed=yes|no`, and `started=no|yes|unknown`. A sandbox still awaiting handover or one that admitted a start also carries `since=UTC`. The runtime compares the item and repository with the lane record.
  - `started=no` proves that the sandbox never admitted a harness start. For a handed-over sandbox this requires `create --admission`. Any admitted start, including a session that has since exited, answers `started=yes`. A handover without admission answers `started=unknown`.
  - An absent sandbox answers exit `0` with `ownership-none item=ID`. A foreign sandbox answers exit `75` with `ownership-foreign item=ID`.
- `list`, no arguments.
  - One tab-separated row per host of this repository: `OWNER/REPO/ITEM`, state, age, name.
  - State `available` marks a host holding no item.
  - A provider can append fields.
  - No row for an item is a sandbox gone, and so is a row in a teardown state, `destroying` or `destroyed`, or in `exited`.
- `list --json`, optional, asked only of a `park=verb` host.
  - One JSON array of objects on stdout, exit `0`; exit `2` is a provider without the form.
  - A row's `label` is `OWNER/REPO/ITEM`, the plain row's first field.
  - A row carries `stop` only while the provider holds the sandbox stopped after the lane's harness ended: `{"at": UTC, "why": WORD}`, or `{"unreadable": TEXT}` where the provider cannot read its own record of the stop.
- `capture --item ID`.
  - Asked only of a `pane=verb` host.
  - Return the harness's visible screen as plain text on stdout with exit `0` on both tmux and Herdr. Preserve line breaks and trailing blanks for the screen judge.
  - A failed capture is an unreadable screen. The `status` verb supplies the process reading.
  - Fleet also offers `capture --history` as a separate plain-text read with exit `0`. Orch's launch and watch ask for the visible screen.
- `send --item ID --file PATH` or `send --item ID --key KEY`.
  - Asked only of a `pane=verb` host.
  - `--file`: type the text of `PATH`, a file on the control machine, into the harness and submit it.
  - `--key`: press the one key `KEY`; the runtime sends `C-c`.
  - Exit `0` only after delivery. The runtime never resends input after another status.
- `viewer-prefix --item ID`.
  - Optional, asked only of a `pane=verb` host.
  - One non-empty stdout line, exit `0`: the command that opens a person's viewer on the harness's session.
  - Exit `2`: no viewer.
- `validate --item ID --run-id RUN --commit SHA --source DIR --run-dir RUNDIR --into STAGE`, asked only of a `validate=verb` host that `ORCH_VALIDATE_HOST` names.
  - Runs the run the lane's start wrote at `RUNDIR` on the host, at `SHA`, the HEAD of the lane's worktree `DIR`. The lane's start resolved its proof and holds its stage; the host runs only its executor.
  - Each call takes one step of the unit: it prepares the unit, launches the host's copy of the run, or reads the run's state. It waits for no run inside the call.
  - Exit `3` with `state=preparing` on stdout is a unit still preparing: `step=tree` and `step=runtime` moved it a step, and `step=building` is a build still running. Exit `3` with `state=running` is a run still going. The caller asks again with the same arguments, at once after a step that moved the unit and after its poll otherwise.
  - Exit `0` is a run that ended. Its folder stands at `STAGE`, a folder the call creates on the control machine. The host removes its copy, and names on stderr one it could not remove.
  - On exits `0` and `3`, the SSH provider starts stdout with `host=TARGET`. The caller records that target as `host-target` alongside the host kind.
  - Exit `4` is a cancelled run or a run the host's runtime refused to launch, its cause on stderr. On a launch refusal the host removes the unit and names on stderr one it could not remove. The caller asks no more steps.
  - A launch that may have started a run keeps the unit, and the next call reads that run.
  - Preparing a unit first stops and removes the item's other units: a lane holds one run at a time, so another unit of its item is a run it no longer holds.
- `validate --item ID --run-id RUN --stop`.
  - Records cancellation under the run lock shared by stop and validation steps. The mark survives removal and prevents a late step from recreating or launching the unit.
  - Ends the unit's run on the host and removes the unit, then exits `0` with `stopped item=ID run-id=RUN` on stdout. If the unit is absent, the provider still records the cancellation mark. A missing clone prevents recording the mark and the stop fails.
  - A live runtime build claim keeps its source tree and the stop fails. A failed removal also leaves the unit owed. A later stop or preparation of another run retries cleanup.
  - The executor asks it at each end of the run it did not take from a clean hand-back: a recorded stop, a host that answered no call for the start's quiet time, a refused launch, a folder an earlier call staged, or a unit a hand-back kept.
  - A stop of the run by its directory (`validate stop --run-dir`), or a lane close's or a round recovery's stop of its worktree, asks it whatever holds the run, until the host has answered `stopped` once. Any other answer refuses the stop `stop-failed`. A lane close and a round recovery wait on that answer.
  - Such a stop asks the provider the stopping process's `ORCH_VALIDATE_HOST` names, and the item and run id the run's start recorded. The recorded target is for run reports.
  - `validate entry --stop --worktree DIR` reads its settings from the worktree, which the lane writes, so it asks no provider and refuses `stop-failed` for a host run its host may still hold.
  - Once the run has ended, `validate entry --stop --release-host --worktree DIR` releases it and asks no host: `host-released released=operator` with its stop's cause, which the run's log also names. A run that has not ended keeps the refusal.
- `accounts`, no arguments.
  - Optional.
  - One line per account the provider holds a credential for, in § Accounts rows.
  - Exit `2`: the verb is absent.

A provider puts no bytes of a file it carries, a credential among them, in an argument list or a diagnostic. The bytes travel on stdin.

A provider that confines transfers refuses paths outside its development root before attempting the transfer, including a probe of `/`. It exits `1` with `cat-path-outside-root` or `put-path-outside-root` as the first diagnostic key of its cause line, optionally after a provider name and `: `. Providers that support home-relative paths can serve the default account files in § Launch on a provider.

A provider refuses `cat`, `put` and `append` on a path under `tmp/lane-mail/` before reading or writing, with a status other than `2`, when its `tmp/lane-mail` or item directory is a symlink or not a directory, or the file is a symlink or not a regular file.

A provider that judges a Pi lane's session rows on the host runs `agent-runtime rows verdict --kind lane --file -` with the rows on stdin.

## Who calls each verb

- The launch (`launch-lane` request):
  - It asks `capabilities`; on a relaunch, `start` for a parked lane, and for any other one on a `park=verb` host `list`, then `start` where the list names the item's sandbox; then `create`, and `wait` after an accepted create.
  - An `admission=verb` host must admit the proof from that launch's create or wait before the window types the launch line or the detached launch runs the prefix. A refused or unread admission starts no harness.
  - It asks `cat` and `put` for the host files of § Launch on a provider and § Launch record.
  - On a `pane=verb` host it asks `status`, `capture`, `viewer-prefix` and, after a failure, `stop`. Under the `hc` launch host (`AGENT_RUNTIME_HOST=hc`) it asks no `viewer-prefix`.
- The watch observes lanes in flight. Reconciliation of a held Done close also reads `list` to check provider presence.
  - Mail batches reads under `<lane root>/tmp/lane-mail/<item>/` into one `read-many` per host. When a report is already ready at the ordinary read decision, Mail can skip a quiet mailbox it has read for that launch and root. A mail write after a healthy cut can be found on the next ordinary pass, 20 seconds later at the default cadence. Without a usable report, Mail reads the whole host at that decision. Startup and five-minute reconciliation also read the whole host.
  - The ordinary reader alone decides and announces. A pending mailbox, an unread directive, a failed publication reply or a busy provider keeps its ordinary read. Mail records report progress and each mailbox's pending work with the read result. A successful read settles only that mailbox.
  - Its lane duty asks `cat`, `touch`, `status` on a `status=verb` host and `capture` on a `pane=verb` host.
  - On each pass its lane duty asks `read-many` for the checkout and handoff files of an in-flight lane on a `files=verb` host when the lane has a usable recorded root.
  - Before a hosted relaunch it asks `stop`.
  - Each heartbeat asks `capabilities` of each provider host of an item's latest `running` or `stopped` record whose item no tracker read answered ended, and `list --json` of each such host that declares `park=verb`.
- The wake:
  - It asks `status` of a lane on a `pane=local`, `status=verb` host, and sends a `pane=verb` lane its line through `send --file`.
  - On a `files=verb` host for Claude Code, Codex or Copilot, it also reads `<root>/tmp/lane-mail/<item>/session-rows.jsonl` through `cat` and `touch`.
- `lane-mail` reads a hosted mailbox through `cat`, `touch` and `list`, and writes a hosted lane's mailbox through `append`.
  - A hosted peer send or ask asks `capabilities` before it writes. The validated `peer-mail=verb` declaration selects `peer-append`; a line with `files=verb` and no `peer-mail` selects legacy `append`.
  - Report a selected verb's failure on its own route, including exit `2`. Never retry it through the other verb.
- The close (`close-lane` and `close-owned-resources` requests), whose procedure is [lane-reach.md § Lane close](../references/lane-reach.md#lane-close):
  - It asks `stop`, `cat`, `list` and `close`. A park asks `stop-sandbox --check`, then `stop-sandbox`.
  - After `close --preserve-file` it uses `archive-read` to find and copy the bundle that holds the item branch at the preserved head.
  - A full close can ask `start` when a mailbox read fails and a `park=verb` provider lists its sandbox as stopped. If teardown does not complete, the close tries to restore stopped compute with `stop-sandbox`.
  - The reply when restoration fails and the `ownership` reads for failed launches and hosted `done` records are covered in [Lane reach § The answer](../references/lane-reach.md#the-answer).
  - A Copilot lane on a `pane=verb` host is first sent `C-c` and `/exit` through `send`.
  - A Copilot lane on a `pane=local` host gets them in its window after the close transition, then is asked `stop` and `status`.
- The account listing asks `accounts`.
- The fleet controller asks `no-change-round read-open` before binding an approved mirror's implementation round, `inspect` when verifying its receipt and `close` after matching that proof to the delegation and fleet approval.
- The executor of an admitted start that `validate entry --host` sent to the host asks `capabilities` at the start, then `validate`, one call at a time, until the host's run ends.

## Call bound

Every provider call except `capabilities` first takes a slot in one of two pools per home, shared by every overseer and checkout one user runs on the machine:

| Pool | Verbs | Cap | Wait |
|---|---|---|---|
| long | `create`, `wait`, `start`, `close`, `stop`, `stop-sandbox`, `validate` | `ORCH_LANE_HOST_MAX_CALLS` | `ORCH_LANE_HOST_BUSY_WAIT_SECS` |
| short | every other verb | `ORCH_LANE_HOST_SHORT_MAX_CALLS` | `ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS` |

[settings.md § Fleet lanes](../references/settings.md#fleet-lanes) holds the settings.

- A call waits up to its pool's wait for a free slot, then refuses `host-busy` and runs nothing.
- A launch's `create`, `wait` and `start` wait up to the call's own bound instead, then run the provider under that whole bound, so a slot freed late never shortens the provider's run.
- Through `orch-runtime host`, which gives no bound, every verb waits its pool's wait.

`validate` waits on no run inside its call, so its slot is held for one step: the call reads the run's state and returns, and its caller waits between calls with no slot taken.

## Launch on a provider

For the caller's launch sequence, see [lane-launch.md § Launch on a provider](../references/lane-launch.md#launch-on-a-provider).

## Launch record

`create` writes two records under the clone's common git directory, which the worktree's `.git` file names:

| Record | Holds |
|---|---|
| `lane-mail/<item in lower case>` | The worktree path, one line: the lane's root. |
| `lane-launch/<item in lower case>.json` | `runtime`, the absolute path of the orch runtime binary built for the clone's sources; `identity_file`, the absolute path of the record the prefix writes of the lane's process group. |

The orch turn end reads `identity_file` to know the lane is hosted.

The launch verifies, in order:

1. That `<path>/.git` names a linked worktree's git directory under `<clone>/.git/worktrees/`.
2. That the marker holds the worktree path, writing it through `put` where it does not.
3. That the launch fields record names an absolute `runtime`.

It then writes two records in the worktree's git directory through `put`, each holding the worktree path for a lane that is one and empty for any other:

| Record | Holds the path for |
|---|---|
| `lane-refresh` | A refresh lane. |
| `lane-read-only` | The worktree path when the request names `read_only: true` or the fleet record is read-only, empty otherwise. A standing writing fleet record keeps its touched paths and writing access for the next launch. `record-push` and the turn-end check read the worktree record ([lane-directive.md § A read-only launch](../references/lane-directive.md#a-read-only-launch)). |

A put of either that fails or never answers refuses the launch before the harness starts.

The first `append` that reaches the worktree makes its mailbox directory `tmp/lane-mail/<item>`.

## Accounts rows

The account listing asks `accounts` under `ORCH_LANE_HOST_ACCOUNTS_TIMEOUT_S` ([settings.md § Fleet lanes](../references/settings.md#fleet-lanes)). Each line is tab-separated `key=value` fields; the listing leaves out a line it cannot read, with a note.

| Field | Value |
|---|---|
| `account` | Required: the account the judge charges. This is the config directory `create --account` receives unless the row supplies a gateway placement. |
| `harness` | Required: `claude`, `codex`, `pi` or `copilot`. |
| `pool` | `gateway` for the Pi Vercel AI Gateway budget. |
| `status` | The listing's status word; `ok` when absent. |
| `detail` | The provider's text for the status, carried into the record as written. |
| `weekly-pct`, `model-pct`, `monthly-pct` | Whole numbers `0` to `100`. |
| `gateway-weekly-pct` | Whole percentage of the gateway budget spent, from `0` to `100`. |
| `gateway-weekly-resets` | The gateway budget's reset timestamp, when known. |
| `launch-account` | The real config directory a gateway lane's `create --account` receives. The provider supplies it only when it confirms the directory has no Copilot seat. |
| `session-5h-pct` | The 5-hour window as a whole number `0` to `100`. |
| `model-label` | The model window's label. |
| `weekly-resets`, `model-resets`, `monthly-resets`, `session-resets` | Each window's reset timestamp. |
| `observed-age` | Seconds since the provider read the figures, written as a whole number such as `observed-age=42`; a reader rounds a fraction up. A launch reads a figure too old to vouch for the room it shows as no room. |
| `unified-status` | Anthropic's admission word on a Claude row: `allowed`, `allowed_warning` or `rejected`. `rejected` reads the account walled whatever its figures; any other word changes nothing. |
| `plan-ends`, `reserved`, `seat` | Words the judge reads whatever the figures: the plan's end, a reservation, and `seat=1` for an account an overseer or Jarvis session holds on any machine. |
| `lanes` | Optional whole number of live lane sessions the host runs on the account across every repository, including `0` when none run. |
| `credit-limit`, `credit-spent`, `credit-remaining`, `credit-expires` | A Pi API grant. |
| `credit-remaining`, `credit-available`, `credit-overage-limit-reached`, `credit-spend-control-reached` | A Codex credit. |

- A `harness=claude` row with no `session-5h-pct` whose `model-pct` has no `model-label` states its 5-hour window there, with `model-resets` its reset. Fleet's line takes that form until it names the window.
- Each placement decision asks `accounts` once per provider for current occupancy. The roster and usage-only reads can serve the cached response.
- The judge charges the larger of `lanes` and the local count from fleet state and recorded workers. Provider lanes beyond the local count, other repositories' lanes, have no start time and count as spenders at the usage sample for projection. For one usage sample after another repository's burst of launches, the repositories that did not launch read more room than the account has. A missing or unread count leaves the local count in place and the pick record says `cross_repo_lanes: unread`.
- An explicit local placement uses the local account's usage. It carries the configured provider's occupancy and any confirmed plan end for that same account when available.
- A replacement leaves out the incumbent from the provider total only when the same host reports a current count for its recorded account and confirms the incumbent runs.
- When a local launch or running controller's account check measures a declared Claude token, that token's windows and refusals govern that account. The provider's account-wide words still apply.
- For each remaining local and provider pair, the provider's 5-hour window, with its reset and observation age, stands over the chosen reading when it is fuller and its reset is ahead.
- When a Claude pick specifies a model and compares paired usage rows, a provider reading with no window for that model yields to an `ok` local figure with any model window. If the measured provider's shared windows stand instead, the record carries `scope: unread`. A lone provider row keeps its usage record as read.
- Only `ok` and `rate_limited` rows can carry measured usage. A row whose usage read backs off says `rate_limited`, with its last reading's percentages while that reading is fresh.
- A `plan_ended` row bars a pick without a reset. A provider's confirmed end applies even when the pick uses local usage. A later provider answer clears that provider's recorded end when the same account answers successfully with usage.
- A `detail` starting `api-credit-` marks a Pi row as an API grant.
- A Pi API grant sits on a `harness=pi` row with no `monthly-pct`: all four fields together, dollars as non-negative decimals with at most two places, a limit above zero, the expiry a timestamp.
- A Codex credit sits on a `harness=codex` row: all four fields together, the balance a non-negative decimal, each flag `1` or `0`.
- A credit field on any other row makes the line unreadable.
- A `harness=pi` row with `monthly-pct` is a Copilot pool; its `account` is the Pi root that a Pi lane on that pool receives as `create --account`.
- A `harness=pi` row with `pool=gateway` measures a weekly Vercel AI Gateway budget. Set `account=vercel-ai-gateway`. Use `100` when the budget is spent and at most `99` when it has headroom. If the budget read fails, report its status and detail with no percentage. The gateway fields keep older readers from treating the budget as another Pi pool's usage. When `launch-account` is absent, a gateway launch refuses before `create`. The lane record continues to charge the gateway budget.
- A provider can append fields.

## Static SSH provider

`scripts/lane-host-ssh` binds each item to one SSH target and clone from a JSON inventory. `lane-host-ssh --help` is its contract: the inventory, the account files, the host preparation, and what each verb does. It lacks `wait`, `capture`, `send`, `viewer-prefix`, `stop-sandbox`, `start` and `accounts`, so a park on it refuses.

- Every verb that brings the clone up to date runs the clone's orch and agent-runtime setups right after that update: `create` on a create, a reuse and a relaunch alike, and `close` after it refreshes the clone. No runtime call after an update comes before the setup for the tree it runs in.
- A host with no Rust toolchain holds the orch runtime and agent-runtime binaries in the setup cache (`AGENT_RUNTIME_CACHE`).
- `close` exits `3` on changes it cannot save as render drift. Check and preserve needed files before asking it to close.
- Static SSH declares `peer-mail=verb`, `session-rows=verb` and `worktree-status=verb`. The row window carries at most 1 MiB of file bytes. On Linux, worktree proof compares the owned worktree to the recorded leader's working directory in procfs. On other hosts, it compares the device and inode numbers from `lsof` for the leader's cwd and `stat` for the owned worktree. It then rechecks the leader's identity.
- For peer mail, reserve one inventory row with `item` set to `overseer`, `target` set to the recipient's SSH alias and `clone` set to the absolute path of its main checkout with mailbox and agent-runtime installed. The sender passes that same path as `peer-append --repo`. Keep the `repo` field equal to the inventory's repository, including when the recipient checkout belongs to a different repository. The existing absolute `account` field is required by the inventory and peer mail does not use it.
- The `overseer` row serves `peer-append`, `touch`, and `cat` and `read-many` for files directly in that checkout's overseer mailbox directory. Reads outside the directory fail with status `1`. The row is omitted from lane listings.
- For validation units, reserve one inventory row with `item` set to `validation`, `target` set to the host and `clone` set to a clone of the repository that no lane row names. Keep the `repo` field equal to the inventory's repository, and set the absolute `account` field the inventory requires, which `validate` does not use. `validate` runs every item's unit on that row, in a detached worktree under `<clone>/tmp/validate-host/`. Without the row, `validate` exits `1` with `item-unconfigured item=validation`.
- A unit runs the orch runtime its own tree builds, through that tree's `setup --detach`, never the clone's.

### Worker assignments

Inventory rows use `mode: static` by default. A row with `mode: worker` supplies `repo`, `item` and `target`. Worker rows refuse before SSH with `worker-mode-disabled`. Batched reads return a failed row for each worker item, and listings omit worker rows. Static rows can share the same inventory.

The host-local `scripts/lane-host-worker` entry reserves and releases an assignment. Host enrollment supplies its absolute state directory, worker UID, repository and installed Git and agent-runtime executables. Run the entry under the enrolled non-root UID. The state directory is private to the provider and outside the checkout. The trusted host launcher owns these arguments.

- `create` binds the item to its assignment generation before creating a private Git directory with the enrolled HTTPS origin. A failed initialization keeps the reservation so the same generation can retry. A successful repeat uses the same directory. Different generations cannot replace a live reservation.
- The host-local `exec -- PROGRAM [ARG...]` form runs an assignment's workloads. It requires a prepared assignment, an enrolled `--image` directory and an absolute installed `--bwrap` executable. The trusted host launcher supplies a curated runtime image outside the provider state directory. Stdin, stdout and stderr must all be nonterminal streams.
- `status` reads the assignment and, where present, the group recorded by agent-runtime. `stop` confirms the group through the installed agent-runtime. An unconfirmed stop holds the assignment and prevents reuse.
- `close` confirms stop before releasing the assignment, even when its checkout has already gone. A close that stopped its group and then lost its reply can finish releasing the same assignment.

Both `exec` and `task-launch` pass the assignment to `agent-runtime process lead --worker-view`. The group record stays outside the view. Linux Bubblewrap starts the command with the runtime image mounted read-only, the assignment at `/workspace`, a fresh runtime directory, temporary directory and process table, and private network and IPC namespaces. The command receives only the sandbox's explicit environment and standard streams. A missing wrapper or a refused namespace ends the operation before the workload runs.

Host enrollment may supply `--fleet-export`, `--fleet-publisher-uid` and `--github-kit` together. The trusted launcher repeats all enrollment options, including these three, on each bound lifecycle call. The export path ends in the assigned repository's lower-case `owner/repo` and contains a publisher-owned regular `token` file. The provider pins the stable directory's device and inode in its private assignment record. It checks canonical ancestors for worker write authority and uses the same export for an installation-repository probe and authenticated Git fetch with hooks disabled. The host kit contains `native/git`, `native/gh`, `native/git-core/`, the GitHub package's `scripts/`, `exec/git-remote-http` and `exec/git-remote-https` links to the Git dispatcher, and `ca.pem`.

The provider reports installation probe failures under `worker-github-probe`, including unreadable replies and a repository scope mismatch. A failed fetch reports `bootstrap-fetch-failed` with cause `TimeoutExpired` at the deadline, an OS error class such as `FileNotFoundError` on launch, an allowlisted dispatcher refusal key, `exit-N` for a failed exit status, or `signal-N` for signal termination.

`status`, `stop` and `close` match the recorded enrollment. Only `close` releases the assignment's checkout, process, config directory and reservation, after confirmed stop. It preserves the Fleet export, the enrolled sign-in and other assignments, even when the checkout has gone.

A Fleet-bound or seat-bound workload starts only under `--worker-network`, the root launcher's qualified Fleet route, which serves foreground `exec`. Without that route, `exec` refuses a bound assignment with `worker-mode-disabled` before invoking the runtime. `task-launch` checks the request first, then refuses every bound task the same way. The SSH worker route keeps the same refusal.

On that route the provider passes the grant it checked to the runtime as one `--worker-grant` argument. The grant lists the host directories to bind under `/run` with their pinned device and inode, private directories, the entries ahead of the base `PATH`, the variables that name them, and for a seat its harness and point. The runtime binds them as listed and names the seat point by that harness's config variable. The ordinary worker view takes no grant.

For a Fleet-bound workload, the grant binds the pinned export read-only at `/run/kendex-fleet` and a private gh directory at `/run/kendex-gh`. The runtime image supplies the GitHub kit at `/opt/kendex/github`. The provider checks the image kit with the same member list as the host kit, resolving its links as the image resolves them, and refuses an incomplete kit with `worker-github-kit`. The grant puts the kit's `scripts/lane-bin` first on `PATH` and sets the dispatch variables `scripts/lane-bin/git` reads, with the token at `/run/kendex-fleet/token`. Git and gh trust the kit's `ca.pem`. Each Git and gh call reads the current token, so a token Fleet replaces in the stable export reaches the running workload.

Host enrollment may also supply `--seat-harness` and `--seat-dir` together for one Claude, Codex, Copilot or Pi sign-in. A seat reaches a workload only on Fleet's qualified route, which needs the three Fleet options. Each verb checks the Fleet options before the seat. A partial set of the three Fleet options refuses `worker-github-arguments`. A seat enrolled without any of them refuses `worker-seat-arguments`. On the qualified route, `exec --worker-network` without `--fleet-export` refuses earlier, with `worker-network-unavailable cause=enrollment`. The canonical config directory ends in `PROVIDER/HARNESS/SEAT`, where `PROVIDER` is the identity the absent task status returns. Its parent directories exclude worker write authority. The seat belongs to the enrolled worker UID and has mode 0700. The provider pins the seat directory in the assignment record. Under the pool lease, a second live assignment cannot reserve the same path or directory, and `create` refuses it with `worker-seat-in-use`. A task request's harness must match its enrolled seat, else `worker-seat-harness`.

Each seat-bound assignment gets its own config directory in the provider state directory. The first launch stages only the native sign-in file through agent-runtime's hidden `process worker-seat`. The grant binds the directory at `/run/kendex-seat`, and the runtime sets only the enrolled harness's native config variable. Later launches of the same assignment reuse the directory. Each Claude launch stages the enrolled file again there.

For Claude, the grant binds the directory read-only. The file holds the access token, expiry and supported metadata for Claude Code 2.1.337, with no refresh token. Each launch takes the account's credentials lock, `.lanes-refresh.lock` in the enrolled seat directory. agent-runtime's renewal holds that lock from its due check through the renewed file's write. Under the lock, the provider registers the assignment as `.fenced-assignments/ITEM.GENERATION` in the enrolled seat directory, naming its group record. Before staging the enrolled file's current token, a relaunch requires the previous group to read gone. After staging succeeds, the provider clears the old group record before releasing the lock, so renewal waits for agent-runtime to record the new group. The renewal sends its refresh grant only once each registered assignment has a group record and its group reads gone. A staging that fails on the assignment's first launch removes the registration. `stop`, and `close` through it, remove the registration after confirmed stop, since a stopped assignment never launches again. At `close`, the provider discards the staged directory after confirmed stop and leaves the enrolled sign-in file unchanged. When the directory exists, the reply adds `seat: {"returned": false, "cause": "write-back-disabled"}`. A Claude assignment staged under the previous writable contract refuses launch with `seat-view-legacy`. Close it before creating a replacement.

For other harnesses, the grant binds the directory writable so native refresh carries between launches. The assignment record keeps the copied file's name and SHA-256 digest. At `close`, after confirmed stop, the same command checks the directory's sign-in file and copies it back only while the enrolled file still matches that digest. The provider then removes the directory. A close that found the directory adds `seat` to its reply: `{"returned": true}`, or `{"returned": false, "cause": C}` when the enrolled file stayed unchanged. The cause is `sign-in-changed` for an enrolled file replaced, rewritten or removed since the copy-in, or a seat refusal cause below for a missing or untrusted copy or a changed enrolled seat. The close still releases the assignment. No other file crosses between assignments.

Seat refusals carry `worker-seat-untrusted` with a cause: `seat-parent-missing`, `seat-parent-not-canonical` or `seat-parent-writable` for the seat's parent path, `seat-directory`, `seat-replaced`, `seat-view`, `seat-view-legacy`, `sign-in-missing` for an enrolled seat without its native sign-in file, or `sign-in-untrusted`. A Claude launch refuses `worker-seat-renewing`, with no cause, while a renewal holds the account's credentials lock. The assignment stays prepared, so retry the launch once the renewal ends. Export refusals carry `worker-github-export` with `export-missing`, `export-not-canonical` or `export-writable` for the export path, `export-owner`, `export-replaced`, `token-missing` or `token-untrusted`.

Claude sign-in staging refuses with `worker-seat-unconfirmed cause=runtime-usage` when the enrolled agent-runtime rejects `--access-only` with a usage exit and no protocol reply. Check that the enrolled executable supports `process worker-seat --access-only` and update it if needed. The provider does not retry without the flag.

The in-view gate checks the exact mounts and variables the grant lists, including each mount's access mode and pinned identity. A replaced directory or any other mount or variable refuses release with `worker-network-unavailable` before the workload starts.

A gate that cannot read the contract the host's agent-runtime gives it writes `worker-network-unavailable cause=gate-contract` to its proof pipe. The provider reads the same cause from a usage exit with no frame. That exit comes from an agent-runtime older than the contract the provider sends: the host's enrolled agent-runtime, which the start runs as `process lead`, or an image gate whose argument parser reads the contract. A retry cannot succeed. Update the host's enrolled agent-runtime, then re-enroll the worker image with an agent-runtime as current as the host's. Any other start that ends without a proof frame, or with a malformed or oversized one, refuses with `cause=view-unconfirmed`.

#### Worker tasks

Jarvis uses `lane-host-ssh task launch|status|result|close --item ROW --task-id ID --assignment GENERATION [--provider IDENTITY]`. This command refuses on static rows. It refuses worker rows before SSH while activation is disabled.

The trusted local entry takes `task-launch`, `task-status`, `task-result` and `task-close` with the task id as its item. A task reserves one launch per generation. Enrollment supplies `--image`, `--bwrap` and `--task-program` for launch. The program is an absolute path inside the image. Agent-runtime starts it inside the assignment, with `/workspace/task` as its argument. It reads `task.md`, `inputs/` and `request.json` under that directory and writes `/workspace/result`.

- A successful operation returns one JSON object with protocol `worker-task-v1`, its item, assignment, provider identity, limit in bytes and state. Jarvis pins the provider identity from the initial absent status. The host-side entry checks that identity before reading or changing a bound assignment. `starting` reports a live group without confirmed workload entry. If the recorded process group is gone while the assignment is still in a startup phase without a stored outcome, status and launch replay return `task-exit-unconfirmed` with cause `process-group-gone`. In that state, result retrieval returns `task-result-not-ready`. Retry status or cancel the same assignment. Native readiness is a separate check.
- Agent-runtime gives Bubblewrap a private status pipe that Bubblewrap closes in its child. Bubblewrap's terminal record confirms that setup reached the exec boundary. After reserving startup, the assignment stores a keyed `refusal` with any available safe cause if startup fails or terminal proof is missing. Status, result and launch retries read that stored refusal while the assignment is in the refused state. Workload output stays off the status pipe and controller replies.
- Launch reads a JSON request of at most the reported limit. The request has string fields `harness`, `model`, `effort` and `brief`, and an `inputs` array of objects with `name` and `data`. The brief and input data are base64. Input names are unique file names.
- Result requires a confirmed successful exit. It returns state `result` and base64 `data` from the assigned regular result file. The decoded bytes are at most the reported limit. Close confirms stop through agent-runtime before releasing the assignment.

## Test provider

`tests/fixtures/lane-host` implements the protocol with fixed answers and a call log, for suites that run without SSH or a provider account.
