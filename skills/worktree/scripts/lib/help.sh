#!/bin/bash
# Help text lives in these functions, printed through quoted heredocs so no
# variable, command substitution, or backtick in the text ever expands — help
# is inert documentation, never code.
print_worktree_usage() {
  worktree_message help commands
  cat <<'EOF'
Usage: worktree <command> [ID|/path] [options]

Portable git worktree manager. Worktrees live outside the repo root at
<parent-of-checkout>/.worktrees/<checkout-name>/<id>; WORKTREE_BASE_DIR
overrides the parent directory. A hosted lane's worktree lives elsewhere
(create --help, --hosted).

Commands:
  create ID        Claim a new issue worktree. Refuses implicit reuse when a
                   worktree, branch, or PR already exists (create --help)
  restack ACTION   Guardedly continue, skip, or abort a tool-created paused
                   restack (restack --help)
  recover-park ID|PATH SHA
                   Save and retire a GitHub park commit rebuilt locally
                   (recover-park --help)
  list             List all worktrees
  remove ID|PATH   Remove a worktree, clean symlinks, prune its branch
                   (remove --help)
  cleanup          Remove worktrees whose branches are merged (cleanup --help)
  path ID          Print the worktree path for an issue ID
  path --hosted    Print the one path a hosted lane's worktree takes
  exists ID        Check whether a worktree exists for an issue ID
  merged ID        Print the commit the issue tree's pull request merged as
  preserve-branch --checkout /path --item ID
                   Prove the checkout's tip is merged or publish it to origin
  release-branches ID
                   Delete the origin branches named for an ended item whose
                   work the default branch holds (release-branches --help)
  check            Pre-create git state check of the MAIN checkout (JSON:
                   uncommitted, unpushed); takes no arguments. A default
                   branch only origin holds has nothing unpushed; one
                   neither holds, or one git cannot compare with origin,
                   refuses (worktree-unpushed-unreadable)
  push [ID|PATH]   Push the worktree branch, rebasing it where the base needs
                   it (push --help)
  publication-target PATH MODE
                   Report the bound base and publication expectation as JSON
  fix-links        Restore configured symlinks in a worktree (fix-links --help)
  repair-links     Git-hook-driven variant of fix-links that never destroys
                   untracked data (fix-links --help)
  codex-setup | codex-branch | codex-cleanup
                   Codex Desktop app-created worktree hooks
  claude-setup | claude-cleanup
                   Claude Code WorktreeCreate and WorktreeRemove hooks

Each mutating command's full contract is its own --help.

Path arguments and canonicalization:
  The project root resolves via git rev-parse (at any depth, inside worktrees
  too). Issue IDs that derive paths must match [A-Za-z0-9][A-Za-z0-9._-]* and
  must not contain '..'. Issue-ID resolution prefers the configured base dir,
  then the worktree registered for the issue branch, then a hosted tree that
  records the issue (create --help, --hosted); there is no auto-migration.
  Path comparisons are canonical (physical, symlink-resolved on both sides).
  Direct path arguments for mutating commands must be registered worktrees of
  this repository's common Git directory: fix-links, codex-setup,
  codex-branch, claude-setup, and remove refuse the main checkout and foreign
  worktrees. Codex app-created worktrees are registered git
  worktrees and are accepted even outside WORKTREE_BASE_DIR.

Configuration (loaded lowest to highest: kendex.settings.toml [env], then
.kendex/settings.toml [env], then .env.local — later wins, and explicit
parent environment beats every project file; use .env.local for secrets or
personal overrides):
  WORKTREE_BASE_DIR           Parent directory for created worktrees. Relative
                              paths resolve from the main checkout; absolute
                              paths and ~ are used as-is. Default:
                              ../.worktrees/<checkout-name>, an external
                              per-repo sibling dir. Do not point it inside the
                              repo root.
  WORKTREE_HOSTED_NAME        The last segment of the path create --hosted
                              gives a new worktree (create --help); one path
                              segment in the issue-ID alphabet. Default: lane.
  WORKTREE_DEFAULT_BRANCH     Default branch name. Unset: the repository's
                              default branch on GitHub, read through the
                              github skill. git's record of origin's HEAD
                              answers instead for a checkout with no GitHub
                              repository, where the github skill is not
                              installed, and after a failed GitHub read,
                              which warns first
                              (worktree-default-branch-unreadable). Where git
                              holds no record a command that reads the
                              branch refuses
                              (worktree-default-branch-unknown); set this
                              to name the branch.
  WORKTREE_SYMLINKS           Space-separated paths symlinked from the main
                              checkout into each worktree. Point entries at
                              untracked runtime paths (an entry that shadows
                              tracked files is linked per child instead — see
                              fix-links --help). Include .env.local where
                              worktrees share local settings. A sandboxed orch
                              lane that works a Linear item needs it, else it
                              refuses lane-settings-unlinked. fix-links links
                              it into a worktree that already exists.
  WORKTREE_RELATIVE_SYMLINKS  Space-separated path=target symlinks created
                              inside each worktree; relative targets resolve
                              from the link location.
  WORKTREE_COPIES             Space-separated files copied only from the main
                              checkout when neither checkout's Git index owns
                              them. Git-owned files stay with their checkout.
  WORKTREE_MKDIRS             Space-separated directories created inside each
                              worktree with mkdir -p (gitignored scratch dirs
                              such as tmp).
  WORKTREE_SETUP_CMD          Optional Bash command run after file and Git setup
                              in create and app setup hooks (Dependencies below).
  BOT_NAME / BOT_EMAIL        git identity for worktree commits
  BOT_SIGNING_KEY             SSH signing key path
  BOT_REMOTE_NAME             Remote name for push (default: origin)
  BOT_REMOTE_URL              URL for the bot remote (added on create if set)

Same-checkout setup:
  Setup does nothing when the checkout is both the source and the destination,
  as in a standalone clone or the main checkout: every configured entry would
  act on its own source.

GitHub reads:
  Each gh read (the default branch, pull-request ownership, merge proof, --pr
  heads and the base policy) takes GH_TOKEN, else GITHUB_TOKEN, a 1Password
  reference resolved, else gh's keyring login. GH_BOT_TOKEN is never a read
  credential. A GH_TOKEN or GITHUB_TOKEN GitHub refuses yields to a working gh
  keyring login, recorded as worktree-github-auth with fallback=keyring; the
  base policy read, which orch's base-freshness shares, yields alike and
  records nothing. With no login to yield to, the token stays and the read
  fails with gh's reason: a merge lookup then reports
  worktree-merge-unverified, never a not-merged answer. The choice holds for
  the gh reads alone: a setup command and a hook of a local git command see
  the caller's GH_TOKEN and GITHUB_TOKEN. A hook of a fetch or push sees the
  credential the HTTPS fallback chose for that call.

Setup-path hardening:
  Configured setup paths (WORKTREE_SYMLINKS, WORKTREE_COPIES, WORKTREE_MKDIRS,
  and the path side of WORKTREE_RELATIVE_SYMLINKS) must be worktree-relative
  literal paths without '.', '..', absolute, backslash, or shell glob
  metacharacter components (*, ?, [, ]). A configured symlink path cannot also
  be, contain, or parent another configured setup path. Existing symlink
  parents are rejected before writes. Copy and mkdir destinations also reject
  leaf symlinks. File and relative-symlink destinations may replace an
  existing leaf symlink or file without following it, but refuse a real
  directory leaf.

Dependencies:
  WORKTREE_SETUP_CMD is an optional Bash command string, run once per create
  or app setup attempt in the physical worktree root after links, copies,
  directories and Git configuration. Empty or unset runs nothing. It uses
  the github skill's bounded runner and requires Perl. Its bound is 3600
  seconds; stdin is closed, and its output goes to stderr. The command must
  finish its work before it exits and must not start detached services.
  A nonzero status refuses setup with worktree-setup-command-failed naming
  the path and status; create exits 1 without printing a path. Missing runner
  support refuses with worktree-setup-command-unavailable. The worktree,
  branch and partial output stay for repair and retry through create --reuse
  or the app setup hook. Dirty reuse also retries it without rebasing.
  --no-checkout, fix-links, repair-links, codex-branch and standalone restack
  recovery run no setup command. A reuse that materializes a claim runs it.
  For pnpm and Next.js, remove node_modules from WORKTREE_SYMLINKS and set
  WORKTREE_SETUP_CMD, for example to pnpm install --frozen-lockfile. pnpm
  hard-links packages from its store into each private worktree install.
  Without this setting no worktree command runs a package-manager install.
  An npm project can install in main and link its node_modules. On a
  hosted lane the host provider's create owns that install in its clone:
  orch's lane-host-ssh runs it for a static SSH host, and orch requires
  the step of no other host provider. pnpm
  (ERR_PNPM_UNSAFE_MODULES_DIR) and Turbopack ("Symlink node_modules is
  invalid, it points out of the filesystem root") refuse a node_modules
  resolving outside the project root, so a pnpm or Next.js project leaves it
  out and installs in each worktree, where pnpm hard-links from its store.
  A configured
  node_modules entry beside a worktree package.json always warns when its
  source is missing; a root package.json with nothing linked warns wherever
  links are set up, but not from repair-links. Setup also warns when it links
  node_modules, including an existing link. Do not run npm ci in a worktree
  whose node_modules is linked: it empties main's node_modules before replacing
  the link with a private install. Main and every other linked worktree lose
  their dependencies. npm install there removes the link and installs locally,
  leaving main intact. To keep a private install, remove its node_modules path
  from WORKTREE_SYMLINKS. Otherwise setup restores the link and removes the
  private install. Setup removes a dropped entry's recorded link only when
  it still points at main's copy. Real paths and foreign links stay in place.
  Keep the link only for projects that accept it.
  Limitation: linked node_modules
  resolves pnpm workspace dependencies (workspace:/link:) to main's source, so
  a worktree's checks see main's copy of sibling packages.

Session guard:
  create never claims an ownership lease — a fresh worktree is unclaimed, and
  claiming is the calling workflow's job. The lease is a native git worktree
  lock managed by worktree-session-guard (see its --help for the probe,
  release, sweep, and exit-code contract).
EOF
}

print_recover_park_help() {
  worktree_message help recover-park
  cat <<'EOF'
Usage: worktree recover-park <ID|/path> <full-park-sha>

Recover a rebuilt park commit when create --restack refuses with
worktree-restack-remote-uncontained. Pass the full SHA from that refusal.
The park commit's predecessor must be on the checked-out branch's
first-parent line or a direct parent of a commit on it. The head must hold
every path the park commit changed exactly as the park left it: content,
mode and type. A parked file edited again after its rebuild is refused.
Origin must be one GitHub repository with no open PR for the branch.
The github skill is required. Exit 75 means activity or a session lease
holds the worktree.
Creating the recovery ref requires a gh credential with contents-write access.

The command saves recovery/<branch>-park-<short-sha> on GitHub, reads it
back, then retires the original remote branch under a lease on the supplied
SHA. The local branch stays in place. After success, run create --restack
and push for the item. A failed retirement can leave the saved branch on
GitHub. A retry can use the same saved ref when it still points at the park
commit.
EOF
}

print_restack_help() {
  worktree_message help restack
  cat <<'EOF'
Usage: worktree restack continue [ID|/path] [--report-disposition]
       worktree restack skip|abort [ID|/path]

Control a tool-created paused restack (started by create --restack, with or
without --replay).

Actions:
  continue   Continue an exact tool-created, paused restack; repeat if it
             stops again on the next conflict
  skip       Skip the current commit in that paused restack (use when the
             commit is already represented by the new base)
  abort      Abort that paused restack, restore the recorded original head,
             and clear the pending authorization; with the paused restack
             already gone, clear the record it left behind

With --report-disposition, a completed continue prints
'restack-base: <commit>' on stderr with the recorded target base.

Guarded-restack contract: while a restack is paused, the actions accept only a
registered worktree whose worktree-local restack authorization, tool-created
state token, and Git sequencer metadata agree on the exact remote, branch,
observed remote OID, original head, and target base. continue and skip re-check
the remote before and after replay, finalize the exact rewritten-head lease when
complete, and fail closed on missing, stale, or unrelated state. abort requires
that same state except HEAD's own position, which it restores, and remote
movement does not block it. With no restack paused there is no sequencer state
to agree with, so abort takes the record alone: it requires the recorded branch
to still be at its recorded original head, checks that branch out, clears the
record, and re-applies worktree setup, refusing and keeping the record when the
branch has moved or the checkout fails.

Conflicted hooks: a harness re-reads its hooks on every event, and conflict
markers in one make it fail every tool call and turn end. So when a paused
restack's conflicts include a path that a tracked harness hook declaration
runs (any JSON file whose top-level 'hooks' entries carry a 'command', such as
.claude/settings.json, .codex/hooks.json or .pi/kendex/hooks.json), that path
takes one side of the conflict, its conflicted content is saved beside it as
<path>.restack-conflict, and one 'worktree-restack-hook-held:' line names
every such path. Resolve the markers in the saved copy, then replace the path
in one step with 'mv <path>.restack-conflict <path>', stage the path, and
unstage the copy with 'git rm -q --cached --ignore-unmatch --
<path>.restack-conflict'. continue and skip refuse with
'worktree-restack-hook-unconsumed:' while a saved copy is in the worktree or
the index; deleting it, staging the path and unstaging the copy keeps the held
side. abort removes the saved copies. The held set is the paths a
declaration's command names and the libraries and scripts those hooks source
or execute, directly or through another such file, at the pre-restack head,
the paused HEAD and the commit being replayed. A sourced library is read from
the '# shellcheck source=' directive above each 'source' or '.' line. An
executed script is a tracked executable, or a file named for an interpreter
(.sh, .bash, .py, .js, .mjs, .cjs, .awk), that a '$VAR/<rest>',
'${VAR}/<rest>' or '$1/<rest>' word on a line that is not a comment names at
the repository root or against the naming file's directory, a variable inside
<rest> taking each literal path the file assigns it; where neither holds one, every
such script ending in <rest> (only executables for a one-segment <rest>).
Any other file a hook names is data it reads and is not held. A directive resolves against the sourcing file's
directory; one that climbs out of it ('../skills/<skill>/...') matches every
tracked path ending in the rest of it, since the hook finds that library by
searching. When any read that discovery makes fails, the lookup of the
commit being replayed included, or jq is missing, every conflicted path is
held the same way.
Conflicts in every other path keep their markers in place.

On completion, continue and skip report one 'rebase-map: <old-sha>
<new-sha|dropped>' line per rewritten commit on stderr and append the same
lines, under a 'rebase-hop:' line of their own, to 'kendex-rebase-map' in the
worktree's git dir, the same contract the push auto-rebase reports
(push --help). A skipped commit is reported as 'dropped'. abort rewrites
nothing and reports no map.
EOF
}

print_squash_follow_up_help() {
  cat <<'EOF'

Follow-up after a squash merge

  Once you have confirmed the squash merge and the worktree is gone, remove
  can succeed while leaving a local branch behind. If that branch is the
  only claim, run these commands from the main checkout on the default
  branch. Use the exact local branch from create's Branch line. Choose an
  unused archive name outside the issue branch's ref hierarchy and the
  candidate branch names listed in create --help. For issue 'topic' with
  branch 'topic', use these commands.

    git branch -m topic topic-archive
    worktree create topic

  An archive named 'topic/archive' would prevent Git from recreating 'topic'.
  The archive keeps the original tip. Create starts at the fetched
  origin/<default> and still checks for other claims, including remote
  branches and open pull requests.
EOF
}

print_create_help() {
  worktree_message help create
  cat <<'EOF'
Usage: worktree create <ID> [BRANCH] [options]
       worktree create <ID> --transfer <BRANCH>

Create a worktree for an issue ID (resolved under the configured worktree base
dir; default: ../.worktrees/<repo> beside the main checkout), optionally with an
explicit branch-name positional.

Bare 'create <ID>' is a new-work claim, not a discovery command. Every
new-branch mode, including --from, checks the normalized issue branch, an
explicit requested branch, and BOT_NAME/<issue> across worktrees, local/remote
refs, and open PRs. Existing ownership exits 75 and leaves local branches
unchanged — inspect or monitor owned work instead of spawning a second
implementer.
  - Origin remote-head or GitHub PR discovery failure exits 1 before any
    worktree config, branch, or target-path mutation; never interpret an
    outage as absence.
  - Unreachable secondary remotes are skipped with a warning; reachable ones
    still count as ownership signals.
  - When the issue branch starts from origin/<default> (bare create,
    --base <default>, --base origin/<default> or --from <default>), a local
    or origin branch whose tip the fetched origin/<default> already contains,
    with no open PR and no worktree, is no claim: the issue branch starts
    from origin/<default>, and a 'worktree-branch-in-base:' line on stderr
    names it and its old tip. An ancestry that cannot be read keeps it a
    claim, and any other --from keeps every existing branch a claim.
  - A repository-local claim lock holds the final repeated discovery through
    'git worktree add'.
  - Run issue creates as separate commands and check each result.
  - A fresh worktree is unclaimed: create never claims a session-guard lease.
  - A registered tree whose directory is gone is no claim once it holds no
    lock, or its guard lease is one 'worktree-session-guard release --ended'
    finds ended: a create without --reuse or --restack removes that one
    registration (worktree-registration-pruned) and goes on. A lease the
    guard keeps, or a non-empty rebase map (worktree-registration-rebase-map),
    leaves the registration, which exits 75. --reuse and --restack release
    and remove nothing there and exit 1 (worktree-reuse-missing).

Options:
  --no-checkout  Create the Git worktree and issue record without source files
                  or file setup (links, copies, directories, dependencies,
                  auto-repair hooks). Git identity and remotes are configured.
                  For a fresh claim whose work runs elsewhere. Push preserves
                  its creation snapshot. --reuse and --restack materialize it
                  for local work and apply file setup. Cannot combine with
                  --base, --pr, --reuse, --restack, or --transfer
  --base BRANCH   Checkout an existing branch into the worktree; a BRANCH
                  other than the default must be on origin. One that is not
                  is refused: fetch it if it is only on another remote, then
                  push it, or `git switch` to it in the main checkout and
                  pass --transfer instead. The default branch instead starts
                  a new issue branch from it (it is always checked out in
                  the main checkout and is never issue-ownership evidence)
  --from REF      Create a new branch (named after ID) starting from REF
                  (branch, tag, or commit) after the normal ownership claim
                  gate
  --pr NUMBER     Look up the branch from a GitHub PR number (implies --base);
                  with --base, the way to inspect existing remote work whose
                  issue worktree is absent. A fork PR checks out origin's
                  refs/pull/NUMBER/head as local branch fork-pr-NUMBER, with
                  no upstream
  --reuse         Explicitly reuse an existing issue worktree: holds a tree
                  unless orch-runtime prints live=none for it
                  (worktree-resume-held, exit 75), asking $ORCH_RUNTIME_BINARY
                  when set, else orch's wrapper where it is installed beside
                  this package; releases a foreign session-guard lease that
                  'worktree-session-guard release --ended' finds ended
                  (worktree-lease-ended-released), refuses any other foreign
                  lease by name (exit 75), refreshes its own lease in place,
                  and skips the rebase for a tree with uncommitted work. A
                  clean tree whose branch is an ancestor of its remote
                  branch, whose commits another machine pushed, first
                  fast-forwards to it (worktree-reuse-fast-forward).
                  With plain --reuse, a clean tree at its published head
                  stays there until the next push rebases it. Plain reuse
                  rebases other clean trees onto origin/<default>.
                  --restack and --replay request a rewrite. See
                  --keep-on-conflict for guarded reuse. A clean tree also
                  refreshes setup. With
                  WORKTREE_SETUP_CMD set, a dirty tree refreshes setup and
                  runs that command before returning, without rebasing. The
                  target must be registered to this repository; incomplete
                  directories are preserved (exit 75).
  --restack       When reusing, stop in the conflict state for resolution
                  instead of aborting the rebase. A materialized checkout
                  with uncommitted tracked changes refuses after the
                  foreign-lease check and before lease refresh, fetch or
                  rewrite/setup changes; --replay also refuses untracked
                  files. The tool's own typechanged link at a tracked file
                  entry is not user work. The admission read does not
                  refresh the index. Legacy real tracked paths are also
                  compared with the index, because assume-unchanged can
                  hide edits from status. A no-checkout claim first follows
                  its separate materialization contract, then this admission.
  --report-disposition
                  With --restack, print 'restack-base: <commit>' on stderr
                  when the branch contains the base used by the restack.
  --replay        With --reuse/--restack: run the same restack as an ordered
                  cherry-pick replay with no rebase porcelain, for execution
                  policies that reject 'git rebase'
  --keep-on-conflict
                  Use with --reuse to bring the tree onto origin/<default>.
                  A clean branch behind the fetched base fast-forwards
                  locally when every configured remote answers and the
                  base contains its local tip and all published tips.
                  Other clean branches rebase when they need the base,
                  unless --keep-published applies or the branch already
                  merged. Exit 0 means HEAD contains the base, the branch
                  already merged, or --keep-published kept the clean tree
                  at its published head.
                  Exit 76 returns the path on stdout and a
                  'worktree-reuse-unrebased' notice with the cause on stderr.
                  The causes are an aborted rebase or replay after a conflict,
                  a pending restack, or uncommitted work or detached HEAD
                  on a head without the base. A failed fetch exits 1.
                  A caller that needs the base must stop on exit 76.
  --keep-published
                  With --keep-on-conflict: keep a clean tree at its
                  published head when guarded reuse cannot prove all its
                  tips are in the fetched base. This kept-head case exits
                  0 and creates no rebase map. --replay requests a rewrite
  --hosted        The create runs for a hosted lane, on a clone that holds one
                  lane worktree: a new tree lands at
                  ../.worktrees/<checkout-name>/<WORKTREE_HOSTED_NAME> beside
                  the checkout whatever WORKTREE_BASE_DIR says (path
                  --hosted), the same path in every lane whose clone sits at
                  the same path, so a build there hits compile-cache entries
                  keyed by another lane's identical source path. The tree
                  records its issue, so the issue ID finds it with HEAD
                  detached. With --reuse or --restack a tree the issue already
                  has is reused where it stands; without them create refuses
                  it (exit 75) as for any existing tree. A path another
                  issue's tree holds exits 75. Without --hosted, the new tree
                  is keyed by the issue ID so several can coexist

Transfer form:
  --transfer BRANCH
                  Move BRANCH from the main checkout into this issue
                  worktree, then restore the main checkout to its default
                  branch. BRANCH must be the main checkout's current local
                  branch. Staged, unstaged and untracked changes move with it.
                  A recovery stash is kept until the transfer succeeds.
                  Do not combine --transfer with the BRANCH positional,
                  --base, --from, --pr, --reuse, --restack, or --replay.

Reuse rebase conflicts:
  Bare create never rebases an existing worktree. When the --reuse rebase
  conflicts, the run aborts it and exits 1 listing the conflicting files; the
  worktree is left clean on its pre-rebase state (--keep-on-conflict hands it
  back there with exit 76 instead). Two recovery paths:
    1. Resolve in place: re-run 'create <ID> --restack'. The rebase re-runs
       and pauses in the conflict state. Resolve the listed files, stage each
       with 'git -C <path> add <file>', then 'worktree restack continue <ID>';
       repeat if it stops again. 'restack skip <ID>' drops a commit already
       represented by the new base; 'restack abort <ID>' restores the
       pre-restack branch.
    2. Discard divergence: 'remove <ID>' then 'create <ID>' recreates the
       worktree fresh from origin/<default>, losing the local commits that
       conflicted.
  With no conflict, --restack completes the same rebase as --reuse. The
  guarded actions fail closed on missing, stale, or unrelated state
  (restack --help). A conflicted path a harness runs as a hook, or a library
  such a hook sources, is held at a parseable side instead of left with
  markers (restack --help).

Rewritten commits:
  A completed --reuse/--restack rebase reports one 'rebase-map: <old-sha>
  <new-sha|dropped>' line per rewritten commit on stderr (stdout is the
  worktree path) and appends the same lines, under a 'rebase-hop:' line of
  their own, to 'kendex-rebase-map' in the worktree's git dir. A restack that
  replays no branch commit can instead carry an earlier hop that dropped the
  branch's tip (push --help).
  orch's 'record-push' applies each hop there in order to reconcile
  SHAs recorded before the restack, so restacking twice before pushing carries
  a recorded SHA through both rewrites (push --help). A base the branch already
  contains rebases nothing and reports no map.

Policy-blocked rebase (cherry-pick replay fallback):
  When an execution policy rejects top-level 'git rebase' porcelain, never
  retry the porcelain and never substitute a raw --force push. Add --replay
  to the guarded restack instead; the controls stay 'restack
  continue|skip|abort <ID>', and the tool refuses a dirty tree or a range
  containing a merge commit.

EOF
  print_squash_follow_up_help
}

