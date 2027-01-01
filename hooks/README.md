# hooks

The catalog's hooks, one script each. `crates/core/tests/hooks_readme.rs` renders this file from each hook's frontmatter, and fails when the committed file differs. The tools a hook does not run on, each with its reason, are on its package page and in `kendex show hook <name>` and `kendex index --json`.

- `block-argv-kill`: Stops a command that kills processes by name, which on a machine running several agents stops every lane using that tool; inside tmux, a tmux stop that names no socket; and inside an engine terminal, an `hc server stop` or `restart` that names no other core. The last two can act on the server or core your own session runs on, so the refusal asks you to name the one you started, and for a kill by name to have the process owner stop the process.
- `block-bare-cd`: Stops a command whose whole line is a `cd`; a `cd` line inside a here-document body passes. Where the shell stays open between tool calls, that moves every later command with it.
- `block-repo-copy`: Stops a copy of a repository's `.git` folder or build output into a temporary folder, which can fill the disk. Suggests reading the source where it sits instead.
- `block-unsafe-rm`: Stops plain rm on shared directory roots, their direct globs or child paths with . or .. segments, and paths that start with a variable that may be empty. The refusal gives a safe cleanup pattern.
- `claude-attention`: Rings the terminal bell when Claude needs permission in an inactive tmux pane. Requires Python 3 and limits this bundle to one alert per 10 seconds.
- `claude-question-attention`: Adds question alerts to claude-attention using the same inactive-pane filter and cooldown. Requires its permission hook beside it.
- `cloud-git-hooks`: Arms the repository's git checks when a Claude Code cloud session starts or resumes. Local sessions do nothing; an installation gap is reported to the agent.
- `command-safety`: Refuses commands that `cat` the private environment file or print the whole environment, pipe or feed a download into a shell, upload to a host the project has not listed, push to a remote the repository does not have, or match the project's configured deny pattern. The owner allows one exact download, upload or push by starting the session with it in COMMAND_SAFETY_OWNER_COMMAND.
- `critical-path-deny`: In an unattended orch lane, answers Claude Code's prompt to confirm a risky removal with an immediate deny, so the lane is not left waiting, and tells the agent how to rewrite the command.
- `dev-stop-check`: Stops a coding agent from finishing while the validation run it started is still going, and hands it the command that waits for the verdict.
- `doc-drift-check`: Retired. Runs no check; `kendex remove doc-drift-check --scope project --sweep` removes it and its files.
- `docs-writing-bash-note`: Reminds Claude Code of the docs-writing rules when it changes tracked Markdown through Bash. Every call remains allowed.
- `docs-writing-note`: Points the assistant at the docs-writing rules and example for the first Markdown file it edits in a session. Deleted files need no reminder, and every edit remains allowed.
- `jarvis-memory-note`: Reminds the assistant to read the note guidance when it edits memory. Every edit remains allowed.
- `lane-mail-check`: Hands a lane its overseer's unread mail at its turn end, and holds the turn end once when the lane is due to hand its work to a fresh session or has reported nothing since its previous turn end. Holds the fleet overseer's turn end at its own handoff marks and while nothing is set to wake it.
- `lane-mail-compact`: Marks a Copilot lane or overseer for handoff when Copilot starts compacting it automatically before its context reading could hand it off, so its next turn end holds it until it hands the work to a fresh session.
- `lane-mail-deliver`: Hands a working lane the messages its overseer sent as soon as a tool call finishes, and the notes another repository's overseer sent to the one session the checkout's fleet record names. It also tells the session running the fleet, at its next tool call, that it has used enough of its context to hand over.
- `lane-mail-halt`: Stops a lane at its next tool call when its overseer sends a halt, until the lane reads it, and refuses the harness question tool in a lane, naming lane mail as the route.
- `lane-mail-model-switch`: Delivers Claude model-switch events to the existing lane self-check.
- `lane-mail-prompt`: Hands a Claude Code, Codex or Copilot CLI lane the messages its overseer sent with each prompt, and peer notes to the session the fleet record names.
- `lane-mail-start`: Hands a Copilot lane the messages its overseer sent as soon as its session starts, and the notes another repository's overseer sent to the one session the checkout's fleet record names.
- `pre-commit-check`: Stops options that skip armed commit checks and bypass commits after a hook-path change in the same command. Missing setup or an unavailable reader produces a notice with the responsible owner.
- `reviewer-read-only`: Stops a cooperating reviewer's edits, commits, pushes, Git commands that discard work, and ordinary `rm` or `git rm` deletes in a work tree; lets it write its review report.
- `reviewer-stop-check`: Stops a reviewer agent from finishing while the worktree it reviewed still holds files it left behind.
- `session-drift-check`: Tells a coding agent at the start of a session which installed packages no longer match their source, and what to run about it. A lane gets the install rule instead of kendex fix advice, and a lane launched to refresh gets the whole report.
- `session-end-row`: Writes down that a session ended, so a fleet's overseer that exits is seen to have exited without anyone reading its screen.
- `session-start-row`: Writes down that a session started, and on which account and model, so the fleet's overseer is judged from what its harness said rather than from its screen.
- `stop-failure-row`: Writes down that a turn stopped on an error such as a usage limit, so a fleet's overseer that hits its limit is seen to be stuck without anyone reading its screen.
- `task-completed-check`: Runs clippy before a task is marked complete whenever Rust files changed, and refuses the completion with the first errors it found.
- `ux-copy-note`: Reminds the assistant of the UX copy guide on the first project edit, skipping tests and most documentation while including legal files such as terms and privacy policies. In Claude Code, a shell command can also trigger the reminder if the checkout already has a tracked edit.
- `worktree-prompt-claim`: Blocks Claude prompts when a required worktree claim fails.
- `worktree-session-claim`: Claims a git worktree the worktree skill created or adopted for the worktree session guard when a session starts in it.