print_remove_help() {
  worktree_message help remove
  cat <<'EOF'
Usage: worktree remove ID|/path [--keep-branch] [--recover-mail ITEM]
       worktree remove --recover-mail ITEM

Remove a worktree and delete its local branch when it is safely merged.
Accepts an issue ID (resolved under the configured worktree base dir, falling
back to the worktree registered for the issue branch) or a direct path.
--keep-branch removes the checkout while retaining its local branch.

Failure semantics:
  remove deletes the worktree before deleting the local branch. Configured
  symlinks are never pre-stripped; a refusal issued before deletion starts
  leaves the worktree, its symlinks, and its branch untouched, and Git's
  message is reported. A failure partway through can leave the worktree
  partially removed: treat a removal failure as "inspect what remains"
  (fix-links restores configured symlinks); the branch is never deleted on
  that path. A worktree still holding an unreconciled rebase map is refused
  before anything is released, removed or pruned: that map lives in the
  worktree's own git dir and would die with it, while the branch it describes
  is kept whenever it is not provably merged (push --help). The check reads the
  registration rather than the worktree, so it covers a worktree whose
  directory is already gone. Only the target registration is removed.
  A target that resolves to no registration at all is refused for the
  same reason, rather than removed on the chance that nothing is registered
  under it; a path with nothing at it is the exception, since there is nothing
  there to protect. remove checks for a native
  'git worktree lock' up front and
  exits non-zero with a diagnostic naming the lock reason and the
  'git worktree unlock' command. The branch goes only on the proof cleanup
  uses: ancestry into the default branch, or, when a squash erased that, a
  pull request gh reports merged into the default branch of THIS repository
  whose head commit IS this branch's tip. 'git branch -d' is not that proof and is not consulted —
  it deletes a branch merged into its configured UPSTREAM, which 'push' sets,
  so it passes for any pushed branch however far it is from the default
  branch. Every other answer keeps the branch, and the exit is non-zero with a
  diagnostic naming the remaining branch, the answer the proof gave, and the
  manual 'git branch -D' recovery command.

Session leases:
  Sessions on the same item share one lease; either may release it at close-out.
  remove releases it only when no harness session process the lease records,
  other than the remover's own, is live, on a remote host or in an unknown
  process state. That refusal is worktree-lease-session-held: let that session
  end, or confirm it has ended, before 'worktree-session-guard release
  --force'. A lease that records none releases only when its recorded
  guard writer PID is absent on this host; that writer exits after
  claim/refresh, so this covers its write window and not a working harness.
  ID calls use the item ID; path calls use the private Git issue record.
  The session environment is a fallback identity. A foreign lease is left
  alone and refuses the removal, naming the owner.

Lane mailboxes:
  Just before Git runs, each lane mailbox under the worktree's tmp/lane-mail
  moves to the main checkout's tmp/lane-mail, where the overseer's watch reads
  a removed lane's mail, and its to-lane.watch record is dropped. One meeting a
  mailbox already there adds to that one's to-lane.jsonl the overseer's
  replies to its lines, so an answered or closed ask stays settled, then its
  to-overseer.jsonl lines after that one's. Its other to-lane.jsonl lines,
  mail to the finished lane, are dropped. A refusal from Git puts each
  mailbox back. A mailbox that cannot be moved refuses the removal as
  worktree-lane-mail-move-failed with nothing removed;
  one that cannot join the main checkout's is kept beside it, named by
  worktree-lane-mail-kept, and the exit is non-zero. cleanup does the same.
  --recover-mail ITEM binds held mailboxes to the stopped item's removal.
  Run the same command under the provider's ownership lock after fixing the
  mailbox named in the refusal. It retries the join even after the checkout is
  gone and leaves already joined lines in place. An unsettled mailbox still
  exits non-zero with its location.
  With no checkout target, the command only retries the held mailbox joins
  for ITEM. A completed recovery prints worktree-lane-mail-recovered: ITEM.
EOF
  print_squash_follow_up_help
}

print_cleanup_help() {
  worktree_message help cleanup
  cat <<'EOF'
Usage: worktree cleanup [--stale] [--ttl-minutes N]
       worktree cleanup --targets-only [--apply] [--older-than-days N]
       worktree cleanup --targets-only [--apply] --worktree PATH --owner ID

Remove worktrees whose branch is already merged into origin/<default>.
A worktree held by a session guard lease is never collected — not even one
this session claimed — nor is a zero-commit worktree: a branch with no
commits of its own is pending work, not merged work. Every skip is reported;
a quiet cleanup means nothing was held back. The one exception is the
owner-scoped prune below, and it removes build output, never a worktree.

cleanup fetches origin, considers non-main registered worktrees, and proves
each branch merged two ways: ancestry into origin/<default> (or the local
default branch when the remote ref is unavailable), or, when ancestry fails,
a pull request gh reports merged into <default> in THIS repository whose
head commit IS this branch's tip. The second proof is what a squash merge needs — it rewrites the
work into a new commit, so a merged branch is an ancestor of nothing. With
merge proven, cleanup asks Git to remove the intact worktree and deletes the
local branch.

Cleanup also prunes unowned local branches whose tips are ancestors of the
same base. It keeps the default branch, recovery branches, and branches used
by a registered worktree, including a paused restack on an offline worktree.
A changed tip or branch settings that cleanup cannot retire leave the branch
and its settings in place. Correct the reported config problem and retry.
When Git lists a conditional config include, cleanup reports that source and
keeps all otherwise eligible local branches and their settings.

A non-empty worktree-private 'kendex-rebase-map' keeps the worktree and branch
until orch consumes the rewrite record. The skip starts with
'worktree-cleanup-rebase-map:' and names the map file.

The proof is that commit, never the branch name. One name is reused by every
worktree an issue ever had, so a branch carrying commits past the pull request
that merged it is unmerged work: cleanup keeps it and says so. Anything short
of a proof keeps the worktree and names its reason, a lookup that cannot
answer included. If the worktree listing itself fails, cleanup exits nonzero
having inspected nothing, rather than reporting the empty sweep as a clean
one. If Git cannot remove a worktree, cleanup exits nonzero and preserves its
path, configured symlinks, and branch for manual recovery. If branch deletion
fails after worktree removal, cleanup also exits nonzero and names the
remaining branch.

--targets-only reclaims build output instead of removing worktrees. It keeps
every worktree, branch, and tracked and untracked source file, and never
fetches origin or proves a branch merged: build output is written by a compiler
or a package manager, so uncommitted work in a worktree is no reason to leave
its output in place. It previews by default and deletes only with --apply,
reporting bytes per output path and naming a reason for every path it keeps.

It recognizes Cargo (target/, one prunable unit per profile directory holding a
.cargo-lock, which is held while that unit is pruned and is the one file left
behind) and JavaScript (node_modules/ and .next/ beside a package.json and a
package manager's lock file, each removed whole).

Neither the marker nor the lock file has to sit at the worktree root. Each
directory carrying a marker is its own root, and a lock file in any enclosing
directory identifies it, so a workspace that writes its lock once at the root
has every package under it reclaimed. A manifest with no lock file above it
anywhere is still refused. The walk that finds these roots descends into neither
build output nor any dot-prefixed directory, .git among them, follows no symlink
out of the worktree, and stops at any directory holding a .git entry of its own.
A submodule or nested checkout is therefore reported and left alone: this
repository's index tracks it as a gitlink and knows nothing of the files in it,
so its committed source would read as untracked. A project hidden under a dotted
directory is left alone for the same reason. Either reclaims less and deletes
nothing. A repository matching no layout is a reported no-op, not an error.

What the live-build refusal is worth depends on whether the output has a lock.
A Cargo profile is pruned under its own .cargo-lock, held from before the check
until after the delete, so a build cannot start in it meanwhile. An output with
no lock file -- node_modules, .next -- has nothing to hold: its refusal is a
point-in-time scan of running processes, taken once during inspection and again
immediately before the delete. That narrows the window to the gap between the
second scan and the first unlink. It does not close it, and nothing can while no
observable lock exists: a package manager that starts inside that gap, or during
a multi-second recursive delete, is not seen. Run --apply when no install is
expected, or leave the worktree claimed, which refuses it outright.

A delete that fails partway names its unit in a prune-failed record and stops
the sweep there; the units already pruned keep their records.

Reported bytes are what the sweep would actually free. A hardlinked file counts
only once every link to it is inside what this sweep prunes, so a pnpm
node_modules linked from a global store reports the space its removal returns
rather than the size of the tree.

It keeps an output path, naming the reason, when the path is a symlink, is not
a directory, resolves outside the worktree, or has tracked content under it;
when a Cargo target/ holds no profile lock for it to take; when a unit's name,
or the name of the package root holding it, carries a control byte the report
cannot carry, in which case the record names the reason without the path and
nothing under that root is touched; when the unit was written to
within the retention window, or changed under the measurement itself;
when its build lock is held or was replaced while it was being read; when a
live process holds it; and when the unit is lock-free on a platform with no
process inspection. It keeps the whole worktree when a session guard lease is
present or HEAD moves mid-run.

--worktree PATH --owner ID is the owner-scoped prune: the session holding a
worktree's lease reclaims that one worktree's build output, for example before
a round when its disk runs short. PATH must be a linked worktree of this
repository. It runs under the lease when the lease owner is ID, claims the
worktree for the delete as the sweep does when no lease is held, and refuses,
exiting 1, when another owner's lease or a lock outside the guard holds it or
HEAD moves mid-run. No retention window applies, so it takes only output a
build lock guards, the Cargo profiles under target/, and never node_modules/ or
.next/, which nothing reinstalls between rounds. Output written a minute ago is
pruned too; a profile kept for its held build lock, a live holder or a change
under the measurement fails the prune, exit 1, after the rest is reclaimed. The
lease stays with its owner afterwards.

--apply claims each worktree through the session guard for the duration of the
delete and refuses outright when that guard is unavailable; the preview needs
no lease because it writes nothing. Only this mode needs python3 and Unix
advisory file locks, and without either it refuses and deletes nothing.
An --apply that does not reach its own end, interrupted or killed, leaves its
lease behind, and the next sweep then refuses that worktree: clear it with
  worktree-session-guard release <worktree> --force
since this mode never takes --stale.

Options:
  --stale             Also collect worktrees whose guard lease is past the TTL
                      and whose recorded session processes are all verified
                      dead, or that records none (an abandoned session).
                      Releases the lease, then removes. A lease past the TTL
                      whose session is live or unverified is skipped and named.
  --ttl-minutes N     Staleness horizon for --stale (default: 720)
  --targets-only      Prune build output; keep the worktree and its branch.
  --apply             Delete what the preview listed. --targets-only only.
  --older-than-days N Keep output written within N days (default: 7).
                      --targets-only only; not with --owner.
  --worktree PATH     With --owner: prune this one worktree. --targets-only only.
  --owner ID          With --worktree: the lease owner the prune acts for.
                      --targets-only only.
EOF
}

print_push_help() {
  worktree_message help push
  cat <<'EOF'
Usage: worktree push [ID|/path] [--set-upstream|-u] [--no-rebase] [--expect-base BASE_OID]
       worktree push [ID|/path] --preserve-head
       worktree push [ID|/path] --publish-candidate HEAD_OID BASE_OID [-u]
       worktree push [ID|/path] --checkpoint-ref REF HEAD_OID --record-attempt FILE
       worktree push [ID|/path] --prepare-base [--message-file FILE] [--expect-base BASE_OID]
       worktree push [ID|/path] --to-base BASE_OID --expect-repository REPO --expect-base-ref REF [--expect-head HEAD_OID]
       worktree publication-target /path branch|prepare-base|to-base|checkpoint|preserve

Branch preservation: --preserve-head publishes the exact checked-out item
commit to the same branch on origin without rebasing or changing tracking.
An existing rewrite authorization permits a non-fast-forward update only
under its exact saved remote lease. Without that authorization Git requires
a fast-forward or an absent branch. It accepts the managed attempt options.

Managed attempt capability: shared-check-v2.
Run publication-target from the publisher's checkout to read the bound
repository, tracking ref, base OID, endpoint list and publication expectation.
Pass the selected OID with --expect-base and the expectation with
--expect-publication when preparing or sending. Worktree
refuses a changed plan before transport. The GitHub default branch comes
from the bound fetch repository unless WORKTREE_DEFAULT_BRANCH is set. A
bound local repository must advertise its default branch through HEAD when
WORKTREE_DEFAULT_BRANCH is unset. Worktree fetches the bound branch to read
the base OID it returns.

Managed publication can pass --record-attempt FILE with an absolute path.
Worktree writes a versioned JSON record with the publisher PID before preparation.
Before transport it adds the repository, base ref and OID, approved expectation,
effective push URLs, destination ref, source commit, lease and any ref observations.
Use --require-shared-check CONTEXT_JSON when the attempt requires a shared-path
callback. Worktree compares the context with the attempt before preparation.
A failed record write or missing required callback prevents the send. The orch
runtime checks the capability before launching Worktree. Git still runs its
pre-push hook. The callback reads its peer ref through
publication-peer /path MODE EXPECTATION REPOSITORY REF [OID]. Passing the
observed OID fetches that commit from the bound repository.
Managed publication holds when an installed Worktree lacks the binding or
capability fields. Worktree holds when the callback reply omits the binding
required by the attempt.
Managed retry uses publication-read /path MODE REPOSITORY BASE_REF REF URL...
to read the recorded ref at each endpoint authorized by the common repository.
The orch record-push operation owns attempt IDs and authorizes the exact send.
The legacy push-read, push-read-base and push-read-trusted commands remain
available to existing callers. Managed recovery requires publication-read.

Review checkpoint. REF is refs/heads/recovery/<item>-review-<round> and
HEAD_OID must equal the current head of a materialized non-default item branch.
The checkpoint creates that ref on origin. Retrying with the same commit
succeeds, and Git refuses an existing ref at a different commit. This form
keeps the checkout's branch, upstream and restack authorization. It takes
--record-attempt with an absolute path and accepts the managed attempt options.
The effective push endpoints must identify the repository bound by common origin.

Candidate publication: --publish-candidate takes complete commit identities.
HEAD_OID must be the current head of a materialized non-default item branch.
BASE_OID must equal the freshly fetched origin/<default> commit and already
be contained in that candidate, which may hold multiple commits. Any mismatch
or failed base fetch/read refuses before transport, without rebasing or folding.
It uses normal remote selection, authentication and native remote-work
admission, then a target-specific pinned lease with the exact refspec
HEAD_OID:refs/heads/<item>. Git atomically guards the item destination at update;
this does not lock the base or prove the remote never moved between reads.
Automatic first-push tracking and explicit -u install tracking after transport.
A tracking setup failure reports that publication succeeded but tracking failed.
Existing tracking is preserved otherwise. This form cannot combine with
--no-rebase, --prepare-base or --to-base. It prints no rebase map.

Base delivery: --prepare-base fetches origin/<default>, rebases onto it even
with a merge queue, and folds all item commits into one normal commit with
commit hooks. Its tree must equal the pre-fold tree. A hook refusal restores
the item head and preserves hook edits in the index. Repair the finding and
prepare again. A hook-changed tree refuses before validation or publication.
Each rewritten commit is mapped through the existing rebase-map channel.
With --message-file FILE, Git reads the final commit message from FILE (-
reads standard input); relative paths start at the caller's directory.
Without it, Git reuses the first item commit's message and authorship.
An unread message file restores the item head through the same rollback.
It pushes nothing and prints:
  prepared-base: base=BRANCH before=BASE_OID commit=SHA repository=REPOSITORY base_ref=REF

Validate that final head locally before --to-base BASE_OID. Pass the prepared
repository with --expect-repository and its full tracking ref with
--expect-base-ref. This transport
fetches origin/<default> again and refuses worktree-push-base-conflict when
it differs from BASE_OID or is absent from the item head. It never rebases.
It requires a clean item branch with one commit above that base. It pushes
that exact commit to origin refs/heads/<default>, never with force or lease.
A concurrent base push refuses worktree-push-base-rejected. Restack, prepare
and validate again after either refusal. Success prints:
  pushed-base: base=BRANCH before=BASE_OID commit=SHA at=UTC repository=REPOSITORY base_ref=REF
UTC is captured after the successful push. Neither base mode accepts
--no-rebase, --set-upstream or the other base mode. Both need a full checkout.
After publication, Git deletes the item branch at the bound endpoint if it proves
it is a direct ref and its current tip is reachable from the delivered
commit without fetching missing objects. Git without --no-lazy-fetch support
keeps the branch. A tip change also keeps the branch. A cleanup timeout or
other failure reports the branch on stderr and leaves publication successful.
Recovery branches stay on origin.

Push worktree branch to remote.
Uses BOT_REMOTE_NAME from project config if set, otherwise falls back to
origin. The auto-rebase fetches origin/<default> first; on a branch other
than <default>, a fetch that fails refuses the push
('worktree-push-base-fetch-failed', git's output below it) rather than
reading the branch against a stale base. Guarded branch publication requires
an item branch.

With --expect-base, Worktree fetches the bound base branch and checks the
full BASE_OID before any rebase, fold or push. This check also runs with
--no-rebase and in a remote-work claim. Candidate and prepared-base sends
use their mandatory base OID. Any additional --expect-base must match it.
Guarded sends require every effective push destination to match the base
repository and use the checked endpoints. They send only the selected
branch ref, with submodule recursion and tag following disabled. The binding
supports local Git repositories and public GitHub endpoints. Supply
credentials through Git authentication.
A named review checkpoint uses its starting base OID as attempt context.
Its recovery ref, exact head, and empty lease govern the send.

Remote-work claim: a worktree created with --no-checkout keeps that mode
until 'create --reuse' or 'create --restack' checks out its files for local
work. While it remains a claim, push publishes its creation snapshot through
a plain push. It skips automatic rebase and its force-with-lease, even when
the default branch advances or requires an up-to-date branch.

Full checkout: push enables automatic rebase onto origin/<default> unless
--no-rebase is set. An already contained base needs no rebase.

Merge-queue base: for a full checkout with automatic rebase enabled, where
GitHub's effective rules for the default branch hold
a merge queue and no required-status-checks rule demanding an up-to-date
branch, push does not rebase a branch behind that base. A trial merge onto
origin/<default> decides instead: clean pushes the branch where it stands
('worktree-rebase-skipped-queue'), and a conflict refuses the push
('worktree-push-base-conflict') and names the guarded restack, 'create
--restack', the one route that rebases such a branch. A strict rule, a base
with no queue, a rules read that fails, or a trial merge that cannot run keeps
the auto-rebase. The worktree caches the rule in 'kendex-base-policy' by
branch. Guarded publication reads rules for the bound GitHub repository and
keys its cache by repository and branch. A bound local repository has no
forge queue policy.

Resolution: 'push ISSUE_ID' normally resolves through the configured worktree
registry. When run from a checkout whose current branch already matches the
normalized issue branch, it pushes that active checkout instead (app-created
worktrees).

Force-with-lease authorization: a full checkout with automatic rebase enabled
on a non-default branch uses a scoped --force-with-lease pinned to the target
branch OID read before any rebase. This also applies when the base is already
contained or the merge-queue policy skips the rebase.
Every verb that rewrites the branch persists the same narrowly scoped
authorization in the worktree before it rewrites: this auto-rebase, 'create
--reuse' and the supported 'create --restack' conflict-recovery flow. It
records the exact observed remote OID and the exact successfully rewritten
local head. A guarded restack also records the bound repository and exact item
ref. Older records without that identity can still be aborted. push accepts
the rewritten head or later commits built on it,
still pins the force-with-lease to the recorded remote OID, and consumes the
authorization after success. Only success consumes it: a pre-push hook that
refuses leaves the rewrite and its authorization standing, so the run that
fixes what the hook named publishes without redoing that rebase and without a
hand-run git command. A default branch that advanced since is rebased onto
again under the same authorization. A different local rewrite, remote
movement while conflict resolution is pending, or a moved remote at push time
fails closed.
Remote-work claims, --no-rebase and the default branch use plain pushes.

A remote with work the local branch lacks is
'worktree-push-remote-uncontained'. Fetch and integrate the remote branch
before retrying 'worktree push'. For a base rewrite, use 'create <ID>
--restack' or 'create <ID> --reuse', then 'push'. Where the branch already
carries one exact local match for every remote commit after a bare rebase,
push republishes pinned to the remote OID it read. The comparison includes
changed paths, file modes and complete before/after file contents. A base
update in the same file, missing changes, duplicate matches or a failed
comparison keeps the refusal and the fetch-and-integrate route. Success prints
'worktree-republished-after-rewrite: remote_oid=OID' on stdout. A remote
that moves after that read is refused by the pinned lease. A rewrite push or
guarded restack recorded but could not map is refused on that record before
this check.

rebase-map: when the auto-rebase rewrites branch commits, push prints one
'rebase-map: <old-sha> <new-sha>' line per rewritten commit on stdout
('dropped' in place of the new SHA when the replayed commit's patch was
already upstream) so callers can remap commit SHAs recorded before the rebase
(kendex#728). Commits pair by position when the pre/post counts match,
otherwise by commit subject. A push that skips the rebase, or one run with
--no-rebase, prints no map.

Those printed lines are a report, not the record. The same map is appended to
'kendex-rebase-map' in the worktree's git dir as its own hop, and that file is
what orch's 'record-push' reconciles from: a map only printed lives in
its reader's temporary capture, which that reader does not act on until this
process has returned and which its own exit trap then removes. A push whose
map cannot be recorded there refuses rather than publishing.

Subjects pair a group the rebase kept whole or dropped whole. Where it kept
only part of a group, which commit each one became is not derivable, and a
guess would name a real commit that is not the recorded one: push prints no
map and refuses, leaving the branch rebased and unpushed.

That rewrite outlives the refusal, and a retry would find the base already
contained, rebase nothing and derive nothing. So before any rewrite starts,
push and restack record 'rebase-unmapped: <head-about-to-be-rewritten>' in
'kendex-rebase-map' in the worktree's git dir, and clear it only once the map
is durable or the rewrite is unwound and the branch is back on that head. A
death anywhere in between, an OOM kill included, leaves the record standing,
and every later push refuses on it, --no-rebase included. Reconcile every
recorded SHA against the worktree's reflog, then remove that file to push
again; there is no flag that skips it. A rewrite whose record cannot be
written does not start, and one whose record cannot be cleared afterwards does
not publish.

Every path that rewrites branch commits maps them with the same emitter: this
auto-rebase, and a completed restack through 'create --reuse',
'create --restack' or 'restack continue|skip'. A restack that replays no
branch commit can instead carry an earlier hop that dropped the branch's tip:
one line mapping the move's start to the new head, then that hop's dropped
lines again. This auto-rebase never writes that hop. A restack reports its
lines on stderr, because create's stdout is the worktree path it hands its
caller, and records them the same way this auto-rebase does. Each rewrite
appends its own hop to 'kendex-rebase-map', a 'rebase-hop:' line followed by
that rewrite's map lines, and orch's 'record-push' applies the hops in order, one
reconciliation each: those standing before it pushes, then the one its own
push writes. It deletes the file only once every hop it read is recorded. The
hops stay separate because each reconciliation compares a record against the
value it held when that reconciliation began, so a record carried through two
rewrites needs two. A rewrite over a base its branch already contains rewrites
nothing, reports no map, and writes no hop; a restack whose map cannot be
recorded authorizes no push.

A refused push names its judge, and every judge reads a line rather than the
absence of one. A pre-push hook that publishes the commit-guards message
protocol ('pre-push: <key>=<value>' lines, a completed run ending in
'pre-push: result=<code>') is reported as 'worktree-push-hook-rejected', and
the hook's own lines below the record name what to fix. A ref git rejected
under its own '! [rejected] ... (stale info)' line, which it prints for a
failed --force-with-lease and nothing else, is 'worktree-push-rejected'.
Everything else is 'worktree-push-failed' with git's output below the record,
which is where a consumer's own half of a composed pre-push hook, or a network
or permission failure, states its cause.

GitHub auth: push and origin fetches use the GitHub skill's git-https-auth
behavior when available: if gh auth is valid, the git command gets a
temporary HTTPS rewrite and 'gh auth git-credential' config. Remote URLs and
git config are not modified. KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never forces
the normal SSH path.

Settings: git push and its hooks do not inherit the values of the main
checkout's tracked kendex.settings.toml or .kendex/settings.toml, so a
pre-push lane reads the pushed branch's own settings. A value the caller
exported, one .env.local exports or assigns to an already-exported variable,
or one from an untracked settings file still reaches them. A plain assignment
to a new variable in .env.local stays shell-local unless exported.

Options:
  -u, --set-upstream    Set upstream tracking branch
  --no-rebase           Skip auto-rebase
  --preserve-head       Publish the existing item head with its recorded lease

Any other flag is a usage error (exit 1), so a typo cannot quietly become a
default-behavior push. The ID or path may appear before or after the flags,
but only once, and it may not be empty: an empty target would fall back to
the current checkout and push something the caller never named.
EOF
}

print_fix_links_help() {
  worktree_message help fix-links
  cat <<'EOF'
Usage: worktree fix-links [ID|/path]
       worktree repair-links [ID|/path]

Restore configured symlinks, copies, and mkdirs in a worktree — the repair
after a manual rebase or merge that clobbered them, or after a
partially-completed remove. repair-links is the git-hook-driven variant that
never destroys untracked data and exits 0 quietly for the main checkout or an
unregistered path. Run fix-links FROM THE MAIN CHECKOUT: a worktree copy of
this script may itself be among the missing files.

Recovery routing — route by shape, not by whether 'test -L' passes:
  - An untracked-only WORKTREE_SYMLINKS entry must be a symlink. Missing, or
    a real directory instead: fix-links, from the main checkout.
  - An entry with tracked content underneath is a real directory BY DESIGN,
    holding the tracked files plus one symlink per untracked child, except
    an untracked .gitignore, which is a copy of main's file. A child
    missing its link, or itself a real path: fix-links (heals per child;
    never overwrites a child holding data git does not track — reported
    instead; the .gitignore copy is the one child it re-copies on drift).
  - A genuinely modified or corrupt TRACKED file: 'git checkout -- <path>',
    run in the checkout the file really lives in.
  'git checkout -- <entry>' is never the recovery for an untracked-only
  entry: the path holds no tracked content, so the command changes nothing
  while the link stays broken.

Exit status:
  fix-links judges the RESULT of its pass, not the repair's return codes:
  'Restored symlinks' and exit 0 only when every WORKTREE_SYMLINKS and
  WORKTREE_RELATIVE_SYMLINKS entry ended healthy — present, a symlink, and
  resolving to the target this command gives it. Anything else is named and
  the exit is non-zero: a materialized path left in place, an entry with
  no such path in the MAIN checkout (setup skips those outright), a link
  that never got created, or one pointing somewhere else. The errors that
  name fix-links as their remediation are re-triggered by exactly those
  paths, so claiming success for one loops the operator on a command that
  changed nothing.

Symlink entries that shadow tracked content:
  When a configured symlink path is a tracked FILE in the worktree branch,
  setup marks that file assume-unchanged before replacing it so 'git status'
  stays clean. Directory entries with tracked content are linked per child:
  setup does not link the parent — the entry stays a real directory, tracked
  paths stay real files git owns, and only the untracked children are
  symlinked, recursing into children that mix tracked and untracked content.
  A newly installed skill under the entry is linked on the next
  create/fix-links/auto-repair pass. One child is copied instead of linked:
  an untracked .gitignore, because git refuses to read .gitignore through
  a symlink ("unable to access ... Too many levels of symbolic links") and
  would apply none of its rules. The main checkout's file is the source:
  every pass re-copies it when the content differs, so a change on main
  reaches the worktree on the next pass and an edit made to the worktree
  copy is overwritten. Every other untracked child goes through the
  same safety check as a top-level entry: a child that has materialized as a
  real file or directory holding data git does not track, or that differs
  from the index, is reported and left in place, never overwritten. A child
  nesting deeper than 8 levels is reported the same way. Either makes setup
  fail naming the affected paths — an error from create/fix-links, a blocked
  warning from hook-driven auto-repair.
  A worktree carrying the legacy layout — a parent link over tracked
  content, tracked files underneath marked assume-unchanged — heals on the
  next fix-links or hook repair: the parent link becomes a real directory,
  the bits are cleared, and missing tracked files are restored from the
  index (locally modified ones are never touched). create --reuse/--restack
  reconcile the same layout before rebasing, and re-apply setup on every
  terminal path: success, a rebase that never started, an aborted conflict,
  restack continue, and restack abort. A --restack paused on conflicts stays
  un-shadowed; the links return when the restack finishes or aborts.

info/exclude entries:
  Runtime links use '/<path>' in the COMMON git dir's info/exclude, which
  every checkout reads. The leading slash limits the rule to the root. No
  pass removes that line for a configured path or linked child: the shared
  file cannot tell which checkout holds the link, and the line cannot hide
  a tracked path. A lane created before main tracked the path, or beside a
  lane whose branch tracks it, keeps its link hidden; main's untracked file
  at a file entry that only a lane's branch tracks stays hidden until main
  tracks it. Tracked content beneath the path in main's or the passing
  checkout's index adds '!/<path>/' after that line, which keeps a real
  directory and its new output visible and matches no link. A pass drops
  that negation only when it has read every registered checkout's index
  and none tracks content beneath the path. Never-linked tracked children
  get no new line. Unrelated user rules keep their bytes and permissions.
  Reconciliation precedes healthy-link and missing-source skips, which
  still preserve their existing layout. Visibility follows an existing
  linked-worktree create, fix-links or repair-links pass. A change made
  only in main has no automatic cleanup; same-checkout setup and read-only
  commands remain no-ops for exclusions.

Git-hook auto-repair:
  create and fix-links install shared post-checkout, post-merge, and
  post-rewrite hooks into the MAIN checkout's hooks directory
  ('git rev-parse --git-path hooks'), which covers every worktree and every
  harness. The hook logic lives in an owned helper file,
  hooks/kendex-worktree-autorepair, rewritten on every install; the three
  stock hooks get one marked delegating line — an existing shell hook is
  appended to, never overwritten; a non-shell or non-executable (disabled)
  hook is left alone with a warning; the append is idempotent.
  core.hooksPath is never used or modified: when it is set, the install is
  skipped with a warning — add a repair-links call to those hooks manually.
  The helper no-ops in the main checkout and in repos without the skill
  installed, and never fails the git operation it runs after. Repair
  re-asserts the configured WORKTREE_SYMLINKS entries only, with one extra
  guarantee: a materialized path holding files git does not track (untracked
  OR ignored) is never clobbered; the hook warns loudly, names the files, and
  points at manual fix-links after the data has been moved or deleted.
EOF
}

print_repair_links_help() {
  worktree_message help repair-links "repair-links is the git-hook-driven variant of fix-links; the shared contract is under: worktree fix-links --help"
}

print_check_help() {
  worktree_message help check
  cat <<'EOF'
Usage: worktree check

Pre-create git state check of the MAIN checkout (JSON: uncommitted,
unpushed, unpushed_commits). Takes no arguments; it never inspects a
worktree, only the main checkout and its default branch.
EOF
}

print_preserve_branch_help() {
  worktree_message help preserve-branch
  cat <<'EOF'
Usage: worktree preserve-branch --checkout /path --item ID [--report-disposition]

Run from the repository that owns the linked checkout. Hold the lane's
ownership lock from this command through teardown.

The merged --checkout check returns:
  0  The tip is an ancestor of the fetched origin default branch, or a
     same-repository pull request for the checkout's branch merged into
     that default branch with the exact tip as its head.
  1  Neither check proved the tip merged, including an unavailable PR lookup.
  2  Checkout validation, default branch resolution, or the HEAD read failed.
Exits 1 and 2 require a confirmed branch push to origin through orch.
Any other exit refuses preservation.

Success prints exactly preserved=SHA, or preserved=absent if the checkout
is gone. A refusal exits nonzero and prints a keyed cause on stderr.
With --report-disposition, success also prints one keyed stderr line,
worktree-preserve-disposition: merged|pushed|absent. Providers can use
this result to keep branches that the command did not prove merged.
EOF
}

print_release_branches_help() {
  worktree_message help release-branches
  cat <<'EOF'
Usage: worktree release-branches <ID>

Release the origin branches named for an item whose work ended, as orch's
lane close does. A branch is named for the item where its name carries the
ID, in any case, bounded by '/', '-' or the name's ends, so KEN-200 names no
ken-2008. The default branch is never released.

Every read reaches origin's one push destination, the one that receives
the deletes: the branch listing, the default branch's tip and the fetch of
each tip judged. Where origin has no single push destination, or its fetch
URL differs from that destination, no branch is judged.

Each branch named for the item is judged at the tip the listing gave:
  recovery/*  kept: fleet's reap releases it
  symbolic    kept: a branch alias, whose delete is not proved to stop at
              the alias
  held        deleted, under a lease on that tip, where the default branch
              holds its work: the tip is an ancestor of the default branch,
              or a trial merge of it onto the default branch writes the
              default branch's own tree, as a squash merge or a superseding
              change leaves it
  unmerged    kept: every other branch
The judgement reads the stored objects alone, in a scratch repository that
borrows the checkout's objects. It reads no configuration, no attribute
file (the global core.attributesFile included) and no .gitattributes a
commit holds, so no merge driver, built-in ones such as union included, and
no graft or replacement takes part. The delete runs through the github
skill's push route, under the push-purpose credential.

A branch is judged, and so deleted, only within 60 seconds of the run's
start. Past that budget each branch not yet judged is kept as
`unread deadline`, so a caller that bounds the run above the budget plus one
bounded Git call receives the record of every delete.

Output, one stdout record per branch named for the item:
  worktree-branch-deleted: <branch>
  worktree-branch-kept: <branch> <tip> <cause> [<detail>]
<cause> is unmerged, recovery, symbolic, unread or delete-failed.
For unread, <detail> names the failed read (is-ancestor, merge-tree or
base-tree) or is deadline when the 60-second budget ran out.
For delete-failed, <detail> gives Git's exit status and first output line.

Exit 0 once the release has reported each deletion or keep, including
branches left unjudged and kept as unread deadline.
Exit 2 where a read judged no branch, with worktree-branch-release-unread:
<cause> on stderr: no branch was deleted. Exit 1 on a usage error.
EOF
}

print_list_help() {
  worktree_message help list
  cat <<'EOF'
Usage: worktree list

List every worktree registered to this repository (git worktree list), the
main checkout included.
EOF
}

print_path_exists_help() {
  worktree_message help path
  cat <<'EOF'
Usage: worktree path <ID>
       worktree path --checkout-fallback <ID>
       worktree exists <ID>
       worktree merged <ID>
       worktree merged --checkout <path>
       worktree merged --branch <branch> --tip <full-oid>

path prints the worktree path derived for an issue ID (the configured base
dir, falling back to the worktree registered for the issue branch). exists
prints "true" when a directory exists at that path, "false" otherwise; both
print to stdout and exit 0. With --checkout-fallback, path returns the caller's
checkout when the selected item path is not a directory. lane-mail uses this
form for a lane that runs in its checkout without an item worktree.

merged asks whether the issue tree's work already landed, the question a
rebase cannot answer for itself: a squash merge rewrites the branch into a
fresh commit on the default branch, so the branch tip is an ancestor of
nothing and ancestry reports merged work as pending forever. The branch it
asks about is the one the issue's registered worktree has checked out, the
same branch create --reuse asks about. A registered worktree with nothing
checked out, which a paused restack leaves detached, has no such branch:
that is exit 2, not a fall back to the id's own name, which would be the
stale-ref lookup this resolution exists to stop. The id's own branch name is
used only where no worktree is registered at all. It prints the merge commit
on stdout and exits 0
when a pull request whose head is this branch's exact tip merged into the
default branch; exits 1 when none did; exits 2 when the lookup could not
answer (gh missing, gh failing, a response it cannot read). Exits 1 and 2
name their reason on stderr as worktree-unmerged or
worktree-merge-unverified. merged keeps an unanswerable lookup as its own
exit 2 rather than folding it into exit 1, so a caller that must decide
before it asks for a tree can tell the two apart.

merged --checkout first checks whether the exact tip of a registered item
checkout is an ancestor of the freshly fetched origin default branch. If
ancestry does not prove the merge, it looks for a same-repository pull request
for the checkout's branch that merged into that default branch with the exact
tip as its head. It writes the checkout tip and exits 0 when either check
proves the merge. With neither proof it exits 1, including when the PR lookup
cannot answer or the detached checkout has no branch to look up. An unread
or unowned checkout or a failure to resolve the default branch exits 2.
The SSH provider runs this check under its ownership lock before removing
the checkout.

merged --branch checks the supplied branch and exact commit against merged
pull requests into WORKTREE_DEFAULT_BRANCH, or the resolved repository
default when that setting is unset. It also recognizes fork-pr-N
inspection branches. The command reads from the repository where it runs
and neither opens the lane checkout nor fetches refs. Exit 0 prints the
supplied tip on stdout. Exit 1 reports worktree-unmerged when the lookup
finds no match. Exit 2 reports a diagnostic when the lookup cannot answer.

create --reuse asks the same question before its rebase and skips the rebase
on a merged branch; create --restack and create --replay refuse there
instead, because a rebase is what they were asked for. create does not have
merged's third answer: it goes on as for a branch in flight both on a
not-merged answer and on a lookup that could not answer, recording the
latter as worktree-merge-unverified,
because refusing there would disable every reuse on a machine with no gh.
For the same reason a default branch GitHub cannot name falls back to git's
record of origin's HEAD with a warning, worktree-default-branch-unreadable;
create refuses only where git holds no record either,
worktree-default-branch-unknown, and only in a mode that reads the branch:
a plain create, --reuse or --restack of a tree on a branch, --transfer, or
a positional branch name. --from and --pr work without it. So does --base:
it then opens the named branch as it opens any other, and refuses it only
while the main checkout has that branch checked out.
EOF
}

print_hooks_help() {
  worktree_message help hooks
  cat <<'EOF'
Usage: worktree codex-setup    [PATH]
       worktree codex-branch   <ISSUE> [PATH]
       worktree codex-cleanup  [PATH]
       worktree claude-setup   [PATH]
       worktree claude-cleanup [PATH]

App-created worktree hooks. Codex Desktop owns worktree and branch creation
and deletion; codex-setup applies the same project-local setup that create
applies — env/config symlinks, configured copies and dirs, optional bot git
config and remote, and WORKTREE_SETUP_CMD when set — inside a worktree git
has already created (default: the current directory). codex-branch
normalizes an app-managed branch name to the issue branch orch expects
before 'orch start'. codex-cleanup is non-destructive and never removes
symlinks: mutating tracked symlink paths before the app has actually
removed the worktree can leave it dirty.

With no PATH, claude-setup and claude-cleanup are Claude Code's
WorktreeCreate and WorktreeRemove command hooks and read the hook's JSON
input on stdin (jq required). claude-setup maps the input's name onto an
issue ID, each '/' and '..' as '-', the leading '.', '_' and '-' and a
trailing '.' dropped, and a trailing '.lock' as '-lock' (git refuses a branch
that ends in either), creates the worktree for it as 'create <ID>' does, or
reopens the one it
already has, and prints its physical path as the last stdout line. A name
with no letter or digit is refused (worktree-claude-name-unmappable). A reopen
reapplies the setup, WORKTREE_SETUP_CMD included. claude-cleanup runs
'remove' on the input's worktree_path: the tree goes with any uncommitted
work, as the removal Claude Code asked for, and a branch remove cannot
prove merged stays, with a non-zero exit. With a PATH,
claude-setup and claude-cleanup act as codex-setup and codex-cleanup do.
Installation wiring: the worktree skill's references/hooks.md.
EOF
}

# Every help form is answered here, before git resolution and before any
# project env file is read: no .env.local value may load under --help, nor a
# line the loader refuses stop it, and help must work outside a repository. The scan covers every
# argv position — enumerating positions is how this class leaks.
case "${1:-}" in
  --help|-h|help) print_worktree_usage; exit 0 ;;
esac
_want_help=""
for _arg in "${@:2}"; do
  case "$_arg" in
    --help|-h) _want_help=1; break ;;
  esac
done
if [[ -n "$_want_help" ]]; then
  case "${1:-}" in
    restack)      print_restack_help; exit 0 ;;
    recover-park) print_recover_park_help; exit 0 ;;
    create)       print_create_help; exit 0 ;;
    remove)       print_remove_help; exit 0 ;;
    cleanup)      print_cleanup_help; exit 0 ;;
    check)        print_check_help; exit 0 ;;
    list)         print_list_help; exit 0 ;;
    path|exists|merged)
                  print_path_exists_help; exit 0 ;;
    preserve-branch)
                  print_preserve_branch_help; exit 0 ;;
    release-branches)
                  print_release_branches_help; exit 0 ;;
    push)         print_push_help; exit 0 ;;
    fix-links)    print_fix_links_help; exit 0 ;;
    repair-links) print_repair_links_help; exit 0 ;;
    codex-setup|codex-branch|codex-cleanup|claude-setup|claude-cleanup)
                  print_hooks_help; exit 0 ;;
  esac
fi
unset _want_help _arg
