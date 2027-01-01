//! The launch effect: resolve everything a launch can refuse before a
//! window opens, write the launch record the lane's hook reads, open the
//! lane's window on the fleet server through the operation handle (a local
//! harness, or the ssh client carrying a hosted one), confirm the harness
//! in it, and the launch cells of the reconcile matrix. What a fleet lane's
//! harness needs beyond its trust record is [`gate`]'s. A cloud session is
//! created through the Claude CLI's own answer and opens no window; nor
//! does a lane whose provider owns the harness's session, whose prefix runs
//! here detached and whose harness is confirmed through the provider. Every
//! host read and write here goes through [`Operation`] or the one runner.

use agent_runtime::intent::LaunchIdentity;
use agent_runtime::record;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::confine::{self, CopilotLaunch};
use agent_runtime::harness::Harness;
use agent_runtime::host::{self, Place};
use agent_runtime::launch::{
    COPILOT_MODEL_LIST_UNAVAILABLE, ClaudeSignIn, Compaction, ContextTier, LaunchCommand,
    LaunchIntent, Permission, QuestionTool, Resume, configure_pi_worker, shell_quote,
};
use agent_runtime::reading::Reading;
use agent_runtime::rows;
use agent_runtime::session::{self, CLAUDE_PROJECT_NAME_VAR, ResumeFile, same_directory};
use agent_runtime::settings::LaunchHost;
use agent_runtime::trust;
use serde_json::{Value, json};

use super::grants::launch_input;
use super::{Run, Target, fleet_tmux_session, lane_for_intent, pane_harness, refused};
use crate::error::{Error, Result};
use crate::marker;
use crate::ops::lane::{
    COPILOT_LAUNCH, HOST_START_REFUSED, PI_SESSION_DIR, PRIVATE_SETTINGS_BINDS, TMUX_LAUNCH_ROUTE,
    TmuxLaunchRoute,
};
use crate::ops::{CLOUD_KIND, LaunchLane, Relaunch, private};
use crate::policy::{Stage, Stages};
use crate::settings::{LaneOutput, Settings};
use crate::state::{
    self, HARNESS_UNSTARTED, HOST_CREATE, HOST_EXEC, HOST_START, Lane, LaneMembers, SANDBOX,
    STANDING,
};
use crate::watch::hosted::{self, Launch, PaneKind, ParkKind};
use agent_runtime::effects::prepare::{
    Kept, LaunchPurpose, Spec, Unready, accountless_kept, build_launch, build_runtimes,
    check_directory, check_program, gate, launch_home, pending_observation, read_brief, up,
};
use agent_runtime::effects::{
    Binding, EffectOutcome, Foreground, Observed, OpenRefusal, Operation, Pane, Polled,
    ProcessRead, Published, Recovered, Server, SessionFloor, Wire, Word, opening_observation,
};
use agent_runtime::intent::Intent;
use agent_runtime::intent::{OpenedPane, Phase};

/// The words that close a cloud session's description, after the brief:
/// the branch it cloned and how it publishes.
const CLOUD_SESSION_TEXT: &str = include_str!("cloud-session.txt");
/// The cloud session words' git-hooks sentence where the repository's
/// committed policy runs the `git-hooks` stage. Reporting in the session
/// lets a lane explain a setup failure without bypassing required hooks.
const CLOUD_HOOKS_RUN: &str = "This repository's policy requires git hooks. Follow the repository's hook setup instructions, or use .agents/skills/commit-guards/scripts/install-git-hooks if available and the repository gives no setup instructions. The initial empty commit and every other commit instruction below, including reporting a pre-PR blocker in a commit, apply only after the required hooks are armed. If you cannot arm the required hooks, report the blocker in this cloud session, skip every commit instruction, and end your turn.";
/// The same sentence where the policy leaves the stage out.
const CLOUD_HOOKS_SKIP: &str =
    "This repository's policy runs no git hooks: arm none and run no hook installer.";
/// The words every local and hosted lane brief closes on, the text the
/// watch's relaunch brief closes on: an unattended lane asks the overseer
/// through its mailbox, never in a chat nobody reads.
const UNATTENDED_TEXT: &str = include_str!("../watch/unattended.txt");
/// The sentence every lane brief closes on last, stating the lane's output
/// mode: the brief is a harness's first message, so the lane's first reply
/// already follows the mode, before it reads any skill text.
const QUIET_TEXT: &str = include_str!("lane-output-quiet.txt");
const NORMAL_TEXT: &str = include_str!("lane-output-normal.txt");

/// `text` closed by `line` on a line of its own, once: a text that already
/// carries it, anywhere, is kept as it stands.
fn closed_by(text: &str, line: &str) -> String {
    let text = text.trim_end();
    let line = line.trim_end();
    if text.contains(line) {
        text.to_owned()
    } else if text.is_empty() {
        line.to_owned()
    } else {
        format!("{text}\n{line}")
    }
}

/// The refusal of a launch whose reused tree came back on its own head,
/// not rebased onto the base: from a hosted provider's `create` or `wait`
/// (`tree=unrebased`), or the worktree package's kept claim (exit 76). A
/// session started there runs the rules the old tree's render holds, which
/// can refuse every step it tries, so the launch refuses before any brief
/// or harness. `head` is the tree's commit, or the cause it went unread.
fn tree_unrebased(item: &str, head: std::result::Result<String, String>) -> agent_runtime::Error {
    match head {
        Ok(head) => {
            agent_runtime::Error::refused("tree-unrebased", &[("item", item), ("head", &head)])
        }
        Err(cause) => agent_runtime::Error::refused(
            "tree-unrebased",
            &[("item", item), ("head", "unread"), ("cause", &cause)],
        ),
    }
}

fn mode_sentence(mode: LaneOutput) -> &'static str {
    match mode {
        LaneOutput::Quiet => QUIET_TEXT,
        LaneOutput::Normal => NORMAL_TEXT,
    }
}

/// The line that arms the mailbox monitor of a lane on `harness`, mailbox
/// `item`, the one place a lane is told to arm it: no program arms it, and
/// a lane whose first message lacks it gets mail only at its turn ends.
/// Codex has no background wake to arm, and Pi's mail wake is its carrier
/// extension, so neither gets one.
fn arm_line(harness: Harness, item: &str) -> Option<String> {
    match harness {
        Harness::Claude => Some(format!(
            "As your first step, arm your mailbox monitor: a Monitor on .agents/skills/mailbox/scripts/lane-mail watch --item {item}, re-armed at each expiry; run the lane-mail inbox command each of its announcements prints."
        )),
        Harness::Copilot => Some(format!(
            "As your first step, arm your mailbox monitor: .agents/skills/mailbox/scripts/lane-mail watch --once --item {item} as a background command, re-armed after each exit once the lane-mail inbox command it printed has run."
        )),
        Harness::Codex | Harness::Pi => None,
    }
}

/// A local or hosted lane's brief, fresh or relaunched: closed by the
/// record's admitted paths where it holds some, then by the unattended
/// words, then by the harness's arm line for mailbox `item`, then by the
/// sentence stating `mode`. All ride the brief, never a system-prompt flag
/// (Pi's `--append-system-prompt` would stop it reading its own
/// `APPEND_SYSTEM.md`). A cloud session takes no line: it never asks, so
/// no answer could widen its set.
fn lane_brief(brief: &str, lane: &Lane, harness: Harness, item: &str, mode: LaneOutput) -> String {
    let brief = match lane.admitted_line() {
        Some(line) => closed_by(brief, &line),
        None => brief.to_owned(),
    };
    let brief = closed_by(&brief, UNATTENDED_TEXT);
    let brief = match arm_line(harness, item) {
        Some(line) => closed_by(&brief, &line),
        None => brief,
    };
    closed_by(&brief, mode_sentence(mode))
}

/// The words a lane starts on where its launch names no brief: the start
/// workflow for the record's harness and tracker, whose workflow reads the
/// item's handoff record, carrying the unattended words. A GitHub record
/// names its issue as `issue-N` beside its repository. `Err` is the cause.
pub(crate) fn start_brief(lane: &Lane, harness: Harness) -> std::result::Result<String, String> {
    let subject = match lane.tracker.as_deref() {
        None | Some("linear") => lane.item.clone(),
        Some("github") => match (lane.item.strip_prefix("issue-"), lane.repo.as_deref()) {
            (Some(number), Some(repo)) if !number.is_empty() && !repo.is_empty() => {
                format!("github {repo}#{number}")
            }
            _ => return Err("brief-unspelled tracker=github".to_owned()),
        },
        Some(other) => return Err(format!("tracker-unknown tracker={other}")),
    };
    let unattended = UNATTENDED_TEXT.trim_end_matches('\n');
    Ok(match harness {
        Harness::Claude => format!("/orch start {subject} {unattended}\n"),
        Harness::Codex | Harness::Copilot => format!(
            "Read .agents/skills/orch/SKILL.md and execute the orch start workflow for {subject}. {unattended}\n"
        ),
        Harness::Pi => format!("/skill:orch start {subject} {unattended}\n"),
    })
}

/// What closes a relaunch's start brief where the lane's last session ended
/// with no handoff record standing: the start workflow continues only from
/// a standing record, so nothing else tells the worker that its last
/// command may have landed unseen, or that a wait it held died with it.
const INTERRUPTED_TEXT: &str = "Your last session ended without a handoff, so before your next step read your worktree's Git state and the branch's remote head, settle the last command you saw no result for (a push may already have reached the remote), and restart any wait you held, such as verify-pr or queue-watch.";

/// The start brief closed by [`INTERRUPTED_TEXT`], the same on every
/// harness.
pub(crate) fn interrupted_start_brief(
    lane: &Lane,
    harness: Harness,
) -> std::result::Result<String, String> {
    Ok(format!(
        "{}\n",
        closed_by(&start_brief(lane, harness)?, INTERRUPTED_TEXT)
    ))
}

/// The brief a launch of `lane` opens on: the request's file, else the
/// start brief, so no launch opens a lane on nothing.
fn opening_brief(
    r: &LaunchLane,
    lane: &Lane,
    harness: Harness,
) -> std::result::Result<String, Unready> {
    match &r.brief_file {
        Some(file) => Ok(read_brief(file)?),
        None => start_brief(lane, harness).map_err(Unready::Gate),
    }
}

/// A cloud session's description: the brief, then the cloud session words
/// for the branch it cloned and the git hooks the repository's `stages`
/// run, in place of the unattended words, then the sentence stating `mode`.
fn cloud_prompt(brief: &str, branch: &str, stages: &Stages, mode: LaneOutput) -> String {
    let hooks = if stages.runs(Stage::GitHooks) {
        CLOUD_HOOKS_RUN
    } else {
        CLOUD_HOOKS_SKIP
    };
    let words = CLOUD_SESSION_TEXT
        .trim_end_matches('\n')
        .replace("{branch}", branch)
        .replace("{hooks}", hooks);
    closed_by(&format!("{brief}\n\n{words}"), mode_sentence(mode))
}
/// The POSIX shell step a hosted Pi lane on the Copilot pool runs before
/// its harness, inside the provider's login shell: it copies the
/// github-copilot key variables its Pi `models.json` names and the host's
/// egress proxy settings into the tmux session holding its pane, which a
/// pane agent `tmux split-window` starts reads its environment from. The
/// server was started outside the login profile and holds neither, so
/// without the step every pane agent stops on "No API key found for
/// github-copilot" or reaches GitHub unproxied. The values are secrets (a
/// key, an authenticated proxy URL), so none is ever a word of a command
/// the step runs, where any reader of the host's process list would see
/// it: `printenv` writes each to `sed`, which quotes it for tmux's parser,
/// and tmux reads the lines on `source-file -`'s standard input (tmux 3.1
/// and later).
const PI_SESSION_ENV_STEP: &str = include_str!("pi-session-env.txt");
/// The bound on the Claude CLI creating a cloud session.
const CLOUD_BOUND: Duration = Duration::from_secs(600);
/// The bound on the worktree package and git while a launch prepares its
/// tree: a cloud launch's create and push, a local one's reuse of a claim.
const WORKTREE_BOUND: Duration = Duration::from_secs(900);
const CLAUDE_LEGACY_RESUME: &str = "claude-legacy-resume";
const FRESH_HANDOFF: &str =
    "Set relaunch to fresh in the standing handoff and send launch-lane again.";

/// The session a launch opens: the lane's bound native session resumed, or
/// a fresh one, with why where a relaunch could not resume. The route is
/// judged from the records alone: the bound session id, the harness word
/// and the item's standing handoff; no session file is looked up by its
/// age.
enum Route {
    Fresh {
        cause: Option<&'static str>,
    },
    Resume {
        session_id: String,
        /// The home the session's file was found under, and whether the
        /// launch names it: the resumed launch runs there, since another
        /// home's store may not hold it (an account's own home is that
        /// account, unchanged).
        home: Option<Kept>,
        /// The file that established ownership, where there was a store to read.
        file: Option<PathBuf>,
    },
    /// On the same account, the destination home's session store could not
    /// be read, or the bound session belongs to another directory: the
    /// launch refuses before any window rather than resuming a session it
    /// cannot prove its own or starting fresh over one that may stand.
    Refuse {
        cause: &'static str,
    },
}

impl Route {
    fn word(&self) -> &'static str {
        match self {
            Route::Fresh { .. } => "fresh",
            Route::Resume { .. } => "resume",
            Route::Refuse { .. } => "refuse",
        }
    }

    fn cause(&self) -> Option<&'static str> {
        match self {
            Route::Fresh { cause } => *cause,
            Route::Resume { .. } => None,
            Route::Refuse { cause } => Some(cause),
        }
    }
}

/// The fixed-id lookup a route reads the destination store with: the
/// file and the directory it records, where the file stands.
type Owner<'a> = &'a dyn Fn(Harness, &Path, &Path, &str) -> Reading<ResumeFile>;

/// The route a launch of `lane` takes under `r`: a lane bound to no
/// session, or whose harness word differs, or whose item holds a standing
/// handoff that says `fresh`, starts fresh; a bound session under the same
/// harness and account resumes. A confined Pi lane reads its fixed id in the
/// directory its previous launch recorded, then resumes by that file. A Claude
/// Code relaunch on another account resumes where the request's account's
/// home holds the session for the lane's directory; any other relaunch on
/// another account starts fresh with `account-switched`. A same-account
/// relaunch whose bound session the destination home does not hold by its
/// fixed id (its file absent, or a Copilot session that holds no event)
/// starts fresh with `session-absent`: the context continues through the
/// handoff record, never a transcript the launch's home cannot read.
/// On an account switch the destination is the request's account alone:
/// the record's home is the account being left, and an accountless launch
/// would run under it. Otherwise it is the home the lane's last confirmed
/// launch recorded, where its bound session was written (a private Codex
/// home links the account's store), in the mode it ran in; a lane that
/// recorded none reads its account. A record with neither relaunches under
/// the home a fresh launch picks (`served`, the fleet server's, else the
/// inherited home or the default). A resume runs under the home its
/// session was found under.
fn relaunch_route(
    run: &Run,
    operation: &Operation,
    lane: &Lane,
    r: &LaunchLane,
    served: Option<&Path>,
) -> Result<Route> {
    let handoff = standing_handoff(run, &lane.item)?;
    let switched = lane.account != r.account;
    let destination = match (switched, &lane.home, &r.account, Harness::parse(&r.harness)) {
        (true, _, Some(account), _) | (false, None, Some(account), _) => Some(Kept {
            home: PathBuf::from(account),
            named: true,
        }),
        (true, _, None, _) => None,
        (false, Some(home), _, _) => Some(Kept {
            home: PathBuf::from(home),
            named: !lane.home_implicit,
        }),
        (false, None, None, Some(harness)) => {
            accountless_kept(&run.settings.inherited(), harness, None, served)
        }
        (false, None, None, None) => None,
    };
    let route = route_of(
        lane,
        r,
        handoff,
        destination.as_ref().map(|kept| kept.home.as_path()),
        &|harness, home, cwd, id| match harness {
            Harness::Pi => Operation::pi_resume_file(home, cwd, id),
            Harness::Claude | Harness::Codex | Harness::Copilot => {
                operation.resume_file(harness, home, cwd, id)
            }
        },
    );
    Ok(match route {
        Route::Resume {
            session_id, file, ..
        } => Route::Resume {
            session_id,
            home: destination,
            file,
        },
        Route::Fresh { .. } | Route::Refuse { .. } => route,
    })
}

/// The route from the records alone: `handoff` is the item's standing
/// handoff route, `destination` the home the relaunch reads its sessions
/// under through `owner`, the session owner's fixed-id lookup, which
/// answers the directory the session's file records. A file recording
/// another directory than the lane's is another lane's session, refused on
/// the same account and passed over on a switch: the Codex and Copilot
/// stores are keyed by id alone, so nothing else tells one directory's
/// transcript from another's. The working directory reaches the Claude arm
/// alone, whose store is keyed by it.
fn route_of(
    lane: &Lane,
    r: &LaunchLane,
    handoff: Option<Relaunch>,
    destination: Option<&Path>,
    owner: Owner,
) -> Route {
    let Some(session_id) = lane.session_id.clone() else {
        return Route::Fresh { cause: None };
    };
    if lane.harness.as_deref() != Some(r.harness.as_str()) {
        return Route::Fresh {
            cause: Some("harness-switched"),
        };
    }
    let Some(harness) = Harness::parse(&r.harness) else {
        return Route::Fresh {
            cause: Some("harness-switched"),
        };
    };
    let pi_dir = if harness == Harness::Pi {
        if !matches!(surface_of(r.host.as_deref()), Surface::Local(()))
            || confine::answer(confine::Host::this(), harness) != confine::Answer::Confined
        {
            return Route::Fresh {
                cause: Some("resume-file-unknown"),
            };
        }
        match lane.extra.get(PI_SESSION_DIR) {
            None => {
                return Route::Fresh {
                    cause: Some("resume-file-unknown"),
                };
            }
            Some(dir) => match dir.as_str().map(Path::new) {
                Some(dir) if dir.is_absolute() => Some(dir),
                _ => {
                    return Route::Refuse {
                        cause: "pi-session-dir-invalid",
                    };
                }
            },
        }
    } else {
        None
    };
    let switched = lane.account != r.account;
    // Claude Code alone resumes across accounts. No cross-account resume of
    // a Codex or Copilot session has been observed, a Codex balance lifts
    // most of its walls, and this fleet has one Copilot account; the lookup
    // below would decide for them too. A switch with no account named, or
    // no directory to key the Claude store by, has no store to ask.
    let resumable_switch = match harness {
        Harness::Claude => r.account.is_some() && lane.mail_root.is_some(),
        Harness::Codex | Harness::Copilot | Harness::Pi => false,
    };
    if switched && !(resumable_switch && destination.is_some()) {
        return Route::Fresh {
            cause: Some("account-switched"),
        };
    }
    // A session the destination home does not hold by its fixed id cannot
    // be resumed there, whatever the record says of the account; a store
    // that cannot be read refuses before any window, never a resume of an
    // unproven session nor a fresh start over one that may stand.
    let cwd = match harness {
        Harness::Claude | Harness::Pi => lane.mail_root.as_deref().map(Path::new),
        Harness::Codex | Harness::Copilot => Some(Path::new("")),
    };
    let file = if let (Some(home), Some(cwd)) = (pi_dir.or(destination), cwd) {
        match owner(harness, home, cwd, &session_id) {
            Reading::Live(ResumeFile {
                path,
                cwd: recorded,
            }) if recorded
                .as_deref()
                .is_none_or(|recorded| same_directory(recorded, Path::new(&r.mail_root))) =>
            {
                Some(path)
            }
            Reading::Unreadable {
                cause: session::CLAUDE_PROJECT_AMBIGUOUS,
            } => {
                return match handoff {
                    Some(Relaunch::Fresh) => Route::Fresh {
                        cause: Some("session-retired"),
                    },
                    _ => Route::Refuse {
                        cause: CLAUDE_LEGACY_RESUME,
                    },
                };
            }
            // On a switch today's answer was always a fresh start, and a
            // fresh start on a new id overwrites nothing: every answer that
            // does not prove this lane's session under the request's account
            // starts fresh. The refusals stay on the same account, where a
            // fresh start could run beside a session that may stand.
            Reading::Live(_) | Reading::Gone | Reading::Unreadable { .. } if switched => {
                return Route::Fresh {
                    cause: Some("account-switched"),
                };
            }
            Reading::Live(_) => {
                return Route::Refuse {
                    cause: "session-owned-elsewhere",
                };
            }
            Reading::Gone => {
                return Route::Fresh {
                    cause: Some("session-absent"),
                };
            }
            Reading::Unreadable { cause } => return Route::Refuse { cause },
        }
    } else if harness == Harness::Pi {
        return Route::Refuse {
            cause: "pi-session-cwd-missing",
        };
    } else {
        None
    };
    match handoff {
        Some(Relaunch::Resume) | None => Route::Resume {
            session_id,
            home: None,
            file,
        },
        Some(Relaunch::Fresh) => Route::Fresh {
            cause: Some("session-retired"),
        },
    }
}

/// A worktree the package made with `create --no-checkout` is a claim: its
/// index read from `HEAD`, no file written, marked
/// `kendex-worktree.checkoutMode claim` in its own config. A local window
/// never opens in one: the package's guarded reuse (`create ITEM --reuse
/// --keep-on-conflict --keep-published`, without `--keep-published` where
/// the package predates it, [`keeps_published`]) first writes the lane's
/// branch into it with the tree's links, and keeps a tree without the base
/// (a conflict, uncommitted work, a detached HEAD) on its own head,
/// `Ok(true)`, which the launch refuses ([`tree_unrebased`]). That reuse
/// marks the claim `checkoutMode checkout`, and every later launch in it
/// asks the package again: the tree rebases onto the base where it can,
/// and one still kept refuses again rather than start a session on it.
/// `--keep-published` keeps a clean tree at its published head, as every
/// reuse does, since a rebase there leaves a map no merge of that head
/// consumes and `remove` refuses on it. A directory the package never
/// marked, a directory outside git included, stands as it is, `Ok(false)`.
/// `Err` is the cause the launch fails with before any window: the mark
/// unread, the item another session's, the package's refusal or no
/// answer, or a reuse that handed back another tree than `dir`.
fn reuse_claim(
    command: &LaunchCommand,
    cli: &Path,
    item: &str,
) -> std::result::Result<bool, String> {
    let run = |operation, args: &[&str]| {
        let failed = |error: agent_runtime::Error| Package::Failed(error.to_string());
        let start = command
            .prepare_setup(
                cli.display().to_string(),
                args.iter().map(|arg| (*arg).to_owned()).collect(),
            )
            .map_err(failed)?;
        start.publish_inputs().map_err(failed)?;
        package(
            Path::new("/bin/sh"),
            &command.cwd,
            operation,
            &["-c", &start.line],
            WORKTREE_BOUND,
        )
    };
    let mut args = vec!["create", item, "--reuse", "--keep-on-conflict"];
    if keeps_published(run(
        "keep-published-probe",
        &["create", item, "--keep-published"],
    ))? {
        args.push("--keep-published");
    }
    let reused = run("reuse", &args);
    let (path, unrebased) = match reused {
        Ok(path) => (path, false),
        Err(Package::Unrebased(path)) => (path, true),
        Err(Package::Owned) => return Err("item-owned exit=75".to_owned()),
        Err(Package::Failed(cause)) => return Err(format!("worktree-failed {cause}")),
        Err(Package::Unknown(cause)) => return Err(format!("worktree-reuse-unknown {cause}")),
    };
    if !same_directory(Path::new(&path), &command.cwd) {
        return Err(format!("worktree-reuse-elsewhere path={path}"));
    }
    Ok(unrebased)
}

/// Whether the worktree package at `cli` takes `--keep-published`, read
/// before the reuse passes it, so a package that predates the option
/// reuses as it did before and still answers 76 for a tree it keeps. Its
/// parser refuses `create ITEM --keep-published` before any action: with
/// `keep-mode-required` where it knows the option, with
/// `create-option-unknown` where it does not. `Err` is any other answer,
/// the cause the launch fails with.
fn keeps_published(
    answer: std::result::Result<String, Package>,
) -> std::result::Result<bool, String> {
    const KNOWN: &str = "exit=1 worktree-keep-mode-required: --keep-published";
    const UNKNOWN: &str = "exit=1 worktree-create-option-unknown: --keep-published";
    match answer {
        Err(Package::Failed(cause)) if cause == KNOWN => Ok(true),
        Err(Package::Failed(cause)) if cause == UNKNOWN => Ok(false),
        Err(Package::Failed(cause)) => Err(format!("worktree-probe-failed {cause}")),
        Ok(_) => Err("worktree-probe-failed exit=0".to_owned()),
        Err(Package::Owned) => Err("worktree-probe-failed exit=75".to_owned()),
        Err(Package::Unrebased(_)) => {
            Err(format!("worktree-probe-failed exit={REUSE_UNREBASED_EXIT}"))
        }
        Err(Package::Unknown(cause)) => Err(format!("worktree-probe-unknown {cause}")),
    }
}

/// Read only the worktree package's mark. A checkout can supply a config
/// file, but the host need not discover the repo or follow any includes.
fn checkout_mode(checkout: &marker::Checkout) -> std::result::Result<String, String> {
    let config = checkout.git_dir.join("config.worktree");
    match std::fs::symlink_metadata(&config) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err("worktree-mode-unread not-file".into()),
        Err(e) => return Err(format!("worktree-mode-unread {}", e.kind())),
    }
    git_line(
        Path::new("/"),
        "checkout-mode",
        &[
            "config",
            "--file",
            &config.display().to_string(),
            "--no-includes",
            "--get",
            "--default",
            "",
            "kendex-worktree.checkoutMode",
        ],
    )
    .map_err(|cause| format!("worktree-mode-unread {cause}"))
}

/// The item's standing handoff route, where its state file holds a
/// `handoff` record no session has resumed (`resumed_at` unset): the
/// record's `relaunch` word, `fresh` where it names none. `None` with no
/// state file, no record, or a consumed one.
fn standing_handoff(run: &Run, item: &str) -> Result<Option<Relaunch>> {
    let path = state::item_path(&run.settings.state_dir, item);
    let Some(snapshot) = super::snapshot(&path)? else {
        return Ok(None);
    };
    let Some(handoff) = record::field::<Value>(&path, &snapshot.doc, "handoff")? else {
        return Ok(None);
    };
    if handoff.get("resumed_at").is_some_and(|v| !v.is_null()) {
        return Ok(None);
    }
    let route = handoff
        .get("relaunch")
        .cloned()
        .and_then(|v| serde_json::from_value::<Relaunch>(v).ok())
        .unwrap_or(Relaunch::Fresh);
    Ok(Some(route))
}

/// What a launch resolved before any window opened: the harness, the fleet
/// server and session, and the spelled command.
struct LaunchPrep {
    target: Target,
    home: Option<PathBuf>,
    /// The launch names no home (`LaunchHome::cleared`).
    home_implicit: bool,
    pi_session_dir: Option<PathBuf>,
    server: Server,
    session: String,
    command: LaunchCommand,
    floor: SessionFloor,
    /// How the launch directory came to be trusted, where a home was
    /// prepared.
    trust: Option<trust::Prepared>,
    /// What the harness may reach inside its wrapper.
    granted: super::grants::Granted,
    worktree_cli: Option<PathBuf>,
}

const LAUNCH_PROGRAM: &str = "program";
const SKIPPED_PROGRAMS: &str = "program_skipped";

#[allow(
    clippy::print_stderr,
    reason = "the launch reports which executable replaced the opener's PATH choice"
)]
fn note_program_choice(item: &str, program: &str, skipped: &[PathBuf]) {
    if !skipped.is_empty() {
        eprintln!(
            "orch-runtime: harness-program-selected item={item} skipped={skipped:?} program={program:?}"
        );
    }
}

/// The sign-in of the named Claude account a local lane bills, a Pi
/// `pi-claude/` seat among them, at `now`, as the reader judges it
/// ([`agent_runtime::accounts::usage::SignIn::launch`]): the window's
/// inherited credentials never sign it in, and an account holding no
/// sign-in refuses before any window opens. A lane billing no named Claude
/// account signs in as it did.
fn lane_sign_in(
    settings: &Settings,
    harness: Harness,
    r: &LaunchLane,
    now: u64,
) -> agent_runtime::Result<Option<ClaudeSignIn>> {
    use agent_runtime::accounts::usage;
    let billed = harness.billed(r.model.as_deref().unwrap_or_default());
    let Some(account) = r
        .account
        .as_deref()
        .filter(|_| billed == Some(Harness::Claude))
    else {
        return Ok(None);
    };
    let files = usage::token_files(&settings.controller.account_tokens)?;
    usage::sign_in(Harness::Claude, account, &files, now)
        .launch(account, &files)
        .map(Some)
}

/// Resolve everything a local launch can refuse before it opens a window:
/// the harness, the fleet server and session, the working directory, the
/// home with its trust record and harness gate, the program and the brief
/// file, and the command. A failure here is knowable
/// before the effect starts anything. A resumed session is the floor the
/// outcome binds (its id is known), and the command continues it rather
/// than fixing a fresh id.
fn prepare_launch(
    operation: &Operation,
    run: &Run,
    r: &LaunchLane,
    lane: &Lane,
    local: &LocalLaunch,
    route: &Route,
    (copilot, setup_only): (Option<&CopilotLaunch>, bool),
) -> std::result::Result<LaunchPrep, Unready> {
    let settings = run.settings;
    let harness = Harness::parse(&r.harness)
        .ok_or_else(|| refused("harness-unknown", &[("harness", &r.harness)]))?;
    let LocalLaunch {
        checkout, fleet, ..
    } = local;
    let cwd = &checkout.root;
    if harness == Harness::Claude
        && agent_runtime::confine::answer(agent_runtime::confine::Host::this(), harness)
            == agent_runtime::confine::Answer::Confined
        && let Route::Resume {
            session_id,
            home: Some(home),
            file,
        } = route
    {
        let expected =
            session::claude_owned_project(&home.home, cwd).join(format!("{session_id}.jsonl"));
        // Older lane records may omit their checkout. Only those skipped
        // the route's ownership read and still need a fixed-id lookup here.
        let read = match file {
            Some(path) => Reading::Live(path.clone()),
            None => operation
                .resume_file(harness, &home.home, cwd, session_id)
                .map(|record| record.path),
        };
        match read {
            Reading::Live(file) if file == expected => {}
            Reading::Live(file) => {
                return Err(refused(
                    CLAUDE_LEGACY_RESUME,
                    &[
                        ("session", session_id),
                        ("path", &file.display().to_string()),
                        ("recovery", FRESH_HANDOFF),
                    ],
                )
                .into());
            }
            Reading::Gone => {
                return Err(refused("session-missing", &[("session", session_id)]).into());
            }
            Reading::Unreadable { cause } => {
                return Err(refused(cause, &[("session", session_id)]).into());
            }
        }
    }
    let brief = if setup_only {
        None
    } else {
        let opening = opening_brief(r, lane, harness)?;
        Some(
            operation
                .hold_brief(&lane_brief(
                    &opening,
                    lane,
                    harness,
                    &r.item,
                    settings.lane_output.get()?,
                ))
                .map_err(Error::from)?,
        )
    };
    let recorded = match route {
        Route::Resume { home, .. } => home.clone(),
        Route::Fresh { .. } | Route::Refuse { .. } => None,
    };
    // A seat of another harness bills the launch and is not its home: a Pi
    // lane on a Claude seat runs on Pi's own root, kept as an accountless
    // launch keeps it, so the root stands before the gate reads it.
    let kept = match &r.account {
        Some(_) if harness.account_var(r.model.as_deref()) == harness.home_var() => None,
        Some(_) => accountless_kept(&settings.inherited(), harness, None, None),
        None => accountless_kept(
            &settings.inherited(),
            harness,
            recorded,
            fleet.served.as_deref(),
        ),
    };
    let permission = r.permission_words();
    let confinement = copilot.map_or_else(
        || confine::answer(confine::Host::this(), harness),
        CopilotLaunch::confinement,
    );
    let homes = launch_home(
        &settings.inherited(),
        harness,
        r.account.as_deref(),
        r.model.as_deref(),
        kept.as_ref(),
        cwd,
        LaunchPurpose::Lane {
            copilot_confined: harness == Harness::Copilot
                && confinement == confine::Answer::Confined,
            bypass: agent_runtime::launch::full_bypass(
                harness,
                settings.launch.permission.get()?,
                &permission,
            ),
        },
    )?;
    if harness == Harness::Pi
        && let Some(home) = homes.sessions.as_deref()
    {
        gate::local_pi_model(home, r.model.as_deref()).map_err(Unready::Gate)?;
    }
    let pi_worker = harness == Harness::Pi && confinement == confine::Answer::Confined;
    let pi_session_dir = if pi_worker {
        let home = homes
            .sessions
            .as_deref()
            .ok_or_else(|| refused("home-unresolved", &[]))?;
        Some(match route {
            Route::Resume { .. } => {
                record::field::<PathBuf>(Path::new(&r.mail_root), &lane.extra, PI_SESSION_DIR)?
                    .ok_or_else(|| refused("pi-session-dir-missing", &[]))?
            }
            Route::Fresh { .. } | Route::Refuse { .. } => operation.pi_session_dir(home, cwd)?,
        })
    } else {
        None
    };
    let floor = match (route, pi_session_dir.as_deref(), &homes.sessions) {
        (Route::Resume { session_id, .. }, _, _) => SessionFloor::Fixed(session_id.clone()),
        (Route::Fresh { .. }, Some(_), _) => operation.pi_session_floor()?,
        (Route::Fresh { .. }, None, Some(home)) => {
            operation.session_floor(harness, home, cwd, copilot)?
        }
        (Route::Fresh { .. }, None, None) => SessionFloor::Baseline(Vec::new()),
        (Route::Refuse { .. }, _, _) => {
            unreachable!("a refuse route fails before prepare_launch")
        }
    };
    let fresh_session_id = match route {
        Route::Fresh { .. } => floor.session_id(),
        Route::Resume { .. } | Route::Refuse { .. } => None,
    };
    let (mut intent, _) = build_launch(
        &settings.launch,
        &settings.engine,
        &Spec {
            harness,
            home: homes.named.as_deref(),
            account: homes.account.as_deref(),
            model: r.model.as_deref(),
            effort: r.effort.as_deref(),
            agent: Some(&r.item),
            cwd,
            brief: brief.as_deref(),
            permission: None,
            question_tool: QuestionTool::Off,
            compaction: lane_compaction(harness),
            session_id: fresh_session_id.filter(|_| !pi_worker),
            extra_args: &permission,
            opener: &super::opener_env(harness, r.model.as_deref()),
            claude_sign_in: lane_sign_in(settings, harness, r, operation.wall_secs())?,
        },
    )?;
    if let Some(copilot) = copilot {
        intent.program = Some(copilot.program().to_owned());
    }
    lane_words(
        &mut intent,
        cwd,
        operation.intent_id(),
        settings.merge_autonomy.as_deref(),
    );
    if homes.cleared {
        intent.env_remove.push(harness.home_var().to_owned());
    }
    if let Route::Resume {
        session_id, file, ..
    } = route
    {
        intent.resume = Some(Resume {
            session_id: session_id.clone(),
            session_file: if pi_worker { file.clone() } else { None },
        });
    }
    let worktree_cli = setup_only
        .then(|| worktree_entry(&settings.worktree_cli))
        .transpose()?;
    let granted = super::grants::of(
        operation,
        settings,
        checkout,
        &super::grants::LaneLaunch {
            harness,
            account: r.account.as_deref().map(Path::new),
            homes: &homes,
            lane,
            session_id: floor.session_id(),
            confinement,
            pi_session_dir: pi_session_dir.as_deref(),
            program: intent.program.as_deref(),
            worktree_cli: worktree_cli.as_deref(),
            model: intent.model.as_deref(),
            setup_only,
        },
    )?;
    if let Some(dir) = &pi_session_dir {
        configure_pi_worker(&mut intent, dir, fresh_session_id, granted.pi_extension())?;
    }
    if granted.clears_claude_project_name() {
        // The bridge's path resolver and the Claude child must use the same cwd slug.
        intent.env_remove.push(CLAUDE_PROJECT_NAME_VAR.to_owned());
    }
    for (name, value) in granted.env() {
        intent.env.insert(name, value);
    }
    intent.env.extend(granted.user_settings_env());
    let needs_project_version =
        harness == Harness::Claude && intent.env.contains_key(CLAUDE_PROJECT_NAME_VAR);
    let confined = granted.answer == confine::Answer::Confined;
    if confined && checkout.common != checkout.git_dir {
        // Git must cross the bind boundary between the main checkout's
        // installed packages and its common Git directory.
        intent
            .env
            .insert("GIT_DISCOVERY_ACROSS_FILESYSTEM".to_owned(), "1".to_owned());
    }
    if let Some(selected) = &granted.selected_program {
        if needs_project_version {
            Operation::check_claude_project_version(&selected.program, &selected.version)?;
        }
        intent.program = Some(selected.program.clone());
    }
    intent.grants = Some(granted.grants.clone());
    // A local lane signs in on this machine, so its build decides its tier.
    let command = operation.build_local(&mut intent)?;
    if !confined {
        check_program(&command)?;
    }
    Ok(LaunchPrep {
        granted,
        worktree_cli,
        target: Target::new(&settings.engine.harness_binaries, harness)?,
        home: homes.sessions,
        home_implicit: homes.cleared,
        pi_session_dir,
        server: fleet.server.clone(),
        session: fleet.session.clone(),
        command,
        floor,
        trust: homes.trust,
    })
}

/// A preparation refusal as the launch's observation: its key as `cause`
/// and every value it acted on beside it (the path, the harness, the
/// program), so the record a person reads names what to repair; a
/// dependency's own cause rides as `detail`, or as `detail_cause` where the
/// refusal names a `detail` of its own.
fn refusal_observation(e: &crate::error::Error) -> Value {
    let fields = e.fields();
    let cause_as = if fields.iter().any(|(field, _)| field == "detail") {
        "detail_cause"
    } else {
        "detail"
    };
    let mut observation = json!({"cause": e.key()});
    for (field, value) in fields {
        let field = if field == "cause" { cause_as } else { &field };
        observation[field] = json!(value);
    }
    observation
}

/// The fleet server a local window opens on, its session, and the home it
/// hands an accountless Codex or Claude pane, resolved once before the
/// route and the preparation read them.
pub(super) struct Fleet {
    pub server: Server,
    pub session: String,
    pub served: Option<PathBuf>,
}

struct LocalLaunch {
    fleet: Fleet,
    checkout: marker::Checkout,
    retained: bool,
}

/// A lane runs with the harness's own compaction off where it has a word
/// for it, since orch's handoff mark judges the window.
fn lane_compaction(harness: Harness) -> Compaction {
    match harness.compaction_off_words() {
        Some(_) => Compaction::Off,
        None => Compaction::Native,
    }
}

/// The lane's origin and launch identity travel in its launch context.
/// Clear the owner's email so the worker writes under its own identity.
/// The overseer's merge consent travels too where its settings make a
/// lane ask, any value but `auto` as `orch-env` reads it: a lane's own
/// settings read may not see the overseer's environment or private env
/// file. An `auto` travels never, so it cannot replace an `ask` the lane
/// inherits from its tmux session or reads from its own settings.
fn lane_words(intent: &mut LaunchIntent, cwd: &Path, attempt: &str, merge_autonomy: Option<&str>) {
    intent
        .env
        .insert(state::LANE_ATTEMPT_ENV.to_owned(), attempt.to_owned());
    if let Some(consent) = merge_autonomy.filter(|consent| *consent != "auto") {
        intent.env.insert(
            crate::settings::MERGE_AUTONOMY_KEY.to_owned(),
            consent.to_owned(),
        );
    }
    intent
        .env
        .insert("KENDEX_USER_EMAIL".to_owned(), String::new());
    intent
        .env
        .insert("KENDEX_LANE_ORIGIN".to_owned(), cwd.display().to_string());
}

/// An outcome once the window exists: the pane is carried on `launch` so a
/// reconcile can re-observe it, and written on the observation. The server
/// start travels with the pane, so the lane's pane key carries it.
fn with_pane(opened: &OpenedPane, outcome: EffectOutcome) -> EffectOutcome {
    let Some(tmux) = opened.tmux() else {
        return outcome;
    };
    let mut outcome = outcome;
    outcome.annotate("pane", json!(tmux.pane));
    outcome.annotate("server", json!(tmux.server));
    outcome.with_wire(Wire {
        launch: Some(LaunchIdentity {
            pane: Some(tmux.pane.clone()),
            server: Some(tmux.server),
            server_start: Some(tmux.server_start),
            pid: None,
            start: None,
        }),
        ..Wire::default()
    })
}

/// The pane stands but nothing is settled: `unconfirmed`, the pane kept for
/// the next reconcile with the obligations the intent recorded.
fn launch_pane_unconfirmed(
    operation: Operation,
    opened: &OpenedPane,
    observation: Value,
) -> EffectOutcome {
    with_pane(opened, operation.hold(observation))
}

/// The recorded pane read gone, or its server gone or replaced with it: the
/// pane was discharged by that read, and the identity the set recorded is
/// read here through the one identity reader, never settled by the pane's
/// disappearance: `failed` once both are discharged, else `unconfirmed` with
/// the identity standing. The pane stays on `launch` for the record.
fn launch_pane_gone(
    mut operation: Operation,
    opened: &OpenedPane,
    cause: &'static str,
    observation: Value,
) -> Result<EffectOutcome> {
    let mut observation = observation;
    let cause = opened
        .tmux()
        .and_then(|tmux| operation.startup_refusal(&tmux.pane))
        .unwrap_or(cause);
    observation["cause"] = json!(cause);
    if let Some(identity) = &opened.identity {
        observation["identity"] = json!(match operation.read_process(identity)? {
            ProcessRead::Live => "live",
            ProcessRead::Gone => "gone",
            ProcessRead::Stale { .. } => "stale",
            ProcessRead::Unreadable { .. } => "unreadable",
        });
    }
    operation.read_receipt()?;
    // Every recorded process is read by its own key, the receipt's registered
    // pid and any foreground read on the way included: a survivor still live
    // holds the launch, one read gone lets it settle.
    operation.read_standing_processes()?;
    Ok(with_pane(
        opened,
        operation.settle(Word::Failed, observation),
    ))
}

/// The host a request names: a local window, the cloud kind, or a
/// provider's path. `L` is what a local window carries once a launch has
/// resolved it, its fleet server; a reconcile's reading of a record
/// carries nothing.
enum Surface<'a, L = ()> {
    Local(L),
    Cloud,
    Hosted(&'a str),
}

/// The surface a record's or a request's `host` names.
fn surface_of(host: Option<&str>) -> Surface<'_> {
    match host {
        None | Some("") | Some("local") => Surface::Local(()),
        Some(CLOUD_KIND) => Surface::Cloud,
        Some(provider) => Surface::Hosted(provider),
    }
}

/// The scripts directory the provider and the worktree package run from.
fn scripts_dir(settings: &Settings) -> PathBuf {
    crate::watch::overseer::scripts_dir(&settings.roots.project)
}

/// The launch observation's members holding the stderr of the provider's
/// create that answered.
const CREATE_STDERR: &str = "create_stderr";
const CREATE_STDERR_ELIDED: &str = "create_stderr_elided";

/// The launch observation's members only the launcher establishes: the
/// confinement of the pane, the stderr of the provider's create and why a
/// local Copilot lane's model list was not read.
const LAUNCHER_READINGS: [&str; 10] = [
    "confinement",
    PRIVATE_SETTINGS_BINDS,
    CREATE_STDERR,
    CREATE_STDERR_ELIDED,
    COPILOT_MODEL_LIST_UNAVAILABLE,
    LAUNCH_PROGRAM,
    SKIPPED_PROGRAMS,
    "startup_output",
    "startup_output_unread",
    "retention_set",
];

pub(super) fn launch_effect(run: &Run, intent: &Intent, r: &LaunchLane) -> Result<EffectOutcome> {
    let operation = super::lane_operation::open(run, intent)?;
    let snapshot = super::lane_snapshot_for_intent(run.engine.path, &intent.id)?;
    let lane = &snapshot.lane;
    let relaunch = LaneMembers::of(run.engine.path, intent)?
        .selection
        .is_some_and(|s| s.relaunch);
    // A local window's fleet server is resolved before the route, which
    // reads a record with no home under the home that server hands its
    // panes; one that cannot be resolved fails before anything opens.
    let surface = match surface_of(r.host.as_deref()) {
        Surface::Local(()) => {
            let worktree = Path::new(&r.mail_root);
            let local = check_directory("cwd-missing", worktree)
                .map_err(Error::from)
                .and_then(|()| recorded_checkout(run, intent, lane, worktree));
            let checkout = match local {
                Ok(checkout) => checkout,
                Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
            };
            match local_fleet(run, &operation, r, &snapshot) {
                Ok(fleet) => Surface::Local(LocalLaunch {
                    fleet,
                    checkout,
                    retained: relaunch,
                }),
                Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
            }
        }
        Surface::Cloud => Surface::Cloud,
        Surface::Hosted(provider) => Surface::Hosted(provider),
    };
    let served = match &surface {
        Surface::Local(local) => local.fleet.served.as_deref(),
        Surface::Cloud | Surface::Hosted(_) => None,
    };
    let mut route = relaunch_route(run, &operation, lane, r, served)?;
    // A destination session store that could not be read, or a bound
    // session another directory owns, refuses before any window opens,
    // nothing recorded.
    if let Route::Refuse { cause } = &route {
        let observation = if *cause == CLAUDE_LEGACY_RESUME {
            json!({"cause": cause, "session": lane.session_id, "recovery": FRESH_HANDOFF})
        } else {
            json!({"cause": cause})
        };
        return Ok(operation.settle(Word::Failed, observation));
    }
    // Whether the launch re-enters a standing record, as the transition
    // judged it: the provider then reuses the worktree it holds.
    let mut outcome = match surface {
        Surface::Local(local) => local_launch(run, operation, r, lane, &local, &route, intent)?,
        Surface::Hosted(provider) => {
            let mut sandbox = HostSandbox {
                writing_relaunch: intent
                    .extra
                    .contains_key(crate::ops::lane::WRITING_RELAUNCH),
                ..HostSandbox::default()
            };
            let mut outcome =
                hosted_launch(run, operation, r, lane, provider, relaunch, &mut sandbox)?;
            if sandbox.stands {
                outcome.annotate(SANDBOX, json!(STANDING));
            }
            if sandbox.private_unread {
                outcome.annotate("private_unread", json!(r.item));
            }
            if sandbox.created && !sandbox.harness_asked && outcome.failed() {
                outcome.annotate(HARNESS_UNSTARTED, json!(true));
            }
            if !sandbox.notices.lines.is_empty() {
                outcome.annotate(CREATE_STDERR, json!(sandbox.notices.lines));
            }
            if sandbox.notices.elided > 0 {
                outcome.annotate(CREATE_STDERR_ELIDED, json!(sandbox.notices.elided));
            }
            // A parked lane whose provider holds no sandbox for it resumed
            // nothing: its disk, session and mailbox went with the sandbox.
            if sandbox.start == Some(hosted::Started::Unknown) {
                outcome.annotate("host_start", json!(hosted::ITEM_UNKNOWN));
                if !sandbox.writing_relaunch {
                    route = Route::Fresh {
                        cause: Some("sandbox-absent"),
                    };
                }
            }
            if outcome.failed()
                && sandbox.park.is_some_and(|park| {
                    sandbox_kept(relaunch, park, sandbox.start, sandbox.create_unclaimed)
                })
            {
                outcome.annotate(crate::ops::lane::SANDBOX_KEPT, json!(true));
            }
            outcome
        }
        Surface::Cloud => cloud_launch(run, operation, lane, r)?,
    };
    outcome.annotate("route", json!(route.word()));
    if let Some(cause) = route.cause() {
        outcome.annotate("route_cause", json!(cause));
    }
    Ok(outcome)
}

fn recorded_checkout(
    run: &Run,
    intent: &Intent,
    lane: &Lane,
    worktree: &Path,
) -> Result<marker::Checkout> {
    let members = LaneMembers::of(run.engine.path, intent)?;
    let retained = members
        .selection
        .is_some_and(|selection| selection.relaunch);
    let checkout =
        crate::ops::admission::local_checkout(run.settings, worktree, Some(lane), retained)?;
    if members.launch_checkout.is_some_and(|saved| {
        saved.root != checkout.root || saved.common.is_some_and(|common| common != checkout.common)
    }) {
        return Err(refused(
            "checkout-registration",
            &[("cause", "intent-mismatch")],
        ));
    }
    Ok(checkout)
}

/// The window on the fleet server and the wait for the harness in it: the
/// one route a local lane and the ssh client of a hosted one share. The
/// phases are recorded before each wait, so a crash leaves a step a
/// reconcile can resume from.
#[allow(clippy::too_many_arguments)]
fn open_and_confirm(
    mut operation: Operation,
    r: &LaunchLane,
    server: &Server,
    session: &str,
    floor: &SessionFloor,
    command: &LaunchCommand,
    harness: Harness,
    owns: &dyn Fn(&str) -> bool,
    sessions: Sessions,
    before_line: impl FnOnce(&Pane) -> agent_runtime::Result<()>,
) -> Result<EffectOutcome> {
    // The server, the floor and the home the sessions are read under are
    // recorded before the window opens, so a crash in the open leaves a
    // phase a reconcile can resume: it adopts the pane this launch's receipt
    // names, fails the recorded pane that never registered, or fails
    // `nothing-opened`.
    let (home, home_implicit) = match &sessions {
        Sessions::Store {
            home,
            home_implicit,
            ..
        } => (*home, *home_implicit),
        Sessions::Hosted { .. } => (None, false),
    };
    let mut opening = match operation.opening(server, floor, None, home, home_implicit) {
        Ok(opening) => opening,
        Err(e) => {
            return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
        }
    };
    if let Sessions::Hosted {
        mail_root,
        session_rows_at_launch,
    } = &sessions
    {
        opening.hosted_mail_root.clone_from(mail_root);
        opening.session_rows_at_launch = *session_rows_at_launch;
    }
    if let Sessions::Store { pi_session_dir, .. } = &sessions {
        opening.pi_session_dir = pi_session_dir.map(Path::to_path_buf);
    }
    // The relaunch has retired the predecessor. Read its last possible
    // row now, before the new window can start a hook, and keep the
    // boundary through reconciliation of this opening. Claude's hooks and
    // Pi's carrier write the lane's turn rows here.
    if matches!(harness, Harness::Claude | Harness::Pi)
        && let Sessions::Store { cwd, .. } = &sessions
    {
        let file = marker::mailbox_path(cwd, &r.item).join(rows::LANE_FILE);
        opening.session_rows_at_launch = match rows::last_position(&file) {
            Reading::Live(position) => Some(position),
            Reading::Gone => Some(0),
            Reading::Unreadable { .. } => None,
        };
    }
    operation.record_phase(Phase::Opening {
        opening: opening.clone(),
    })?;
    let retain = matches!(&sessions, Sessions::Store { .. });
    let mut retention = None;
    let pane = match operation.open_window_with(
        server,
        session,
        &r.item,
        command,
        &opening,
        |operation, pane| {
            before_line(pane)?;
            if retain && let Ok(token) = operation.standing_pane(pane.clone()) {
                retention = Some((pane.clone(), operation.keep_pane(&token).err()));
            }
            Ok::<(), agent_runtime::Error>(())
        },
    )? {
        Ok(pane) => pane,
        // Refused before the launcher was asked: `arm` failed before the
        // receipt or window was recorded, so nothing stands and the launch
        // fails with its cause.
        Err(OpenRefusal::Refused(e)) => {
            return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
        }
        // The launcher was asked and did not answer: a window may stand
        // that nothing registers, an obligation the reconcile reads; the
        // intent stays open with it.
        Err(OpenRefusal::Unanswered { refusal }) => {
            return Ok(operation.hold(json!({
                "phase": "opening",
                "note": "window-unread",
                "cause": refusal.key(),
            })));
        }
        Err(OpenRefusal::BeforeLine { refusal }) => {
            let cause = refusal.key();
            let detail = refusal.to_string();
            let mut outcome = operation.settle(
                Word::Failed,
                json!({
                    "phase": "opening",
                    "note": "before-launch-line-failed",
                    "callback": refusal_observation(&Error::from(refusal)),
                    "detail": detail,
                }),
            );
            if !outcome.notes("cause") {
                outcome.annotate("cause", json!(cause));
            }
            return Ok(outcome);
        }
        // The window opened and its line did not type. Its one pane was
        // closed by exact id: closed or gone, the launch fails with nothing
        // standing; a close the host did not answer for leaves the recorded
        // pane for the reconcile at `opening`, the intent open.
        Err(OpenRefusal::LineUnsent { refusal }) => {
            let reset = retention
                .as_ref()
                .and_then(|(pane, _)| operation.standing_pane(pane.clone()).ok())
                .and_then(|token| operation.end_pane_retention(&token, false).err());
            let mut outcome = operation.settle(
                Word::Failed,
                json!({
                    "phase": "opening",
                    "note": "launch-line-unsent",
                    "refusal": refusal.key(),
                    "retention_set": retention.and_then(|(_, error)| error.map(|e| e.key())),
                }),
            );
            if let Some(error) = reset {
                outcome.annotate("retention_reset", json!(error.key()));
            }
            if !outcome.notes("cause") {
                outcome.annotate("cause", json!("launch-line-unsent"));
            }
            return Ok(outcome);
        }
    };
    let mut opened = opening.into_opened(pane.id.clone(), None)?;
    // The window exists and the line is typed: the window-opened phase is
    // recorded before the wait, the receipt standing until it is read.
    operation.record_phase(Phase::WindowOpened {
        opened: opened.clone(),
    })?;
    let retained = matches!(retention, Some((_, None)));
    let polled = operation.await_state(&pane, harness, owns, None, &up, retained)?;
    // The identity the judge read is the attempt's from here: written into
    // the phase with the receipt read, so a reconcile of an intent left open
    // confirms that process and no other.
    if let Polled::Ready { identity }
    | Polled::Pending {
        identity: Some(identity),
        ..
    } = &polled
    {
        operation.record_identity(&mut opened, identity)?;
    }
    let mut outcome = finish_retention(operation, &opened, &pane, retain, |operation| {
        launch_outcome(
            operation, harness, sessions, session, &r.item, &opened, polled,
        )
    })?;
    if let Some((_, Some(error))) = retention {
        outcome.annotate("retention_set", json!(error.key()));
    }
    Ok(outcome)
}

fn finish_retention(
    mut operation: Operation,
    opened: &OpenedPane,
    pane: &Pane,
    retain: bool,
    judge: impl FnOnce(Operation) -> Result<EffectOutcome>,
) -> Result<EffectOutcome> {
    if retain && let Ok(token) = operation.standing_pane(pane.clone()) {
        match operation.end_pane_retention(&token, true) {
            Ok(Some(capture)) => {
                let mut observation = match capture {
                    Ok(lines) => json!({"startup_output": lines}),
                    Err(error) => json!({"startup_output_unread": error.key()}),
                };
                if let host::Close::Unreadable { .. } = operation.close_pane(token)? {
                    observation["observed"] = json!("present");
                    observation["cause"] = json!("startup-pane-close-unconfirmed");
                    return Ok(launch_pane_unconfirmed(operation, opened, observation));
                }
                observation["observed"] = json!("gone");
                return launch_pane_gone(operation, opened, "pane-gone", observation);
            }
            Ok(None) => {}
            Err(error) => {
                let mut outcome = judge(operation)?;
                outcome.annotate("retention_reset", json!(error.key()));
                return Ok(outcome);
            }
        }
    }
    judge(operation)
}

/// The fleet server a local lane's window opens on, and the home it hands
/// an accountless Codex or Claude pane, read from the server's own
/// environment.
fn local_fleet(
    run: &Run,
    operation: &Operation,
    r: &LaunchLane,
    snapshot: &super::LaneIntentSnapshot,
) -> Result<Fleet> {
    let doc_session = fleet_tmux_session(run.engine.path)?;
    let exact = if snapshot.intent.transfer_socket().is_none() {
        let route: Option<TmuxLaunchRoute> =
            record::field(run.engine.path, &snapshot.intent.extra, TMUX_LAUNCH_ROUTE)?;
        match route {
            Some(route) => super::local_launch_endpoint(
                run,
                route,
                snapshot.overseer.as_ref(),
                &snapshot.lane_tmux_servers,
                matches!(
                    run.settings.lane_relaunch,
                    Some(super::relaunch::LaunchReach::AfterClose)
                ),
            )?,
            None => None,
        }
    } else {
        None
    };
    let (server, session) = match exact {
        Some(super::LaunchEndpoint::Exact {
            server,
            create_session,
        }) => operation.live_fleet_server(server, doc_session.as_deref(), create_session)?,
        Some(super::LaunchEndpoint::Restart {
            previous,
            controller,
        }) => operation.restart_fleet_server(
            &previous,
            controller.as_ref(),
            doc_session.as_deref(),
        )?,
        None => operation.fleet_server(None, doc_session.as_deref())?,
    };
    let served = match (Harness::parse(&r.harness), &r.account) {
        (Some(harness @ (Harness::Codex | Harness::Claude)), None) => {
            agent_runtime::effects::server_home(&server, &session, harness)?
        }
        (Some(Harness::Codex | Harness::Claude | Harness::Copilot | Harness::Pi) | None, _) => None,
    };
    Ok(Fleet {
        server,
        session,
        served,
    })
}

/// A local lane: the launch record written before the window, then the
/// window and the harness in it.
fn local_launch(
    run: &Run,
    mut operation: Operation,
    r: &LaunchLane,
    lane: &Lane,
    local: &LocalLaunch,
    route: &Route,
    intent: &Intent,
) -> Result<EffectOutcome> {
    let LocalLaunch {
        checkout, retained, ..
    } = local;
    let cwd = &checkout.root;
    let mode = match checkout_mode(checkout) {
        Ok(mode) => mode,
        Err(cause) => return Ok(operation.settle(Word::Failed, json!({"cause": cause}))),
    };
    let admitted = record::field(run.engine.path, &intent.extra, COPILOT_LAUNCH)?;
    let copilot = match (Harness::parse(&r.harness), admitted) {
        (Some(Harness::Copilot), None) => match crate::ready::copilot_launch(run.settings, Some(r))
        {
            Ok(launch) => Some(launch),
            Err(error) => {
                return Ok(operation.settle(Word::Failed, refusal_observation(&error)));
            }
        },
        (_, admitted) => admitted,
    };
    let prepare = |operation: &Operation, setup_only| {
        prepare_launch(
            operation,
            run,
            r,
            lane,
            local,
            route,
            (copilot.as_ref(), setup_only),
        )
        .map_err(|error| match error {
            Unready::Refused(e) => refusal_observation(&Error::from(e)),
            Unready::Gate(cause) => json!({"cause": cause}),
        })
    };
    let mut view = None;
    if !lane.read_only && (mode == "claim" || mode == "checkout") {
        let setup = match prepare(&operation, true) {
            Ok(prep) => prep,
            Err(failure) => return Ok(operation.settle(Word::Failed, failure)),
        };
        if !retained
            || matches!(
                setup.command.confinement,
                Some(confine::Confinement::Confined { .. })
            )
        {
            view = setup.granted.view_path();
            if let Some(path) = &view {
                operation.record_seat_view(path.clone())?;
            }
            let failure = marker::prepare_mailbox(cwd, &r.item)
                .and_then(|()| setup.granted.write().map(drop))
                .map_err(|e| refusal_observation(&e))
                .and_then(|()| {
                    let cli = setup
                        .worktree_cli
                        .as_deref()
                        .expect("setup pins its worktree helper");
                    match reuse_claim(&setup.command, cli, &r.item) {
                        Ok(false) => Ok(()),
                        Ok(true) => {
                            let head = git_line(cwd, "head", &["rev-parse", "--verify", "HEAD"]);
                            Err(refusal_observation(&tree_unrebased(&r.item, head).into()))
                        }
                        Err(cause) => Err(json!({"cause": cause})),
                    }
                });
            if let Err(failure) = failure {
                return Ok(rollback_local_views(
                    operation.settle(Word::Failed, failure),
                    Some(cwd),
                    &r.item,
                    view.as_deref(),
                ));
            }
            let binding = recorded_checkout(run, intent, lane, cwd).and_then(|bound| {
                if bound == *checkout {
                    Ok(())
                } else {
                    Err(refused(
                        "checkout-registration",
                        &[("cause", "setup-changed-registration")],
                    ))
                }
            });
            if let Err(e) = binding {
                return Ok(rollback_local_views(
                    operation.settle(Word::Failed, refusal_observation(&e)),
                    Some(cwd),
                    &r.item,
                    view.as_deref(),
                ));
            }
            if let Some(prepared) = view.take()
                && let Err(e) = super::grants::remove_views(cwd, &r.item, &prepared)
            {
                return Ok(operation.settle(Word::Failed, refusal_observation(&e)));
            }
        } else if mode == "claim" {
            return Ok(operation.settle(
                Word::Failed,
                json!({"cause": "worktree-claim-needs-host-setup", "item": r.item}),
            ));
        }
    } else if mode == "claim" {
        return Ok(operation.settle(
            Word::Failed,
            json!({"cause": "worktree-claim-needs-host-setup", "item": r.item}),
        ));
    }
    // Re-read the launch grants after guarded reuse installs the checkout's
    // links. The setup command had a separate, credential-free Linear view.
    let prep = match prepare(&operation, false) {
        Ok(prep) => prep,
        Err(failure) => {
            return Ok(rollback_local_views(
                operation.settle(Word::Failed, failure),
                Some(cwd),
                &r.item,
                view.as_deref(),
            ));
        }
    };
    let confined = matches!(
        prep.command.confinement,
        Some(confine::Confinement::Confined { .. })
    );
    // The hook reads the marker from its first turn. Its destination is
    // the same checkout binding the grants used before preparation.
    let resumed = match route {
        Route::Resume { session_id, .. } => Some(marker::Resumed {
            harness: &r.harness,
            session_id,
        }),
        Route::Fresh { .. } | Route::Refuse { .. } => None,
    };
    if let Err(e) = private::launch(run.engine.path, run.engine.locking, lane, cwd) {
        return Ok(operation.settle(Word::Failed, refusal_observation(&e)));
    }
    let context = match marker::write_checked(checkout, &r.item, r.refresh, resumed) {
        Ok(context) => context,
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
    };
    let view = prep.granted.view_path();
    if let Some(path) = &view {
        operation.record_seat_view(path.clone())?;
    }
    let grant_record = match prep
        .granted
        .write()
        .and_then(|binds| prep.granted.record(&binds))
    {
        Ok(record) => record,
        Err(e) => {
            return Ok(rollback_local_views(
                operation.settle(Word::Failed, refusal_observation(&e)),
                Some(cwd),
                &r.item,
                view.as_deref(),
            ));
        }
    };
    let skipped = prep
        .granted
        .selected_program
        .as_ref()
        .map_or(&[][..], |choice| choice.skipped.as_slice());
    note_program_choice(&r.item, &prep.command.program, skipped);
    let selected_program = prep.command.program.clone();
    let record_program = |mut outcome: EffectOutcome| {
        if confined {
            outcome.annotate(LAUNCH_PROGRAM, json!(selected_program));
            if !skipped.is_empty() {
                outcome.annotate(SKIPPED_PROGRAMS, json!(skipped));
            }
        }
        outcome
    };
    // The tree's setups run once what the grants bind stands: a confined
    // checkout's code runs under its own grants. An unconfined relaunch
    // leaves checkout-selected code to the session or the trusted owner.
    if (confined || !retained)
        && let Err(e) = build_runtimes(run.settings.inherited().setups, &prep.command)
    {
        return Ok(rollback_local_views(
            record_program(operation.settle(Word::Failed, refusal_observation(&Error::from(e)))),
            Some(cwd),
            &r.item,
            view.as_deref(),
        ));
    }
    let target = prep.target.clone();
    let bind_pane = !confined || prep.target.harness() != Harness::Claude;
    let mut outcome = open_and_confirm(
        operation,
        r,
        &prep.server,
        &prep.session,
        &prep.floor,
        &prep.command,
        prep.target.harness(),
        &|name| target.owns(name),
        Sessions::Store {
            home: prep.home.as_deref(),
            home_implicit: prep.home_implicit,
            cwd,
            pi_session_dir: prep.pi_session_dir.as_deref(),
        },
        |pane| match context {
            Some(context) => context.bind_pane(bind_pane.then_some(pane)),
            None => Ok(()),
        },
    )?;
    if let Some(trust) = prep.trust {
        outcome.annotate("trust", json!(trust.route));
        if trust.screen_reader_seed_skipped {
            outcome.annotate(
                "copilot_screen_reader_seed_skipped",
                json!("settings-symlink"),
            );
        }
    }
    if let Some(cause) = &prep.command.copilot_model_list_unavailable {
        outcome.annotate(COPILOT_MODEL_LIST_UNAVAILABLE, json!(cause));
    }
    if let Value::Object(granted) = grant_record {
        for (key, value) in granted {
            outcome.annotate(&key, value);
        }
    }
    Ok(rollback_local_views(
        record_program(outcome),
        Some(cwd),
        &r.item,
        view.as_deref(),
    ))
}

fn rollback_local_views(
    mut outcome: EffectOutcome,
    mail_root: Option<&Path>,
    item: &str,
    view: Option<&Path>,
) -> EffectOutcome {
    if outcome.failed()
        && let Some(view) = view
    {
        let removed = mail_root
            .ok_or_else(|| refused("grant-view-root-missing", &[("item", item)]))
            .and_then(|root| super::grants::remove_views(root, item, view));
        match removed {
            Ok(true) => outcome.annotate(state::SEAT_VIEW_CLEANED, json!(true)),
            // Absence at the launch path alone leaves relocation for close to read.
            Ok(false) => {}
            Err(e) => outcome.annotate("seat_view_cleanup", refusal_observation(&e)),
        }
    }
    outcome
}

/// What a hosted launch's provider answered of the lane's sandbox, whatever
/// the launch's word.
#[derive(Default)]
struct HostSandbox {
    /// A writing relaunch was admitted on the retained worktree.
    writing_relaunch: bool,
    /// The stderr of the create that answered, which the record keeps
    /// whatever later step fails.
    notices: crate::provider::Notices,
    /// The provider gave no answer for the checkout's private mark, so the
    /// lane record can be behind it.
    private_unread: bool,
    /// The provider's start answered `sandbox-started` or its create was
    /// accepted, the answers that take the sandbox up for this lane: it
    /// stands from then, whatever later step fails. A list row is no such
    /// answer.
    stands: bool,
    /// The `park=` kind the provider's capabilities declared, once read.
    park: Option<ParkKind>,
    /// What the lane's start answered, where one was asked. `item-unknown`
    /// means no kept disk was there to resume, and the create made a fresh
    /// sandbox.
    start: Option<hosted::Started>,
    /// The provider acknowledged a first launch's `create`, asked for this
    /// item and repository with no `--relaunch` and after no `start`: it
    /// answered or accepted a preparation. A relaunch's create reuses the
    /// worktree the host holds, an earlier lane's box with it.
    created: bool,
    /// The harness's start was asked, through the window or the provider:
    /// a session may have run. A failure before it ran none
    /// ([`state::HARNESS_UNSTARTED`]).
    harness_asked: bool,
    /// The create failed and named no other holder of the item
    /// ([`hosted::CreateFailed::Unclaimed`]).
    create_unclaimed: bool,
}

/// Whether a relaunch's own run read that it took up the sandbox the
/// record's confirmed root stands in, and that its failure left it so: its
/// failure then gives that root back
/// ([`SANDBOX_KEPT`](crate::ops::lane::SANDBOX_KEPT)). A start answering
/// `sandbox-started` took it up; so did a `create --relaunch` asked of a
/// `park=none` provider, whose sandbox never stops. A start answering
/// `item-unknown`, or a `park=verb` list naming no row, asks a create that
/// makes another sandbox. Only a create that failed naming no other holder
/// of the item left it so: a create that answered hands the sandbox to
/// steps whose refusals, an admission's among them, may read another one,
/// and one naming another holder disowns it.
fn sandbox_kept(
    relaunch: bool,
    park: ParkKind,
    start: Option<hosted::Started>,
    create_unclaimed: bool,
) -> bool {
    create_unclaimed
        && match start {
            Some(hosted::Started::Up) => true,
            Some(hosted::Started::Unknown) => false,
            None => relaunch && park == ParkKind::None,
        }
}

/// Before allocating a gateway lane, judge its budget again on the chosen
/// provider. The preparing intent already reserves a slot, so leave its
/// charge out of the projection that adds the candidate.
fn gateway_launch_account(
    run: &Run,
    r: &LaunchLane,
    provider: &str,
    account: &str,
) -> std::result::Result<String, Value> {
    use agent_runtime::accounts::{PickAnswer, PickRequest, ReadTime};

    let request = PickRequest {
        model: r.model.clone(),
        lane: Some(account.to_owned()),
        projected: true,
        ..PickRequest::new(Harness::Pi)
    };
    let answer = super::lane_operation::pick_account(
        run.settings,
        run.engine.path,
        provider,
        Some(&r.item),
        &request,
        ReadTime {
            snapshot: run.engine.env.now_secs,
            clock: run.engine.clock,
        },
    );
    let PickAnswer::Lane(judged) = answer else {
        return Err(json!({
            "cause": "gateway-budget-unavailable",
            "account": account,
            "pick": answer.reply(),
        }));
    };
    judged.row.raw["launch_account"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != account && *name != "vercel-ai-gateway")
        .map(str::to_owned)
        .ok_or_else(|| json!({"cause": "gateway-launch-account-unavailable", "account": account}))
}

/// A hosted lane: the provider's `create` (and `wait`), the launch record
/// verified on the host, then the fleet window running the ssh client
/// whose one typed line starts the harness under the provider's prefix, or,
/// where the provider owns the harness's session (`pane=verb`), that
/// prefix run here with no window.
fn hosted_launch(
    run: &Run,
    mut operation: Operation,
    r: &LaunchLane,
    lane: &Lane,
    provider: &str,
    relaunch: bool,
    sandbox: &mut HostSandbox,
) -> Result<EffectOutcome> {
    let parked = relaunch && lane.parked_last();
    let failed = |operation: Operation, cause: &str| {
        Ok(operation.settle(Word::Failed, json!({"cause": cause})))
    };
    let scripts = scripts_dir(run.settings);
    let caps = match hosted::capabilities(&scripts, provider) {
        Ok(caps) => caps,
        Err(cause) => return failed(operation, &cause),
    };
    match caps.launch {
        Some(Launch::Ssh) => {}
        Some(Launch::CloudTask) => return failed(operation, "kind-unbuilt kind=codex-cloud"),
        Some(Launch::CloudSession) => {
            return failed(operation, "cloud-session-invalid host=provider");
        }
        Some(Launch::Window) | None => {
            return failed(operation, "host-capabilities-failed launch=window");
        }
    }
    let Some(harness) = Harness::parse(&r.harness) else {
        return failed(operation, "harness-unknown");
    };
    if let Err(cause) = gate::before_create(harness, r.model.as_deref(), provider) {
        return failed(operation, &cause);
    }
    // Read before the provider creates anything, so a posture the setting
    // refuses leaves no sandbox.
    let bypass = match run.settings.launch.permission.get() {
        Ok(permission) => {
            agent_runtime::launch::full_bypass(harness, permission, &r.permission_words())
        }
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e)))),
    };
    let (Some(account), Some(repo)) = (r.account.as_deref(), lane.repo.as_deref()) else {
        return failed(operation, "host-request-incomplete");
    };
    let launch_host = match run.settings.engine.launch_host.get() {
        Ok(host) => host,
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e)))),
    };
    // A lane whose provider owns the harness's session opens a window here
    // only for a person to watch it, and that viewer is a tmux window.
    let fleet = if caps.pane == PaneKind::Local || launch_host == LaunchHost::Tmux {
        let doc_session = fleet_tmux_session(run.engine.path)?;
        match operation.fleet_server(None, doc_session.as_deref()) {
            Ok(found) => Some(found),
            Err(e) => {
                return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
            }
        }
    } else {
        None
    };
    let cwd = PathBuf::from(&r.mail_root);
    if let Err(e) = check_directory("cwd-missing", &cwd) {
        return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
    }
    let opening = match opening_brief(r, lane, harness) {
        Ok(text) => text,
        Err(Unready::Refused(e)) => {
            return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
        }
        Err(Unready::Gate(cause)) => return failed(operation, &cause),
    };
    let brief = match run.settings.lane_output.get() {
        Ok(mode) => lane_brief(&opening, lane, harness, &r.item, mode),
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e)))),
    };
    let launch_account = if harness.pool(r.model.as_deref().unwrap_or_default()) == "gateway" {
        match gateway_launch_account(run, r, provider, account) {
            Ok(name) => name,
            Err(observation) => return Ok(operation.settle(Word::Failed, observation)),
        }
    } else {
        account.to_owned()
    };
    // `create --relaunch` resumes on the sandbox the item's work stands in.
    // A provider holding the stop-sandbox and start pair (`park=verb`) may
    // refuse a create over a standing sandbox no start took up as another
    // session's (`item-owned`), so its start brings that sandbox up first: a
    // parked lane's, stopped with its disk kept, and on any other relaunch
    // one its list still names, as a no-landing close keeps it. A `park=none`
    // provider's sandbox never stops and its create reuses it as it stands,
    // so it is asked neither list nor start. A provider answers
    // `sandbox-started` for a sandbox already up, so a relaunch after a start
    // that failed asks it again; one that holds no sandbox for the item has
    // no disk to resume, and the create makes a fresh one. Each start is
    // recorded before it is made, so a launch cut after it leaves a step its
    // reconcile holds.
    let mut relaunch = relaunch;
    let starts = parked
        || (relaunch
            && match caps.park {
                ParkKind::None => false,
                ParkKind::Verb => match hosted::lists_item(&scripts, provider, &r.item) {
                    Ok(None) if sandbox.writing_relaunch => {
                        return failed(
                            operation,
                            crate::ops::lane::WRITING_RELAUNCH_SANDBOX_ABSENT,
                        );
                    }
                    Ok(state) => state.is_some(),
                    Err(cause) => return failed(operation, &format!("host-list-failed {cause}")),
                },
            });
    sandbox.park = Some(caps.park);
    if starts {
        operation.record_phase(Phase::Preparing {
            step: HOST_START.to_owned(),
            at: provider.to_owned(),
        })?;
        let started = hosted::start(&scripts, provider, &r.item);
        sandbox.start = started.as_ref().ok().copied();
        match started {
            Ok(hosted::Started::Up) => sandbox.stands = true,
            Ok(hosted::Started::Unknown) if sandbox.writing_relaunch => {
                return failed(operation, crate::ops::lane::WRITING_RELAUNCH_SANDBOX_ABSENT);
            }
            Ok(hosted::Started::Unknown) => relaunch = false,
            Err(hosted::Asked::Failed(cause)) => {
                let mut outcome = failed(operation, &format!("host-start-failed {cause}"))?;
                if sandbox.writing_relaunch {
                    outcome.annotate("host_start", json!(HOST_START_REFUSED));
                }
                return Ok(outcome);
            }
            Err(hosted::Asked::Unknown(cause)) => {
                return Ok(preparing_held(operation, HOST_START, provider, &cause));
            }
        }
    }
    operation.record_phase(Phase::Preparing {
        step: HOST_CREATE.to_owned(),
        at: provider.to_owned(),
    })?;
    let answer = hosted::create(
        &scripts,
        provider,
        &r.item,
        repo,
        &r.harness,
        &launch_account,
        hosted::CreateOptions {
            relaunch,
            admission: caps.admission,
        },
    );
    sandbox.create_unclaimed = matches!(answer, Err(hosted::CreateFailed::Unclaimed(_)));
    let mut created = answer.map_err(hosted::Asked::from);
    // Neither a start nor `--relaunch` was asked only on a first launch.
    sandbox.created = !starts && !relaunch && created.is_ok();
    sandbox.stands |= created.is_ok();
    if let Ok(made) = &mut created {
        sandbox.notices = std::mem::take(&mut made.notices);
    }
    if let Ok(made) = &mut created
        && made.preparing
    {
        match hosted::wait(&scripts, provider, &r.item, caps.admission) {
            Ok((unrebased, proof)) => {
                made.unrebased |= unrebased;
                made.proof = proof;
            }
            Err(asked) => created = Err(asked),
        }
    }
    let created = match created {
        Ok(created) => created,
        Err(hosted::Asked::Failed(cause)) => return failed(operation, &cause),
        // The provider may hold the item: the launch stays held, and keeps
        // its slot, until a close supersedes it and confirms the sandbox
        // gone.
        Err(hosted::Asked::Unknown(cause)) => {
            return Ok(preparing_held(operation, HOST_CREATE, provider, &cause));
        }
    };
    if created.unrebased {
        let head =
            hosted::worktree_head_evidence(&scripts, provider, &r.item, &created.path, false)
                .and_then(|head| {
                    head.map(|head| head.head)
                        .ok_or_else(|| "head-detached".to_owned())
                });
        return Ok(operation.settle(
            Word::Failed,
            refusal_observation(&Error::from(tree_unrebased(&r.item, head))),
        ));
    }
    if caps.admission && created.proof.is_none() {
        return failed(operation, "host-admission-proof-unread");
    }
    let pi_root = gate::PiRoot::hosted(created.pi_root.as_deref(), created.pi_home.as_deref());
    let home_field = match harness {
        // The root Pi's files are read through, the one a confined provider
        // must name in its development root.
        Harness::Pi => Some(("pi-root", pi_root.as_ref().map(|root| root.read))),
        Harness::Copilot => Some(("copilot-home", created.copilot_home.as_deref())),
        Harness::Claude | Harness::Codex => None,
    };
    let confinement = if home_field.is_some() || (harness == Harness::Claude && bypass) {
        let directory = home_field.and_then(|(_, home)| home.map(|home| format!("{home}/.")));
        match hosted::development_root_refusal(
            &scripts,
            provider,
            &r.item,
            directory.as_deref().unwrap_or("/"),
        ) {
            Ok(confinement) => confinement,
            Err(cause) => return failed(operation, &cause),
        }
    } else {
        None
    };
    if let (Some((field, _)), Some(cause)) = (home_field, &confinement) {
        return failed(
            operation,
            &format!(
                "host-create-field-required field={field} harness={harness} host={provider} cause={cause}"
            ),
        );
    }
    let claude_launch_consent = harness == Harness::Claude && confinement.is_some();
    let read = |path: &str| match hosted::fetch(&scripts, provider, &r.item, path) {
        hosted::Answer::Live(text) => Ok(Some(text)),
        hosted::Answer::Gone => Ok(None),
        hosted::Answer::Unreadable { cause } => Err(cause),
    };
    let write =
        |path: &str, text: &str| hosted::put(&scripts, provider, &r.item, path, text.as_bytes());
    let prepared = match harness {
        Harness::Pi => gate::hosted_pi(&read, pi_root.as_ref(), &created.path, r.model.as_deref()),
        Harness::Claude if bypass && !claude_launch_consent => {
            trust::hosted_claude_consent(&read, &write)
                .map_err(|cause| format!("{cause} host={provider}"))
        }
        // Copilot's own default home under the host user's home where the
        // provider names none.
        Harness::Copilot => {
            let home = created.copilot_home.as_deref().unwrap_or(".copilot");
            trust::hosted_copilot_reader(&read, &write, home)
                .and_then(|()| gate::hosted_copilot(&read, home, &created.path))
                .map_err(|cause| format!("{cause} host={provider}"))
        }
        Harness::Claude | Harness::Codex => Ok(()),
    };
    if let Err(cause) = prepared {
        return failed(operation, &cause);
    }
    if let Err(cause) = hosted_marker(
        &scripts,
        provider,
        &r.item,
        &created.path,
        r.refresh,
        lane.read_only || r.read_only == Some(true),
    ) {
        return failed(operation, &cause);
    }
    let root = Path::new(&created.path);
    // A first launch's new worktree holds no mark of its own to read.
    if relaunch || private::recorded(lane) {
        match private::launch(run.engine.path, run.engine.locking, lane, root) {
            Ok(unread) => sandbox.private_unread = unread,
            Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
        }
    }
    let client = match caps.pane {
        PaneKind::Local => Client::Window,
        PaneKind::Verb => Client::Detached,
    };
    let command = match SshClient::of(run.settings).and_then(|ssh| {
        let intent = hosted_intent(&operation, run.settings, r, harness, &created, &ssh)?;
        hosted_command(
            r,
            &created,
            intent,
            &brief,
            client,
            claude_launch_consent,
            &ssh,
        )
    }) {
        Ok(command) => command,
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
    };
    if let Err(e) = check_program(&command) {
        return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e))));
    }
    let session_rows_at_launch = if harness == Harness::Claude && caps.files == hosted::Files::Verb
    {
        match hosted::session_rows_at(&scripts, provider, &r.item, &created.path, caps) {
            hosted::Answer::Live(rows) => Some(rows.last_position()),
            hosted::Answer::Gone => Some(0),
            // The provider created a sandbox, but no window or harness was
            // started. A normal relaunch can reuse it and read the floor again.
            hosted::Answer::Unreadable { cause } => return failed(operation, &cause),
        }
    } else {
        None
    };
    // A hosted lane's sessions live on its host and bind nothing here, so
    // every hosted launch starts the harness fresh and the context
    // continues through the handoff record.
    sandbox.harness_asked = true;
    let mut outcome = match (client, &fleet) {
        (Client::Window, Some((server, session))) => {
            let target = Target::new(&run.settings.engine.harness_binaries, harness)?;
            open_and_confirm(
                operation,
                r,
                server,
                session,
                &SessionFloor::Baseline(Vec::new()),
                &command,
                harness,
                &|name| name == "ssh" || target.owns(name),
                Sessions::Hosted {
                    mail_root: Some(created.path.clone()),
                    session_rows_at_launch,
                },
                |_| match &created.proof {
                    Some(proof) => {
                        hosted::admit(&scripts, provider, &r.item, proof).map_err(|cause| {
                            agent_runtime::Error::refused(
                                "host-admit-failed",
                                &[("item", &r.item), ("cause", &cause)],
                            )
                        })
                    }
                    None => Ok(()),
                },
            )?
        }
        (Client::Window, None) => {
            unreachable!("a local pane resolves the fleet server before the create")
        }
        (Client::Detached, fleet) => detached_launch(
            run,
            operation,
            &scripts,
            provider,
            &r.item,
            harness,
            fleet
                .as_ref()
                .map(|(server, session)| (server, session.as_str())),
            &created,
            &command,
            session_rows_at_launch,
        )?,
    };
    if let Some(cause) = &command.copilot_model_list_unavailable {
        outcome.annotate(COPILOT_MODEL_LIST_UNAVAILABLE, json!(cause));
    }
    Ok(outcome)
}

/// The launch record on the host, verified rather than trusted: the
/// worktree's `.git` names the clone's common git directory; the marker
/// there holds the worktree path, written where it does not; the
/// launch-fields record names the runtime the provider built, since the
/// lane's own workflow calls it on the host; the refresh and read-only
/// records hold the path for a lane that is one, and are put empty for any
/// other, since a relaunch reuses the worktree and its git directory and
/// the provider has no verb that removes a file. `Err` is the cause.
fn hosted_marker(
    scripts: &Path,
    host: &str,
    item: &str,
    path: &str,
    refresh: bool,
    read_only: bool,
) -> std::result::Result<(), String> {
    let gitfile_path = format!("{path}/.git");
    let gitfile = match hosted::fetch(scripts, host, item, &gitfile_path) {
        hosted::Answer::Live(text) => text,
        hosted::Answer::Gone => return Err(format!("host-gitfile-unread path={gitfile_path}")),
        hosted::Answer::Unreadable { cause } => {
            return Err(format!(
                "host-gitfile-unread path={gitfile_path} cause={cause}"
            ));
        }
    };
    let Some((git_dir, common)) = marker::git_dirs_of(&gitfile) else {
        return Err(format!(
            "host-gitfile-invalid path={gitfile_path} value={}",
            gitfile.trim_end()
        ));
    };
    let name = marker::item_name(item).map_err(|e| e.key().to_owned())?;
    let marker = marker::marker_path(&common, name).display().to_string();
    let root_line = format!("{path}\n");
    let standing = match hosted::fetch(scripts, host, item, &marker) {
        hosted::Answer::Live(text) => text == root_line,
        hosted::Answer::Gone => false,
        hosted::Answer::Unreadable { cause } => {
            return Err(format!("marker-failed path={marker} cause={cause}"));
        }
    };
    if !standing {
        hosted::put(scripts, host, item, &marker, root_line.as_bytes())
            .map_err(|cause| format!("marker-failed path={marker} cause={cause}"))?;
        match hosted::fetch(scripts, host, item, &marker) {
            hosted::Answer::Live(text) if text == root_line => {}
            hosted::Answer::Live(_) | hosted::Answer::Gone => {
                return Err(format!("marker-failed path={marker} cause=read-back"));
            }
            hosted::Answer::Unreadable { cause } => {
                return Err(format!("marker-failed path={marker} cause={cause}"));
            }
        }
    }
    let launch = marker::launch_path(&common, name).display().to_string();
    let record = match hosted::fetch(scripts, host, item, &launch) {
        hosted::Answer::Live(text) => text,
        hosted::Answer::Gone => {
            return Err(format!(
                "host-runtime-unbuilt path={launch} cause=record-missing"
            ));
        }
        hosted::Answer::Unreadable { cause } => {
            return Err(format!("marker-failed path={launch} cause={cause}"));
        }
    };
    let fields: Value = serde_json::from_str(&record)
        .map_err(|e| format!("marker-failed path={launch} cause={e}"))?;
    let built = fields
        .get("runtime")
        .and_then(Value::as_str)
        .is_some_and(|binary| binary.starts_with('/'));
    if !built {
        return Err(format!(
            "host-runtime-unbuilt path={launch} cause=runtime-unnamed"
        ));
    }
    for (record, stated) in [
        (marker::refresh_path(&git_dir), refresh),
        (marker::read_only_path(&git_dir), read_only),
    ] {
        let record = record.display().to_string();
        let bytes = if stated { root_line.as_bytes() } else { &[] };
        hosted::put(scripts, host, item, &record, bytes)
            .map_err(|cause| format!("marker-failed path={record} cause={cause}"))?;
    }
    Ok(())
}

/// Where a hosted launch's ssh client runs.
#[derive(Debug, Clone, Copy)]
enum Client {
    /// In the lane's fleet window, which holds the client's terminal.
    Window,
    /// Here, with no terminal, for a provider whose prefix starts the
    /// harness in a session it owns on its host and returns.
    Detached,
}

/// The ssh client a hosted launch runs, by the path this process finds it
/// at: the pane's shell runs it, and its search path is the fleet server's,
/// not this one's. Its words are `ssh -t|-T -o BatchMode=yes -o
/// ConnectTimeout=SECS -- TARGET LINE`. Nobody answers a host-key, password
/// or passphrase prompt in a fleet window, so the client refuses one instead
/// of asking, and a dial that does not connect within the launch's own bound
/// ends: either way the pane closes with the client and the launch fails
/// `pane-gone` rather than waiting out the bound on a prompt.
struct SshClient {
    program: String,
    connect: String,
}

impl SshClient {
    fn of(settings: &Settings) -> Result<SshClient> {
        Ok(SshClient {
            program: crate::ready::on_path("ssh")
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "ssh".to_owned()),
            connect: format!("ConnectTimeout={}", settings.engine.verify.get()?.as_secs()),
        })
    }

    /// The client's words that run `line` on `target`, under `terminal`
    /// (`-t` or `-T`).
    fn words(&self, terminal: &str, target: &str, line: String) -> Vec<String> {
        vec![
            terminal.to_owned(),
            "-o".to_owned(),
            "BatchMode=yes".to_owned(),
            "-o".to_owned(),
            self.connect.clone(),
            "--".to_owned(),
            target.to_owned(),
            line,
        ]
    }
}

/// The session's intent on the host, built for the worktree at
/// `created.path` with the lane's words, the harness the host's own program
/// by name. A Copilot lane naming a model starts on the tier its host's own
/// model list decides ([`hosted_copilot_tier`]).
fn hosted_intent(
    operation: &Operation,
    settings: &Settings,
    r: &LaunchLane,
    harness: Harness,
    created: &hosted::Created,
    ssh: &SshClient,
) -> Result<LaunchIntent> {
    let remote_cwd = PathBuf::from(&created.path);
    let permission = r.permission_words();
    let (mut intent, _) = build_launch(
        &settings.launch,
        &settings.engine,
        &Spec {
            harness,
            home: None,
            account: None,
            model: r.model.as_deref(),
            effort: r.effort.as_deref(),
            agent: Some(&r.item),
            cwd: &remote_cwd,
            // The slot the inline brief fills: the host reads no file.
            brief: Some(&remote_cwd),
            permission: None,
            question_tool: QuestionTool::Off,
            compaction: lane_compaction(harness),
            session_id: None,
            extra_args: &permission,
            opener: &super::opener_env(harness, r.model.as_deref()),
            claude_sign_in: None,
        },
    )?;
    intent.program = None;
    lane_words(
        &mut intent,
        &remote_cwd,
        operation.intent_id(),
        settings.merge_autonomy.as_deref(),
    );
    if let (Harness::Copilot, Some(model)) = (harness, r.model.as_deref())
        && !model.is_empty()
    {
        intent.context_tier = hosted_copilot_tier(operation, ssh, created, &intent, model)?;
    }
    Ok(intent)
}

/// The ssh client's command for the session `intent` starts on the host,
/// `-t` for the one typed line of the fleet window, `-T` for the detached
/// run, where LINE is the provider's prefix followed by the harness line the
/// builder spells, quoted as one word. The brief travels inline, since the
/// file is on this machine; no account variable reaches the host, whose
/// prefix carries the credential it placed. A Pi lane on the Copilot pool
/// runs the session-environment step first, in the same login shell.
fn hosted_command(
    r: &LaunchLane,
    created: &hosted::Created,
    mut intent: LaunchIntent,
    brief: &str,
    client: Client,
    claude_launch_consent: bool,
    ssh: &SshClient,
) -> Result<LaunchCommand> {
    if intent.harness == Harness::Pi && matches!(client, Client::Detached) {
        // Pi 1.9.1's first-run Radius animation hides the working pane in
        // fullscreen mode. Detached confirmation needs the live drawing.
        intent
            .extra_args
            .extend(["--tui-mode".to_owned(), "regular".to_owned()]);
    }
    let mut remote = if claude_launch_consent {
        agent_runtime::launch::build_with_hosted_claude_consent(&intent)?
    } else {
        agent_runtime::launch::build(&intent)?
    };
    if let Some(index) = remote.brief_arg {
        remote.args[index] = brief.to_owned();
        remote.brief_arg = None;
        remote.brief_path = None;
    }
    let mut shell_line = remote.shell_line();
    if intent.harness == Harness::Pi
        && Harness::Pi.pool(r.model.as_deref().unwrap_or("")) == "copilot"
    {
        shell_line = format!("{} && {shell_line}", PI_SESSION_ENV_STEP.trim_end());
    }
    let line = format!("{} {}", created.prefix, shell_quote(&shell_line));
    let terminal = match client {
        Client::Window => "-t",
        Client::Detached => "-T",
    };
    Ok(LaunchCommand {
        program: ssh.program.clone(),
        args: ssh.words(terminal, &created.target, line),
        env: Default::default(),
        env_remove: Vec::new(),
        env_files: Default::default(),
        cwd: PathBuf::from(&r.mail_root),
        brief_arg: None,
        brief_path: None,
        confinement: None,
        copilot_model_list_unavailable: remote.copilot_model_list_unavailable,
    })
}

/// The tier a hosted Copilot lane on `model` starts on, from its host's own
/// model list: the session signs in on the host, under the host's Copilot
/// home and CLI, so this machine's list would price it from another account.
/// The read goes through the operation ([`Operation::copilot_tier_through`]),
/// over the words [`hosted_model_list_words`] gives. A provider that names
/// no read prefix gets no read, and the cause.
fn hosted_copilot_tier(
    operation: &Operation,
    ssh: &SshClient,
    created: &hosted::Created,
    intent: &LaunchIntent,
    model: &str,
) -> Result<ContextTier> {
    let Some(words) = hosted_model_list_words(ssh, created, intent)? else {
        return Ok(ContextTier::Unread(
            "host-create-field-absent field=read-prefix".to_owned(),
        ));
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    Ok(operation.copilot_tier_through("ssh", Path::new(&ssh.program), &words, model))
}

/// The ssh client's words that read the host's Copilot model list for the
/// session `intent` starts there: the server its own line would start
/// ([`agent_runtime::launch::copilot_server`]), in its worktree and
/// environment, run on `created.target` with `-T` under the provider's
/// `read-prefix`, never its `remote-prefix`, whose process group the
/// provider records as the lane's. `None` where the provider names no read
/// prefix.
fn hosted_model_list_words(
    ssh: &SshClient,
    created: &hosted::Created,
    intent: &LaunchIntent,
) -> Result<Option<Vec<String>>> {
    let Some(read_prefix) = created.read_prefix.as_deref() else {
        return Ok(None);
    };
    let server = agent_runtime::launch::copilot_server(intent)?;
    let line = format!("{read_prefix} {}", shell_quote(&server.shell_line()));
    Ok(Some(ssh.words("-T", &created.target, line)))
}

/// The pace of a detached launch's confirming reads, each a provider call
/// over ssh.
const DETACHED_POLL: Duration = Duration::from_secs(1);

/// The window option Fleet's tmux hook reads: the command it respawns the
/// lane's window with while a person watches it.
const VIEWER_OPTION: &str = "@lane-viewer-command";

/// A lane whose provider owns the harness's session (`pane=verb`): the
/// prefix run here, detached, its `host-exec` phase recorded first, so a
/// launch cut after it is held by the reconcile, its slot kept, until a
/// close supersedes it; then the harness confirmed through the provider.
/// Only then, where `fleet` names the tmux fleet server and session, the
/// lane's window there for a person to watch: the provider's
/// `viewer-prefix` asked, the window opened unselected with nothing typed
/// in the lane's checkout, its viewer option set from that line, and the
/// window's pane published alone. With no `fleet` the launch opens nothing
/// here. Either way no local process runs the harness (the record's
/// `viewer`): the watch, the close and the park reach the lane by its host
/// and item, and the close ends a window it finds. A failure from the exec
/// on closes a window it opened, then asks the provider's stop.
#[allow(clippy::too_many_arguments)]
fn detached_launch(
    run: &Run,
    mut operation: Operation,
    scripts: &Path,
    provider: &str,
    item: &str,
    harness: Harness,
    fleet: Option<(&Server, &str)>,
    created: &hosted::Created,
    command: &LaunchCommand,
    session_rows_at_launch: Option<usize>,
) -> Result<EffectOutcome> {
    operation.record_phase(Phase::Preparing {
        step: HOST_EXEC.to_owned(),
        at: provider.to_owned(),
    })?;
    if let Some(proof) = &created.proof
        && let Err(cause) = hosted::admit(scripts, provider, item, proof)
    {
        return Ok(operation.settle(
            Word::Failed,
            json!({"cause": "host-admit-failed", "detail": cause}),
        ));
    }
    let confirmed = match hosted::run_prefix(Path::new(&command.program), &command.args) {
        Ok(()) => detached_confirm(run, &operation, scripts, provider, item, harness)?,
        Err(hosted::Asked::Failed(cause) | hosted::Asked::Unknown(cause)) => {
            Err(DetachedConfirmFailure::Cause(cause))
        }
    };
    let failed = |operation: Operation, cause: &str| {
        detached_failed(operation, scripts, provider, item, harness, cause)
    };
    match confirmed {
        Ok(()) => {}
        Err(DetachedConfirmFailure::Cause(cause)) => return Ok(failed(operation, &cause)),
        Err(DetachedConfirmFailure::Unconfirmed(screen_tail)) => {
            let mut outcome = failed(operation, "host-harness-unconfirmed");
            outcome.annotate("screen_tail", json!(screen_tail));
            return Ok(outcome);
        }
    }
    let members = |tmux_session: Option<&str>| {
        crate::ops::LaneOutcome {
            tmux_session: tmux_session.map(str::to_owned),
            mail_root: Some(created.path.clone()),
            home_implicit: false,
            viewer: true,
            session_rows_at_launch,
        }
        .members()
    };
    let Some((server, session)) = fleet else {
        return Ok(operation
            .settle(Word::Confirmed, json!({"note": "session-hosted"}))
            .with_wire(Wire {
                members: members(None),
                ..Wire::default()
            }));
    };
    let viewer = match hosted::viewer_prefix(scripts, provider, item) {
        Ok(viewer) => viewer,
        Err(cause) => return Ok(failed(operation, &cause)),
    };
    let pane = match operation.open_dormant(server, session, item, &command.cwd)? {
        Ok(pane) => pane,
        Err(e) => {
            return Ok(failed(
                operation,
                &format!("viewer-window-failed item={item} cause={}", e.key()),
            ));
        }
    };
    if let Some(line) = &viewer {
        let token = match operation.standing_pane(pane.clone()) {
            Ok(token) => token,
            Err(pane) => {
                return Ok(failed(
                    operation,
                    &format!("viewer-pane-unrecorded pane={}", pane.id),
                ));
            }
        };
        if let Err(e) = operation.set_window_option(&token, VIEWER_OPTION, line) {
            let _ = operation.close_window(token)?;
            return Ok(failed(
                operation,
                &format!("viewer-option-failed item={item} cause={}", e.key()),
            ));
        }
    }
    let observation = json!({"note": "session-hosted", "pane": pane.id, "server": pane.server.pid});
    Ok(
        match operation.publish_pane(Published::Target, &pane, observation.clone())? {
            Ok(outcome) => outcome.with_wire(Wire {
                launch: Some(LaunchIdentity {
                    pane: Some(pane.id.clone()),
                    server: Some(u64::from(pane.server.pid)),
                    server_start: Some(pane.server.start),
                    pid: None,
                    start: None,
                }),
                window: Some(format!("{session}:{item}")),
                members: members(Some(session)),
                ..Wire::default()
            }),
            // A handle still standing holds the launch with the window.
            Err(operation) => {
                let mut observation = observation;
                observation["note"] = json!("launch-handles-standing");
                (*operation).hold(observation)
            }
        },
    )
}

enum DetachedConfirmFailure {
    Cause(String),
    Unconfirmed(Vec<String>),
}

/// The harness the prefix started, read through its provider within the
/// launch bound: its `status` running, then its `capture` judged by the one
/// screen judge, the provider's pane being the harness's own, and read up.
/// An exit or failed capture ends the wait at once. At the bound, an
/// unconfirmed screen leaves its tail and an unread status gives its cause.
fn detached_confirm(
    run: &Run,
    operation: &Operation,
    scripts: &Path,
    provider: &str,
    item: &str,
    harness: Harness,
) -> Result<std::result::Result<(), DetachedConfirmFailure>> {
    let deadline = operation.now() + run.settings.engine.verify.get()?;
    loop {
        let reading = match hosted::status(scripts, provider, item, harness.name()) {
            Ok(hosted::HostStatus::Exited) => {
                return Ok(Err(DetachedConfirmFailure::Cause(
                    "host-harness-exited".to_owned(),
                )));
            }
            Ok(hosted::HostStatus::Running) => match hosted::capture(scripts, provider, item) {
                Err(cause) => {
                    return Ok(Err(DetachedConfirmFailure::Cause(format!("host-{cause}"))));
                }
                Ok(screen) => {
                    let state = agent_runtime::observe::judge(
                        &screen,
                        harness,
                        &agent_runtime::observe::ProcessReading::HarnessUp,
                        None,
                    );
                    if up(&state) {
                        return Ok(Ok(()));
                    }
                    Ok(screen)
                }
            },
            Err(cause) => Err(cause),
        };
        if operation.now() >= deadline {
            return Ok(Err(match reading {
                Ok(screen) => DetachedConfirmFailure::Unconfirmed(
                    agent_runtime::observe::screen_tail(&screen),
                ),
                Err(cause) => DetachedConfirmFailure::Cause(cause),
            }));
        }
        operation.sleep(DETACHED_POLL);
    }
}

/// A detached launch that failed from its exec on: the prefix may have
/// started the harness first, so the provider is asked to stop it. A stop
/// confirmed fails the launch with `cause`; one refused or unanswered may
/// leave the harness running, so the launch is held at `host-exec`, its
/// slot kept, until a close supersedes it.
fn detached_failed(
    operation: Operation,
    scripts: &Path,
    provider: &str,
    item: &str,
    harness: Harness,
    cause: &str,
) -> EffectOutcome {
    match hosted::stop(scripts, provider, item, harness.name()) {
        Ok(()) => operation.settle(Word::Failed, json!({"cause": cause})),
        Err(hosted::Asked::Failed(stop) | hosted::Asked::Unknown(stop)) => {
            preparing_held(operation, HOST_EXEC, provider, &format!("{cause} {stop}"))
        }
    }
}

/// A cloud session: the item's branch pushed from its worktree, the session
/// created through the Claude CLI's own answer under the lane's account,
/// its id the record. No window opens; the overseer reaches the session
/// through `send`.
fn cloud_launch(
    run: &Run,
    mut operation: Operation,
    lane: &Lane,
    r: &LaunchLane,
) -> Result<EffectOutcome> {
    let failed = |operation: Operation, cause: &str| {
        Ok(operation.settle(Word::Failed, json!({"cause": cause})))
    };
    if r.refresh {
        return failed(operation, "cloud-refresh-unsupported");
    }
    // A marked item runs only where its pushes read the mark.
    if private::recorded(lane) {
        return failed(operation, "cloud-session-invalid cause=private");
    }
    if Harness::parse(&r.harness) != Some(Harness::Claude) {
        return failed(operation, "cloud-session-invalid cause=harness");
    }
    if lane.session_id.is_some() || lane.running_at.is_some() {
        return failed(operation, "cloud-session-invalid cause=relaunch");
    }
    let Some(brief_file) = r.brief_file.as_deref() else {
        return failed(operation, "cloud-brief-missing");
    };
    let (brief, mode) = match read_brief(brief_file)
        .and_then(|text| Ok((text, run.settings.lane_output.get()?)))
    {
        Ok(read) => read,
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&Error::from(e)))),
    };
    let Some(account) = r.account.as_deref() else {
        return failed(operation, "host-request-incomplete");
    };
    let scripts = scripts_dir(run.settings);
    match hosted::capabilities(&scripts, CLOUD_KIND) {
        Ok(caps) if caps.launch == Some(Launch::CloudSession) => {}
        Ok(_) => return failed(operation, "host-capabilities-failed launch=cloud-session"),
        Err(cause) => return failed(operation, &cause),
    }
    let claim_root = PathBuf::from(&r.mail_root);
    for file in [
        Path::new(account).join("settings.json"),
        claim_root.join(".claude").join("settings.json"),
    ] {
        if bundle_forced(&file) {
            return failed(
                operation,
                &format!("cloud-bundle-risk cause=settings path={}", file.display()),
            );
        }
    }
    let stages = match Stages::read(&claim_root, run.settings.private_env) {
        Ok(stages) => stages,
        Err(e) => return Ok(operation.settle(Word::Failed, refusal_observation(&e))),
    };
    let origin = match crate::repo::origin(
        &crate::repo::resolver(&run.settings.roots.project),
        &claim_root,
    ) {
        Ok(origin) => origin,
        Err(crate::repo::Unread::Unresolved) => {
            return failed(operation, "cloud-bundle-risk cause=remote");
        }
        Err(unread) => {
            return failed(
                operation,
                &format!("cloud-bundle-risk cause=remote-unread detail={unread}"),
            );
        }
    };
    let worktree = run.settings.worktree_cli.clone();
    operation.record_phase(Phase::Preparing {
        step: WORKTREE_CREATE.to_owned(),
        at: claim_root.display().to_string(),
    })?;
    let wt = match package(
        &worktree,
        &claim_root,
        "create",
        &["create", &r.item, "--no-checkout"],
        WORKTREE_BOUND,
    ) {
        Ok(path) => PathBuf::from(path),
        Err(Package::Owned) => return failed(operation, "item-owned exit=75"),
        Err(Package::Unrebased(_)) => {
            return failed(
                operation,
                &format!("worktree-failed exit={REUSE_UNREBASED_EXIT}"),
            );
        }
        Err(Package::Failed(cause)) => {
            return failed(operation, &format!("worktree-failed {cause}"));
        }
        Err(Package::Unknown(cause)) => {
            return Ok(preparing_held(
                operation,
                WORKTREE_CREATE,
                &claim_root.display().to_string(),
                &cause,
            ));
        }
    };
    let Ok(branch) = git_line(&wt, "branch", &["symbolic-ref", "--short", "HEAD"]) else {
        return failed(operation, "cloud-branch-unread");
    };
    let prompt = cloud_prompt(&brief, &branch, &stages, mode);
    operation.record_phase(Phase::Preparing {
        step: WORKTREE_PUSH.to_owned(),
        at: wt.display().to_string(),
    })?;
    if let Err(cause) = package(
        &worktree,
        &claim_root,
        "push",
        &["push", &r.item, "--set-upstream"],
        WORKTREE_BOUND,
    ) {
        let cause = match cause {
            Package::Owned => "exit=75".to_owned(),
            Package::Unrebased(_) => format!("exit={REUSE_UNREBASED_EXIT}"),
            Package::Failed(cause) => cause,
            Package::Unknown(cause) => {
                return Ok(preparing_held(
                    operation,
                    WORKTREE_PUSH,
                    &wt.display().to_string(),
                    &cause,
                ));
            }
        };
        return failed(operation, &format!("cloud-push-failed {cause}"));
    }
    let (_, command) = build_launch(
        &run.settings.launch,
        &run.settings.engine,
        &Spec {
            harness: Harness::Claude,
            home: None,
            account: Some(Path::new(account)),
            model: r.model.as_deref(),
            effort: r.effort.as_deref(),
            agent: Some(&r.item),
            cwd: &wt,
            brief: None,
            permission: Some(Permission::Native),
            question_tool: QuestionTool::Keep,
            compaction: Compaction::Native,
            session_id: None,
            extra_args: &[],
            opener: &super::opener_env(Harness::Claude, r.model.as_deref()),
            // A cloud session always uses the subscription's own login, and
            // a `setup-token` can only make model requests
            // (https://code.claude.com/docs/en/authentication § Authentication
            // precedence and § Generate a long-lived token), so the session
            // signs in by the folder's stored login whatever the token
            // setting declares: the inherited credentials are cleared
            // (`cloud_create` carries the clear as `env -u` words) and no
            // file is exported.
            claude_sign_in: Some(ClaudeSignIn::StoredLogin),
        },
    )?;
    let answer_by = operation.stamp_after(CLOUD_BOUND);
    operation.record_phase(Phase::CloudCreate {
        worktree: wt.display().to_string(),
        answer_by: Some(answer_by.clone()),
    })?;
    let session = match cloud_create(&command, &prompt) {
        Created::Session(id) => id,
        Created::Refused(cause) => return failed(operation, &cause),
        // A session may exist that nothing here can name: the intent stays
        // open, the lane preparing, so no second create starts beside it.
        Created::Unknown(cause) => {
            return Ok(operation.hold(json!({
                "note": CLOUD_CREATE_UNKNOWN,
                "cause": cause,
                "worktree": wt.display().to_string(),
                "answer_by": answer_by,
            })));
        }
    };
    let repositories: BTreeSet<String> = run
        .settings
        .reads
        .watched(
            [Some(origin.as_str()), r.repo.as_deref()]
                .into_iter()
                .flatten(),
        )
        .into_iter()
        .collect();
    let url = format!("https://claude.ai/code/{session}");
    let outcome = operation.settle(
        Word::Confirmed,
        json!({
            "cloud_session": session,
            "cloud_repo_access": {"repositories": repositories, "url": url},
        }),
    );
    Ok(outcome.with_wire(Wire {
        session_id: Some(session),
        members: crate::ops::LaneOutcome {
            mail_root: Some(wt.display().to_string()),
            ..crate::ops::LaneOutcome::default()
        }
        .members(),
        ..Wire::default()
    }))
}

/// Whether a Claude settings file forces a bundled checkout
/// (`env.CCR_FORCE_BUNDLE` set to `1`); a file that stands and cannot be
/// read is read as one that sets it, since the session could then push
/// nothing.
fn bundle_forced(file: &Path) -> bool {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_or(true, |settings| {
            settings
                .get("env")
                .and_then(|env| env.get("CCR_FORCE_BUNDLE"))
                .is_some_and(|v| match v {
                    Value::String(s) => s == "1",
                    Value::Number(n) => n.as_u64() == Some(1),
                    Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
                })
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

/// One line of `git -C dir ARGS`, or `Err` with git's first stderr line.
#[allow(
    clippy::disallowed_methods,
    reason = "a launch's reads of the checkout's origin, the worktree's branch and its checkout mode, through the one runner; they act on nothing"
)]
fn git_line(
    dir: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<String, String> {
    let dir = dir.display().to_string();
    let mut argv = vec!["-C", dir.as_str()];
    argv.extend_from_slice(args);
    let out = host::run_tagged_in(
        "launch",
        "git",
        Path::new("git"),
        operation,
        &argv,
        Place {
            cwd: None,
            env: &[],
        },
        WORKTREE_BOUND,
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(host::stderr_text(&out)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned());
    }
    Ok(host::stdout_text(&out))
}

/// Git provides the active include origins. Use the controller's global
/// configuration, because a worktree's writable config is no authority to
/// admit arbitrary host files.
pub(super) fn checkout_reads(
    settings: &Settings,
    checkout: &marker::Checkout,
    (config_home, setup_only): (Option<&Path>, bool),
    extra: &[PathBuf],
    source_cache: Option<&Path>,
    readable: &mut Vec<PathBuf>,
    read_only: &mut Vec<PathBuf>,
) -> Result<()> {
    let main = checkout.common.parent().unwrap_or(&checkout.root);
    let named_extra = |target: &Path| {
        extra
            .iter()
            .any(|path| target.starts_with(crate::archive::resolve(path)))
    };
    let private = [
        main,
        checkout.root.as_path(),
        settings.roots.common.as_path(),
    ]
    .into_iter()
    .map(|checkout| {
        settings
            .private_env_name(checkout)?
            .at(checkout)
            .map_err(Error::from)
    })
    .collect::<Result<Vec<_>>>()?;
    let private_targets = private
        .iter()
        .chain(settings.private_env_file.iter())
        .chain(settings.user_settings_file().iter())
        .map(|path| crate::archive::resolve(path))
        .collect::<Vec<_>>();
    if main != checkout.root {
        let installed = main.join(".agents/skills");
        let cause = "grant-main-skills-outside";
        if launch_input(&installed)?.is_some_and(|meta| meta.is_dir())
            && crate::archive::resolve(&installed) == installed
            && checkout_input(&installed, main, named_extra, &private_targets, cause)?
        {
            read_only.push(installed.clone());
            for entry in std::fs::read_dir(&installed)
                .map_err(|error| agent_runtime::Error::io("read main skills", &installed, error))?
            {
                let entry = entry.map_err(|error| {
                    agent_runtime::Error::io("read main skill", &installed, error)
                })?;
                let path = entry.path();
                let physical = crate::archive::resolve(&path);
                if physical != path
                    && !private_targets
                        .iter()
                        .chain([&checkout.common, &main.join("tmp")])
                        .any(|target| physical.starts_with(target) || target.starts_with(&physical))
                    && (physical.starts_with(main)
                        || named_extra(&physical)
                        || source_cache.is_some_and(|cache| physical.starts_with(cache)))
                {
                    read_only.push(path);
                }
            }
        }
        if let Some(helper) =
            main_guard_scripts(checkout, main).filter(|dir| !dir.starts_with(&installed))
        {
            let package = helper
                .parent()
                .expect("helper scripts are in the main checkout");
            let descriptor = ["SKILL.md", "SKILL.md.disabled"]
                .into_iter()
                .map(|name| package.join(name))
                .find(|path| tracked_main_file(main, path));
            for path in std::iter::once(helper).chain(descriptor) {
                if checkout_input(&path, main, |_| false, &private_targets, cause)? {
                    read_only.push(path);
                }
            }
        }
    }
    let install = checkout.root.join(crate::settings::ORCH_SETUP);
    if launch_input(&install)?.is_some_and(|meta| meta.is_file()) {
        let orch = install
            .ancestors()
            .nth(2)
            .expect("orch setup has a package");
        let physical_orch = crate::archive::resolve(orch);
        let agent_runtime = physical_orch.with_file_name("agent-runtime");
        let cause = "grant-runtime-package-outside";
        for (package, name) in [(orch, "orch"), (agent_runtime.as_path(), "agent-runtime")] {
            let physical = crate::archive::resolve(package);
            let named = |target: &Path| {
                named_extra(target)
                    || source_cache
                        .is_some_and(|cache| target.starts_with(cache) && target.ends_with(name))
            };
            if checkout_input(package, &checkout.root, named, &private_targets, cause)?
                && (physical != package || !physical.starts_with(&checkout.root))
                && launch_input(package)?.is_some_and(|meta| meta.is_dir())
            {
                readable.push(package.to_path_buf());
            }
        }
        // An entry linked out of an otherwise admitted package still needs its own grant.
        checkout_input(
            &install,
            &physical_orch,
            named_extra,
            &private_targets,
            cause,
        )?;
    }
    let mut add_input = |path: PathBuf, cause| -> Result<()> {
        if checkout_input(&path, main, named_extra, &private_targets, cause)? {
            readable.push(path);
        }
        Ok(())
    };
    for file in ["kendex.settings.toml", ".kendex/settings.toml"] {
        let path = main.join(file);
        if launch_input(&path)?.is_some_and(|meta| meta.is_file()) {
            add_input(path, "grant-checkout-settings-outside")?;
        }
    }
    let copies = if setup_only {
        &settings.worktree_copies[..]
    } else {
        &[]
    };
    for (key, names) in [
        ("grant-worktree-link-outside", &settings.worktree_links[..]),
        ("grant-worktree-copy-outside", copies),
    ] {
        for name in names {
            let relative = Path::new(name);
            if !relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return Err(refused("grant-worktree-link", &[("path", name)]));
            }
            let path = main.join(relative);
            let Some(meta) = launch_input(&path)? else {
                continue;
            };
            if key == "grant-worktree-copy-outside" && !meta.is_file() {
                continue;
            }
            add_input(path, key)?;
        }
    }
    let mut global = Vec::new();
    let mut defaults = Vec::new();
    if let Some(home) = &settings.home {
        global.push(Path::new(home).join(".gitconfig"));
    }
    if let Some(config) = config_home {
        global.push(config.join("git/config"));
        // Git uses these files even when there is no global config.
        for (key, name) in [
            ("core.attributesfile", "git/attributes"),
            ("core.excludesfile", "git/ignore"),
        ] {
            let path = config.join(name);
            let regular = launch_input(&path).map(|meta| meta.is_some_and(|meta| meta.is_file()));
            if !matches!(regular, Ok(false)) {
                defaults.push((key, path, regular));
            }
        }
    }
    if let Some(path) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        global = vec![checkout.root.join(path)];
    }
    let mut global_files = Vec::new();
    for path in global {
        if launch_input(&path)?.is_some_and(|meta| meta.is_file()) {
            global_files.push(path);
        }
    }
    if !global_files.is_empty() || !defaults.is_empty() {
        let config = git_line(
            &checkout.root,
            "global-config-origins",
            &[
                "config",
                "--includes",
                "--show-scope",
                "--show-origin",
                "--null",
                "--list",
            ],
        )
        .map_err(|_| {
            refused(
                "grant-git-config",
                &[("path", &checkout.root.display().to_string())],
            )
        })?;
        readable.extend(global_files);
        let mut fields = config.split_terminator('\0');
        while let (Some(scope), Some(origin), Some(entry)) =
            (fields.next(), fields.next(), fields.next())
        {
            let (key, file) = entry.split_once('\n').unwrap_or((entry, ""));
            // Any scope can replace a default, including with an empty value.
            defaults.retain(|(default_key, _, _)| *default_key != key);
            if scope != "global" {
                continue;
            }
            if let Some(file) = origin.strip_prefix("file:") {
                let input = checkout.root.join(file);
                let target = crate::archive::resolve(&input);
                if target.starts_with(&checkout.root) || target.starts_with(&checkout.common) {
                    return Err(refused(
                        "grant-git-config-checkout",
                        &[("path", &input.display().to_string())],
                    ));
                }
                readable.push(input);
            }
            if matches!(key, "core.attributesfile" | "core.excludesfile") && !file.is_empty() {
                let file = file
                    .strip_prefix("~/")
                    .and_then(|path| {
                        settings
                            .home
                            .as_ref()
                            .map(|home| Path::new(home).join(path))
                    })
                    .unwrap_or_else(|| checkout.root.join(file));
                if launch_input(&file)?.is_some_and(|meta| meta.is_file()) {
                    readable.push(file);
                }
            }
        }
    }
    for (_, path, regular) in defaults {
        if regular? {
            readable.push(path);
        }
    }
    let objects = checkout.common.join("objects");
    let alternates = objects.join("info/alternates");
    if launch_input(&alternates)?.is_some_and(|meta| meta.is_file()) {
        read_only.push(alternates);
        let list = git_line(
            &checkout.root,
            "alternate-object-directories",
            &["count-objects", "-v"],
        )
        .map_err(|_| {
            refused(
                "grant-git-alternates",
                &[("path", &objects.display().to_string())],
            )
        })?;
        for path in list
            .lines()
            .filter_map(|line| line.strip_prefix("alternate: "))
        {
            let path = git_alternate_path(path)?;
            let target = path
                .canonicalize()
                .map_err(|error| agent_runtime::Error::io("resolve Git alternate", &path, error))?;
            if !target.starts_with(&objects) && !named_extra(&target) {
                return Err(refused(
                    "grant-git-alternate-outside",
                    &[
                        ("path", &path.display().to_string()),
                        ("setting", crate::settings::LANE_READABLE_KEY),
                    ],
                ));
            }
            readable.push(path);
        }
    }
    Ok(())
}

/// The directory the existing helper names, where the main checkout
/// actually tracks its installer. Read assignments as data only.
fn main_guard_scripts(checkout: &marker::Checkout, main: &Path) -> Option<PathBuf> {
    let helper = checkout.common.join("hooks/kendex-guards");
    if !std::fs::symlink_metadata(&helper).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(helper).ok()?;
    let setting = |name: &str| {
        let literal = text.lines().find_map(|line| line.strip_prefix(name))?;
        let quoted = literal.strip_prefix('\'')?.strip_suffix('\'')?;
        if quoted.split("'\\''").any(|part| part.contains('\'')) {
            return None;
        }
        Some(PathBuf::from(quoted.replace("'\\''", "'")))
    };
    let named = setting("installed_scripts=")?;
    let relative = setting("installed_scripts_rel=")?;
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        || main.join(&relative) != named
        || named.starts_with(main.join("tmp"))
        || named.canonicalize().ok()? != named
        || !std::fs::metadata(&named).ok()?.is_dir()
    {
        return None;
    }
    tracked_main_file(main, &named.join("install-git-hooks")).then_some(named)
}

fn tracked_main_file(main: &Path, path: &Path) -> bool {
    let Some(relative) = path.strip_prefix(main).ok().and_then(Path::to_str) else {
        return false;
    };
    let file = format!("HEAD:{relative}");
    git_line(main, "main-guard-input", &["cat-file", "-t", &file]).is_ok_and(|kind| kind == "blob")
}

fn checkout_input(
    path: &Path,
    checkout: &Path,
    named_extra: impl Fn(&Path) -> bool,
    private_targets: &[PathBuf],
    cause: &'static str,
) -> Result<bool> {
    let physical = crate::archive::resolve(path);
    if private_targets.contains(&physical) {
        // The lane settings mounts supply the filtered contents at this target.
        return Ok(false);
    }
    if (physical == checkout || !physical.starts_with(checkout)) && !named_extra(&physical) {
        return Err(refused(
            cause,
            &[
                ("path", &path.display().to_string()),
                ("target", &physical.display().to_string()),
                ("setting", crate::settings::LANE_READABLE_KEY),
            ],
        ));
    }
    Ok(true)
}

/// Git count-objects uses quote_c_style for alternate paths. Decode its
/// byte escapes before judging the filesystem path.
fn git_alternate_path(value: &str) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let invalid = || refused("grant-git-alternate-encoding", &[("path", value)]);
    let Some(body) = value.strip_prefix('"') else {
        return Ok(PathBuf::from(value));
    };
    let mut rest = body.strip_suffix('"').ok_or_else(invalid)?.as_bytes();
    let mut path = Vec::with_capacity(rest.len());
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            if byte == b'"' {
                return Err(invalid());
            }
            path.push(byte);
            continue;
        }
        let (&escaped, tail) = rest.split_first().ok_or_else(invalid)?;
        rest = tail;
        path.push(match escaped {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            b'\\' | b'"' => escaped,
            first @ b'0'..=b'3' => match rest {
                [second @ b'0'..=b'7', third @ b'0'..=b'7', tail @ ..] => {
                    rest = tail;
                    (first - b'0') * 64 + (second - b'0') * 8 + (third - b'0')
                }
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        });
    }
    Ok(std::ffi::OsString::from_vec(path).into())
}

pub(super) fn program_inputs(entry: &Path, readable: &mut Vec<PathBuf>) -> Result<()> {
    let entry = std::path::absolute(entry)
        .map_err(|error| agent_runtime::Error::io("locate launch program", entry, error))?;
    let target = entry
        .canonicalize()
        .map_err(|error| agent_runtime::Error::io("resolve launch program", &entry, error))?;
    for package in target.ancestors().skip(1) {
        if package
            .ancestors()
            .skip(1)
            .take(2)
            .any(|parent| parent.ends_with("node_modules"))
            && launch_input(&package.join("package.json"))?.is_some_and(|meta| meta.is_file())
        {
            readable.push(package.to_path_buf());
            break;
        }
    }
    readable.push(entry);
    Ok(())
}

/// The configured helper is selected on the controller before either of
/// the guarded reuse calls. Worktree also loads libraries next to its entry.
fn worktree_entry(cli: &Path) -> Result<PathBuf> {
    let entry = if cli.is_absolute() {
        cli.to_path_buf()
    } else {
        crate::ready::on_path(&cli.to_string_lossy()).ok_or_else(|| {
            refused(
                "grant-worktree-cli",
                &[("path", &cli.display().to_string())],
            )
        })?
    };
    let absolute = std::path::absolute(&entry)
        .map_err(|error| agent_runtime::Error::io("locate worktree helper", &entry, error))?;
    if absolute
        .components()
        .any(|part| part == std::path::Component::ParentDir)
        && let Some((parent, name)) = absolute.parent().zip(absolute.file_name())
    {
        return parent
            .canonicalize()
            .map(|path| path.join(name))
            .map_err(|error| {
                agent_runtime::Error::io("locate worktree helper", &absolute, error).into()
            });
    }
    Ok(absolute)
}

pub(super) fn worktree_inputs(entry: &Path, readable: &mut Vec<PathBuf>) -> Result<()> {
    program_inputs(entry, readable)?;
    let target = entry
        .canonicalize()
        .map_err(|error| agent_runtime::Error::io("resolve worktree helper", entry, error))?;
    for parent in [entry.parent(), target.parent()].into_iter().flatten() {
        let lib = parent.join("lib");
        if launch_input(&lib)?.is_some_and(|meta| meta.is_dir()) {
            readable.push(lib);
        }
        if parent.ends_with("worktree/scripts") {
            let skills = parent
                .ancestors()
                .nth(2)
                .expect("worktree package has a parent");
            for relative in [
                "github/scripts/lib",
                "commit-guards/scripts/lib/settings-names.sh",
            ] {
                let dependency = skills.join(relative);
                if launch_input(&dependency)?.is_some() {
                    readable.push(dependency);
                }
            }
        }
    }
    Ok(())
}

/// How the worktree package answered: the item is another session's (75),
/// a `--keep-on-conflict` reuse that handed its tree back on its own head
/// with the tree's path (76), a failure with its status and first stderr
/// line (the package never started included), or no answer: its bound
/// passed or a signal ended it, so the worktree or the push may stand.
enum Package {
    Owned,
    Unrebased(String),
    Failed(String),
    Unknown(String),
}

/// The worktree package's exit for a `create --reuse --keep-on-conflict`
/// whose tree it handed back without the base (`worktree create --help`).
const REUSE_UNREBASED_EXIT: i32 = 76;

/// `worktree VERB ARGS` in `dir` through the one runner: its stdout, or how
/// it refused.
#[allow(
    clippy::disallowed_methods,
    reason = "a launch's worktree creation, reuse and push through the worktree package, the one runner under the launch's tag"
)]
fn package(
    cli: &Path,
    dir: &Path,
    operation: &'static str,
    args: &[&str],
    bound: Duration,
) -> std::result::Result<String, Package> {
    let out = host::run_tagged_in(
        "launch",
        "worktree",
        cli,
        operation,
        args,
        Place {
            cwd: Some(dir),
            env: crate::settings::worktree_env(),
        },
        bound,
    )
    .map_err(|e| {
        if let agent_runtime::Error::NotStarted { .. } = e {
            Package::Failed(e.to_string())
        } else {
            Package::Unknown(e.to_string())
        }
    })?;
    let first = host::stderr_text(&out)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned();
    match out.status.code() {
        Some(0) => Ok(host::stdout_text(&out)),
        Some(75) => Err(Package::Owned),
        Some(REUSE_UNREBASED_EXIT) => Err(Package::Unrebased(host::stdout_text(&out))),
        Some(code) => Err(Package::Failed(format!("exit={code} {first}"))),
        None => Err(Package::Unknown(format!("exit=signal {first}"))),
    }
}

/// The note a cloud launch is held under where the create's answer was lost.
const CLOUD_CREATE_UNKNOWN: &str = "cloud-create-unknown";

/// The preparation steps a launch records before asking, each read as
/// `<step>-unknown` where its answer is lost.
const WORKTREE_CREATE: &str = "worktree-create";
const WORKTREE_PUSH: &str = "worktree-push";

/// A launch held over a preparation that gave no answer: the step, where it
/// was asked and the runner's cause, for the person whose close settles it.
fn preparing_held(operation: Operation, step: &str, at: &str, cause: &str) -> EffectOutcome {
    operation.hold(json!({
        "note": format!("{step}-unknown"),
        "cause": cause,
        "at": at,
    }))
}

/// How the cloud session's create answered.
enum Created {
    Session(String),
    /// The CLI never started, exited non-zero or answered `ok: false`:
    /// nothing was created.
    Refused(String),
    /// No answer within the bound, an end by a signal, or an answer that
    /// names no session: a session may exist. No documented interface lists cloud sessions by id
    /// (`claude agents --json` names local sessions alone, and the session
    /// list is claude.ai/code's page), so nothing reads it back here.
    Unknown(String),
}

/// `claude [model words] --cloud --output-format json -p PROMPT` under the
/// account the command's environment names, with the bundling switch
/// cleared and the nonessential-traffic switch set, as the session send
/// runs the CLI; the `session_id` its JSON answer carries.
#[allow(
    clippy::disallowed_methods,
    reason = "the cloud session's creation through the Claude CLI, the one runner under the launch's tag; the record is written only once the CLI answered"
)]
fn cloud_create(command: &LaunchCommand, prompt: &str) -> Created {
    // The builder's environment removals reach the child through `env -u`,
    // since the runner only adds; the additions ride the same line.
    let mut args: Vec<String> = Vec::new();
    for name in &command.env_remove {
        args.push("-u".to_owned());
        args.push(name.clone());
    }
    for (name, value) in &command.env {
        args.push(format!("{name}={value}"));
    }
    args.push("CCR_FORCE_BUNDLE=".to_owned());
    args.push("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_owned());
    args.push(command.program.clone());
    args.extend(command.args.iter().cloned());
    args.extend(
        ["--cloud", "--output-format", "json", "-p", prompt]
            .into_iter()
            .map(str::to_owned),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match host::run_tagged_in(
        "launch",
        "claude",
        Path::new("env"),
        "cloud-create",
        &args,
        Place {
            cwd: Some(&command.cwd),
            env: &[],
        },
        CLOUD_BOUND,
    ) {
        Ok(out) => out,
        // A CLI that never started made nothing; one that started and gave
        // no answer may have.
        Err(e @ agent_runtime::Error::NotStarted { .. }) => {
            return Created::Refused(format!("cloud-create-refused cause={e}"));
        }
        Err(e) => return Created::Unknown(format!("cloud-create-unanswered cause={e}")),
    };
    if !out.status.success() {
        // A CLI ended by a signal gave no answer.
        let Some(code) = out.status.code() else {
            return Created::Unknown("cloud-create-unanswered cause=signal".to_owned());
        };
        return Created::Refused(format!(
            "cloud-create-refused exit={code} cause={}",
            host::stderr_text(&out).lines().next().unwrap_or("")
        ));
    }
    let answer: Value = match serde_json::from_str(&host::stdout_text(&out)) {
        Ok(answer) => answer,
        Err(e) => return Created::Unknown(format!("cloud-session-unread cause={e}")),
    };
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Created::Refused(format!(
            "cloud-create-refused cause={}",
            answer.get("error").and_then(Value::as_str).unwrap_or("")
        ));
    }
    match answer
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        Some(id) => Created::Session(id.to_owned()),
        None => Created::Unknown("cloud-session-unread cause=no-session-id".to_owned()),
    }
}

/// Where a confirmed launch binds the lane's session: the native store under
/// the home for the directory, or none for a lane whose sessions live on
/// its host.
enum Sessions<'a> {
    Store {
        home: Option<&'a Path>,
        /// The launch named no home (`LaunchHome::cleared`).
        home_implicit: bool,
        cwd: &'a Path,
        pi_session_dir: Option<&'a Path>,
    },
    Hosted {
        mail_root: Option<String>,
        session_rows_at_launch: Option<usize>,
    },
}

fn launch_outcome(
    operation: Operation,
    harness: Harness,
    sessions: Sessions,
    tmux_session: &str,
    item: &str,
    opened: &OpenedPane,
    polled: Polled,
) -> Result<EffectOutcome> {
    let tmux = opened
        .tmux()
        .ok_or_else(|| refused("controller-phase-on-item", &[]))?;
    Ok(match polled {
        Polled::Ready { identity } => {
            let mut observation = json!({"pane": tmux.pane, "server": tmux.server});
            // The id the launch fixed, else the one lead session that
            // appeared for the cwd since the window opened, under the
            // account home or the harness's default home. Zero or several
            // bind none, noted as a succession notes them: a lane without a
            // session id never runs under a neighbour's. A hosted lane's
            // sessions are on its host and bind nothing here.
            let hosted = matches!(&sessions, Sessions::Hosted { .. });
            let (session_id, mail_root) = match sessions {
                Sessions::Hosted { mail_root, .. } => {
                    observation["note"] = json!("session-hosted");
                    (None, mail_root)
                }
                Sessions::Store {
                    home,
                    cwd,
                    pi_session_dir,
                    ..
                } => {
                    let session_id = match &opened.session_id {
                        Some(id) => Some(id.clone()),
                        None => {
                            let home = home
                                .map(Path::to_path_buf)
                                .or_else(|| agent_runtime::effects::default_home(harness));
                            match home {
                                None => {
                                    observation["note"] = json!("home-unresolved");
                                    None
                                }
                                Some(home) => {
                                    let binding = match pi_session_dir {
                                        Some(dir) => {
                                            operation.appeared_pi_session(dir, cwd, opened)?
                                        }
                                        None => operation
                                            .appeared_session(harness, &home, cwd, opened)?,
                                    };
                                    match binding {
                                        Binding::Bound(session) => Some(session.session_id),
                                        Binding::Absent => {
                                            observation["note"] = json!("session-unbound");
                                            None
                                        }
                                        Binding::Ambiguous(sessions) => {
                                            observation["note"] = json!("session-ambiguous");
                                            observation["sessions"] = json!(sessions);
                                            None
                                        }
                                        // The harness is up in its pane and its
                                        // store could not be read whole: the
                                        // launch is held at this phase with the
                                        // cause, the pane kept, and the
                                        // reconcile reads again.
                                        Binding::Unreadable { cause } => {
                                            observation["note"] = json!("session-store-unreadable");
                                            observation["cause"] = json!(cause);
                                            return Ok(launch_pane_unconfirmed(
                                                operation,
                                                opened,
                                                observation,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    };
                    (session_id, None)
                }
            };
            // The lane launch publishes: its pane and identity pass to the
            // lane record and the whole set is consumed. A handle still
            // standing holds the launch at this phase.
            let wire_identity = identity.identity().clone();
            let mut members = crate::ops::LaneOutcome {
                tmux_session: Some(tmux_session.to_owned()),
                mail_root,
                home_implicit: opened.home_implicit,
                viewer: false,
                session_rows_at_launch: opened.session_rows_at_launch,
            }
            .members();
            if hosted {
                // A confirmation of an older phase may have no recorded
                // host root. Clear the checkout placeholder in that case.
                members.entry("mail_root").or_insert(Value::Null);
            }
            match operation.publish(Published::Target, opened, &identity, observation.clone())? {
                Ok(outcome) => outcome.with_wire(Wire {
                    launch: Some(LaunchIdentity {
                        pane: Some(tmux.pane.clone()),
                        server: Some(tmux.server),
                        server_start: Some(tmux.server_start),
                        pid: Some(wire_identity.pid as u64),
                        start: Some(wire_identity.start.clone()),
                    }),
                    session_id,
                    window: Some(format!("{tmux_session}:{item}")),
                    home: opened.home.clone(),
                    members,
                    ..Wire::default()
                }),
                Err(operation) => {
                    observation["note"] = json!("launch-handles-standing");
                    launch_pane_unconfirmed(*operation, opened, observation)
                }
            }
        }
        Polled::Gone => launch_pane_gone(operation, opened, "pane-gone", json!({}))?,
        Polled::Pending { reading, state, .. } => {
            launch_pane_unconfirmed(operation, opened, pending_observation(&reading, &state))
        }
        Polled::Unobservable { cause } => launch_pane_unconfirmed(
            operation,
            opened,
            json!({"observed": "unobservable", "cause": cause}),
        ),
    })
}

/// The marker as it stands for a local lane whose launch ended before its
/// window: read back three-valued, so the outcome says whether the hook
/// will find the lane.
fn marker_reading(checkout: &marker::Checkout, item: &str) -> Value {
    json!(match marker::read_in(&checkout.common, item) {
        Reading::Live(_) => "present",
        Reading::Gone => "absent",
        Reading::Unreadable { .. } => "unreadable",
    })
}

/// The launch cells of the reconcile matrix: no phase means nothing opened,
/// `failed`; a recorded pane gone, or its server
/// replaced or gone, is `failed`; one an unanswering server still holds is
/// `unconfirmed`; one the harness holds at its composer or working is
/// `confirmed` with the identity read; any other reading is `unconfirmed`
/// with that reading and the pane marked present, which a close may
/// supersede.
///
/// A hosted lane's launch past its preparation had its sandbox created:
/// its sandbox stands at the detached exec or window phase, whatever the
/// reconcile reads of the harness.
pub(super) fn reconcile_launch(run: &Run, intent: &Intent) -> Result<EffectOutcome> {
    let (lane, _) = lane_for_intent(run.engine.path, &intent.id)?;
    let checkout = if matches!(surface_of(lane.host.as_deref()), Surface::Local(()))
        && let Some(root) = lane.mail_root.as_deref()
    {
        match recorded_checkout(run, intent, &lane, Path::new(root)) {
            Ok(checkout) => Some(checkout),
            Err(e) if intent.phase.is_none() => {
                let operation = super::lane_operation::open(run, intent)?;
                return Ok(operation.settle(Word::Failed, refusal_observation(&e)));
            }
            // The pane's recorded identity still owns its recovery. Its
            // changed checkout cannot supply a marker or a rollback path.
            Err(_) => None,
        }
    } else {
        None
    };
    let created = matches!(surface_of(lane.host.as_deref()), Surface::Hosted(_))
        && intent.phase.as_ref().is_some_and(state::hosted_handoff);
    let mut outcome = reconcile_window(run, intent, checkout.as_ref())?;
    if created {
        outcome.annotate(SANDBOX, json!(STANDING));
    }
    keep_launcher_readings(&mut outcome, intent.observation.as_ref());
    if let Some(checkout) = &checkout {
        outcome = rollback_local_views(
            outcome,
            Some(&checkout.root),
            &lane.item,
            intent.seat_view.as_deref(),
        );
    }
    Ok(outcome)
}

/// Every outcome recorded over a launch after its launcher ran replaces the
/// intent's observation, and no later read can establish again what the
/// launcher did for the pane: `outcome` carries those readings over from
/// `prior`, and nothing else of it, since its window readings are stale.
pub(super) fn keep_launcher_readings(outcome: &mut EffectOutcome, prior: Option<&Value>) {
    let Some(prior) = prior else { return };
    for key in LAUNCHER_READINGS {
        if let Some(value) = prior.get(key) {
            outcome.annotate(key, value.clone());
        }
    }
}

fn reconcile_window(
    run: &Run,
    intent: &Intent,
    checkout: Option<&marker::Checkout>,
) -> Result<EffectOutcome> {
    let (lane, item) = lane_for_intent(run.engine.path, &intent.id)?;
    let mut operation = super::lane_operation::open(run, intent)?;
    // Every standing handle is read by its own key first.
    operation.read_standing(None)?;
    let Some(phase) = &intent.phase else {
        return Ok(operation.settle(
            Word::Failed,
            json!({"reconcile": "launch", "phase": "none", "cause": "nothing-opened"}),
        ));
    };
    // At `opening` the window may or may not have opened before this
    // process ended: adopt the pane the intent's receipt names, fail the
    // recorded pane that never registered, or fail `nothing-opened`. The
    // adopted pane is recorded as `window-opened` under the recovered session
    // identity and judged as any other, its receipt noted on the
    // outcome; a pending reading binds no pane and leaves the lane as found
    // for the next reconcile. The marker written before the window is read
    // back on the outcome of a launch that ended there.
    let (opened, registered) = match phase {
        // A cloud create asked and never answered, its asking process ended
        // included, may have made a session nothing here can name: the
        // launch stays held until a close supersedes it, and says until when
        // a session it makes may still appear.
        Phase::CloudCreate {
            worktree,
            answer_by,
        } => {
            return Ok(operation.hold(json!({
                "reconcile": "launch",
                "note": CLOUD_CREATE_UNKNOWN,
                "worktree": worktree,
                "answer_by": answer_by,
            })));
        }
        // A preparation asked and never answered, its asking process ended
        // included, may stand: a provider's started or created sandbox, a
        // worktree. The launch is held, and keeps its slot, until a close
        // supersedes it.
        Phase::Preparing { step, at } => {
            return Ok(operation.hold(json!({
                "reconcile": "launch",
                "note": format!("{step}-unknown"),
                "at": at,
            })));
        }
        phase if phase.is_herdr() => return Err(refused("controller-phase-on-item", &[])),
        Phase::Opening { opening } => match operation.recover_opening(opening)? {
            Recovered::Adopted {
                pane,
                identity,
                registered,
            } => {
                let opened = opening.into_opened(pane.id.clone(), Some(identity))?;
                operation.record_phase(Phase::WindowOpened {
                    opened: opened.clone(),
                })?;
                (opened, Some(registered))
            }
            Recovered::Pending { note, cause } => {
                let mut outcome =
                    operation.hold(opening_observation("launch", note, cause.as_deref()));
                if let Some(checkout) = checkout {
                    outcome.annotate("marker", marker_reading(checkout, &lane.item));
                }
                return Ok(outcome);
            }
            Recovered::Failed { note, cause } => {
                let mut outcome =
                    operation.settle(Word::Failed, opening_observation("launch", note, cause));
                if matches!(surface_of(lane.host.as_deref()), Surface::Local(())) {
                    outcome.annotate("startup_output", Value::Null);
                }
                if let Some(checkout) = checkout {
                    outcome.annotate("marker", marker_reading(checkout, &lane.item));
                }
                return Ok(outcome);
            }
        },
        Phase::WindowOpened { opened }
        | Phase::Delivering { opened, .. }
        | Phase::Delivered { opened, .. }
        | Phase::IdentityRead { opened, .. } => (opened.clone(), None),
    };
    let mut outcome = judge_opened(operation, run, intent, &lane, &item, &opened)?;
    if let Some(registered) = registered {
        outcome.annotate("registered", registered);
    }
    Ok(outcome)
}

/// Judge the pane a launch intent names past `opening`: gone, or its server
/// replaced or gone, is `failed`; one an unanswering server still holds, or
/// one the host did not answer for, is `unconfirmed` with the cause; one
/// the harness holds at its composer or working is `confirmed` with the
/// identity read; any other reading is `unconfirmed` with that reading and
/// the pane marked present. With an identity in the phase, only that
/// process is the harness.
fn judge_opened(
    mut operation: Operation,
    run: &Run,
    intent: &Intent,
    lane: &Lane,
    item: &str,
    opened: &OpenedPane,
) -> Result<EffectOutcome> {
    let pane = match operation.observe_pane(opened)? {
        Observed::Unobservable { cause } => {
            return Ok(launch_pane_unconfirmed(
                operation,
                opened,
                json!({"reconcile": "launch", "observed": "unobservable", "cause": cause}),
            ));
        }
        Observed::Gone { cause } => {
            return launch_pane_gone(
                operation,
                opened,
                cause,
                json!({"reconcile": "launch", "observed": "gone"}),
            );
        }
        Observed::Present(pane) => pane,
    };
    let retain = matches!(surface_of(lane.host.as_deref()), Surface::Local(()));
    finish_retention(operation, opened, &pane, retain, |operation| {
        judge_present(operation, run, intent, lane, item, opened, &pane)
    })
}

fn judge_present(
    mut operation: Operation,
    run: &Run,
    intent: &Intent,
    lane: &Lane,
    item: &str,
    opened: &OpenedPane,
    pane: &Pane,
) -> Result<EffectOutcome> {
    let Some(harness) = pane_harness(run.engine.path, lane, Some(intent))? else {
        return Ok(launch_pane_unconfirmed(
            operation,
            opened,
            json!({"reconcile": "launch", "observed": "present", "cause": "harness-unknown"}),
        ));
    };
    let target = Target::new(&run.settings.engine.harness_binaries, harness)?;
    let hosted = matches!(surface_of(lane.host.as_deref()), Surface::Hosted(_));
    let owns = |name: &str| (hosted && name == "ssh") || target.owns(name);
    let (foreground, mut state, screen) =
        match operation.read_pane_screen(pane, harness, &owns, opened.identity.as_ref())? {
            Reading::Live(read) => read,
            Reading::Gone => {
                return launch_pane_gone(
                    operation,
                    opened,
                    "pane-gone",
                    json!({"reconcile": "launch", "observed": "gone"}),
                );
            }
            Reading::Unreadable { cause } => {
                return Ok(launch_pane_unconfirmed(
                    operation,
                    opened,
                    json!({"reconcile": "launch", "observed": "unobservable", "cause": cause}),
                ));
            }
        };
    let Foreground {
        reading,
        harness: read,
    } = foreground;
    // An identity first read here is the attempt's from now on, written into
    // the phase and the set before the outcome.
    let mut opened = opened.clone();
    if opened.identity.is_none()
        && let Some(identity) = &read
    {
        operation.record_identity(&mut opened, identity)?;
    }
    let opened = &opened;
    if up(&state)
        && let Some(identity) = read
    {
        let cwd = lane
            .mail_root
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_default();
        // The sessions are read under the home the launch recorded on its
        // opening, never one resolved again in this process: a Pi lane on a
        // seat keeps Pi's root, never the seat. An opening that recorded none
        // reads the account the lane records.
        let home = opened
            .home
            .as_deref()
            .or(lane.account.as_deref())
            .map(PathBuf::from);
        let sessions = if hosted {
            Sessions::Hosted {
                mail_root: opened.hosted_mail_root.clone(),
                session_rows_at_launch: opened.session_rows_at_launch,
            }
        } else {
            Sessions::Store {
                home: home.as_deref(),
                home_implicit: opened.home_implicit,
                cwd: &cwd,
                pi_session_dir: opened.pi_session_dir.as_deref(),
            }
        };
        // The session the launch resolved, never the one tmux reports for
        // the pane, which in a grouped session may be the other's name.
        let session =
            operation.fleet_session(None, fleet_tmux_session(run.engine.path)?.as_deref())?;
        let mut outcome = launch_outcome(
            operation,
            harness,
            sessions,
            &session,
            item,
            opened,
            Polled::Ready { identity },
        )?;
        outcome.annotate("reconcile", json!("launch"));
        return Ok(outcome);
    }
    // Pi's session_start event carries session context without the terminal
    // state needed to identify a startup screen holding the brief.
    if harness == Harness::Pi
        && let agent_runtime::observe::State::Unjudged { cause } = &mut state
        && cause.as_str() == "composer-undrawn"
        && screen.contains("Radius extends your Pi")
        && screen.contains("enter to sign up")
        && screen.contains("escape to return")
    {
        *cause = "startup-screen-blocks-brief".to_owned();
    }
    let mut observation = pending_observation(&reading, &state);
    observation["reconcile"] = json!("launch");
    observation["observed"] = json!("present");
    Ok(launch_pane_unconfirmed(operation, opened, observation))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the rows write the item files and directories the launch reads"
)]
#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::state::{LaneStatus, ModelClass};

    #[test]
    fn checkout_settings_links_use_only_contained_named_or_projected_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let checkout = root.join("checkout");
        fs::create_dir_all(checkout.join(".kendex")).unwrap();
        let contained = checkout.join("owned.toml");
        let elsewhere = root.join("fixture.toml");
        fs::write(&contained, "# contained fixture").unwrap();
        fs::write(&elsewhere, "# shared fixture").unwrap();
        let cause = "grant-checkout-settings-outside";
        for relative in ["kendex.settings.toml", ".kendex/settings.toml"] {
            let name = checkout.join(relative);
            std::os::unix::fs::symlink(&contained, &name).unwrap();
            assert!(checkout_input(&name, &checkout, |_| false, &[], cause).unwrap());
            fs::remove_file(&name).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &name).unwrap();
            let refused = checkout_input(&name, &checkout, |_| false, &[], cause).unwrap_err();
            assert_eq!(refused.key(), cause);
            assert!(
                checkout_input(&name, &checkout, |target| target == elsewhere, &[], cause).unwrap()
            );
            assert!(
                !checkout_input(
                    &name,
                    &checkout,
                    |_| false,
                    std::slice::from_ref(&elsewhere),
                    cause
                )
                .unwrap()
            );
        }
    }

    /// A tmux server the row started on its own socket, ended when the row
    /// ends.
    struct OwnServer(agent_runtime::intent::TmuxEndpoint);

    impl OwnServer {
        fn start(dir: &Path) -> OwnServer {
            let socket = dir.join("tmux.sock");
            let tmux = |args: &[&str]| {
                let out = std::process::Command::new("tmux")
                    .arg("-S")
                    .arg(&socket)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                String::from_utf8(out.stdout).unwrap()
            };
            tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "t",
                "exec sleep 600",
            ]);
            let identity = tmux(&["display-message", "-p", "#{pid} #{start_time}"]);
            let (pid, start) = identity.trim().split_once(' ').unwrap();
            OwnServer(agent_runtime::intent::TmuxEndpoint {
                socket,
                pid: pid.parse().unwrap(),
                start: start.parse().unwrap(),
                process_start: None,
            })
        }

        /// End the server and wait for its process to go.
        fn end(&self) {
            let _ = std::process::Command::new("tmux")
                .arg("-S")
                .arg(&self.0.socket)
                .arg("kill-server")
                .output();
            let pid = u32::try_from(self.0.pid).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !matches!(
                agent_runtime::process::identity(pid),
                agent_runtime::reading::Reading::Gone
            ) {
                assert!(std::time::Instant::now() < deadline, "the server ended");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    impl Drop for OwnServer {
        fn drop(&mut self) {
            let _ = std::process::Command::new("tmux")
                .arg("-S")
                .arg(&self.0.socket)
                .arg("kill-server")
                .output();
        }
    }

    /// A fresh local launch under a Herdr controller opens on the newest
    /// departed tmux server still standing. One that ended is passed over,
    /// also where another live process now holds its pid under another
    /// start, and with none standing the run's own reach serves; one that
    /// cannot be read, its own process still running, refuses.
    #[test]
    fn a_fresh_launch_under_herdr_passes_over_departed_servers_that_ended() {
        use agent_runtime::intent::TmuxEndpoint;
        type Opened = std::result::Result<Option<TmuxEndpoint>, &'static str>;
        let dir = tempfile::tempdir().unwrap();
        let roots = agent_runtime::settings::Roots {
            project: dir.path().into(),
            common: dir.path().into(),
        };
        let settings = crate::settings::load(
            &roots,
            &[],
            &crate::settings::Flags {
                state_dir: Some(dir.path().into()),
                private_env: false,
            },
        )
        .unwrap();
        let env = agent_runtime::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = dir.path().join(agent_runtime::record::FLEET_FILE_NAME);
        let run = super::super::Run::with_reach(
            &path,
            &settings,
            agent_runtime::effects::Reach {
                mail_program: dir.path().join("lane-mail"),
                mail_root: dir.path().into(),
                notice_to: agent_runtime::effects::NoticeAudience::Owner,
                socket: None,
            },
            &env,
            agent_runtime::record::Locking::FLOCK,
            &agent_runtime::clock::SystemClock,
        );
        let overseer: agent_runtime::controller::Overseer = serde_json::from_value(json!({
            "generation": 3,
            "runtime": "herdr",
            "herdr": {
                "terminal": {"core": {"id": "fixture-core"}, "address": "t1"},
                "original": {"pid": 302, "start": "ticks:4"},
                "foreground": {"pid": 303, "start": "ticks:5"},
            },
        }))
        .unwrap();
        let live_dir = dir.path().join("live");
        let ended_dir = dir.path().join("ended");
        fs::create_dir_all(&live_dir).unwrap();
        fs::create_dir_all(&ended_dir).unwrap();
        let live = OwnServer::start(&live_dir);
        let ended = OwnServer::start(&ended_dir);
        ended.end();
        let ended = ended.0.clone();
        // A live process, this test's own, that no socket answers for.
        let unread = TmuxEndpoint {
            socket: ended.socket.clone(),
            pid: u64::from(std::process::id()),
            start: ended.start,
            process_start: None,
        };
        let agent_runtime::reading::Reading::Live(own) =
            agent_runtime::process::identity(std::process::id())
        else {
            panic!("this test's own process reads live");
        };
        let unanswering = TmuxEndpoint {
            process_start: Some(own.start),
            ..unread.clone()
        };
        // A start in the `lstart:` form, read on every host, that no process
        // running now carries: the pid holder is not the recorded server.
        let reused = TmuxEndpoint {
            process_start: Some("lstart:Thu Jan  1 00:00:00 1970".into()),
            ..unread.clone()
        };
        let rows: [(Vec<TmuxEndpoint>, Opened); 6] = [
            (vec![ended.clone()], Ok(None)),
            (
                vec![ended.clone(), live.0.clone()],
                Ok(Some(live.0.clone())),
            ),
            (vec![reused], Ok(None)),
            (vec![unanswering], Err("server-unreachable")),
            (vec![live.0.clone(), ended], Ok(Some(live.0.clone()))),
            (vec![unread], Err("server-unreachable")),
        ];
        for (departed, expected) in rows {
            let opened = super::super::local_launch_endpoint(
                &run,
                TmuxLaunchRoute::Fresh,
                Some(&overseer),
                &departed,
                false,
            );
            let opened = match opened {
                Ok(None) => Ok(None),
                Ok(Some(super::super::LaunchEndpoint::Exact {
                    server,
                    create_session: true,
                })) => Ok(Some(TmuxEndpoint::from(&server))),
                Ok(Some(_)) => panic!("{departed:?}: not an exact endpoint with its session"),
                Err(error) => Err(error.key()),
            };
            assert_eq!(opened, expected, "{departed:?}");
        }
    }

    /// A pane the harness holds on Claude Code's account question never
    /// reads up, so the launch wait ends pending on it; the launch then
    /// ends `unconfirmed`, the pane kept, with the question named in its
    /// observation for the overseer to act on.
    #[test]
    fn a_launch_on_the_account_question_ends_unconfirmed_naming_it() {
        use agent_runtime::observe::{Dialog, ProcessReading, State};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let env = agent_runtime::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = root.join(agent_runtime::record::FLEET_FILE_NAME);
        let intent = json!({
            "id": "launch-session:KEN-7:1-1", "op": "launch-session", "target": "KEN-7",
            "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started",
        });
        fs::write(
            &path,
            json!({
                "lanes": [{"item": "KEN-7", "status": "preparing", "harness": "claude"}],
                "intents": [intent],
            })
            .to_string(),
        )
        .unwrap();
        let run = super::super::Run::with_reach(
            &path,
            &settings,
            agent_runtime::effects::Reach {
                mail_program: root.join("lane-mail"),
                mail_root: root.clone(),
                notice_to: agent_runtime::effects::NoticeAudience::Owner,
                socket: None,
            },
            &env,
            agent_runtime::record::Locking::FLOCK,
            &agent_runtime::clock::SystemClock,
        );
        let intent: Intent = serde_json::from_value(intent).unwrap();
        let operation = super::super::lane_operation::open(&run, &intent).unwrap();
        let opened: OpenedPane = serde_json::from_value(json!({
            "pane": "%5", "server": 101, "server_start": 10, "socket": "/fleet.sock",
            "since_ms": 0,
        }))
        .unwrap();
        let state = State::Asking {
            dialog: Dialog::AccountSwitch,
        };
        assert!(!up(&state), "the launch wait passes over the question");
        let polled = Polled::Pending {
            identity: None,
            reading: ProcessReading::HarnessUp,
            state,
            screen_tail: Vec::new(),
        };
        let outcome = launch_outcome(
            operation,
            Harness::Claude,
            Sessions::Store {
                home: None,
                home_implicit: false,
                cwd: &root,
                pi_session_dir: None,
            },
            "fleet",
            "KEN-7",
            &opened,
            polled,
        )
        .unwrap()
        .wire("orch-runtime");
        assert_eq!(
            outcome.outcome,
            agent_runtime::protocol::Outcome::Unconfirmed
        );
        assert_eq!(
            outcome.launch.and_then(|launch| launch.pane).as_deref(),
            Some("%5")
        );
        let observation = outcome.observation.unwrap();
        assert_eq!(observation["state"]["state"], "asking", "{observation}");
        assert_eq!(
            observation["state"]["dialog"], "account-switch",
            "{observation}"
        );
    }

    fn bound_lane(account: &str, mail_root: Option<&Path>) -> Lane {
        Lane {
            item: "KEN-7".to_owned(),
            tracker: None,
            repo: None,
            harness: Some("claude".to_owned()),
            window: None,
            account: Some(account.to_owned()),
            home: None,
            home_implicit: false,
            host: None,
            kind: None,
            mail_root: mail_root.map(|p| p.display().to_string()),
            mail_root_confirmed: false,
            surface: None,
            model: None,
            effort: None,
            class: Some(ModelClass::Standard),
            class_reason: Some("general implementation work".to_owned()),
            class_missed: None,
            session_id: Some("0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c".to_owned()),
            session_since: None,
            launched_at: None,
            running_at: None,
            status: LaneStatus::Stopped,
            over_cap: None,
            launch: None,
            session_rows_at_launch: None,
            viewer: false,
            reservation: None,
            read_only: false,
            touched: None,
            in_scope: None,
            carried: Vec::new(),
            extra: Default::default(),
        }
    }

    fn request(account: &str, mail_root: &Path) -> LaunchLane {
        LaunchLane {
            item: "KEN-7".to_owned(),
            harness: "claude".to_owned(),
            mail_root: mail_root.display().to_string(),
            permission: None,
            tracker: None,
            repo: None,
            account: Some(account.to_owned()),
            model: None,
            effort: None,
            class: Some("standard".to_owned()),
            class_reason: Some("general implementation work".to_owned()),
            kind: None,
            host: None,
            surface: None,
            over_cap: None,
            exclude_account: None,
            judge_account: false,
            refresh: false,
            desktop: false,
            kvm: false,
            read_only: None,
            brief_file: None,
            repo_dir: None,
            scope_range: None,
            in_scope: Vec::new(),
            obligation: None,
        }
    }

    /// The cloud CLI as `cloud_create` runs it: `sh -c SCRIPT`, the create's
    /// own words after it as the script's positional parameters.
    fn cloud_cli(cwd: PathBuf, script: &str) -> LaunchCommand {
        LaunchCommand {
            program: "sh".to_owned(),
            args: vec!["-c".to_owned(), script.to_owned()],
            env: Default::default(),
            env_remove: Vec::new(),
            env_files: Default::default(),
            cwd,
            brief_arg: None,
            brief_path: None,
            confinement: None,
            copilot_model_list_unavailable: None,
        }
    }

    /// A cloud create whose CLI never started made nothing, so it is
    /// refused and a second launch may ask again, never held for a person
    /// over nothing.
    #[test]
    fn a_cloud_create_whose_cli_never_started_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let gone = cloud_cli(dir.path().join("gone"), "exit 0");
        assert!(matches!(
            cloud_create(&gone, "brief"),
            Created::Refused(cause) if cause.starts_with("cloud-create-refused")
        ));
    }

    /// A cloud create whose CLI started and ended by a signal gave no
    /// answer, so a session may exist and the create is unknown, never a
    /// refusal that lets a second launch create a second session beside one
    /// that may stand.
    #[test]
    fn a_cloud_create_whose_cli_is_killed_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let killed = cloud_cli(dir.path().to_owned(), "kill -KILL $$");
        assert!(matches!(
            cloud_create(&killed, "brief"),
            Created::Unknown(cause) if cause == "cloud-create-unanswered cause=signal"
        ));
    }

    /// A cloud session's description is its first message: a session told
    /// its output mode only later writes its first reply under no mode. The
    /// description closes on the cloud session words for its branch after a
    /// blank line, then on the mode's sentence on the last line, for either
    /// mode.
    #[test]
    fn a_cloud_description_closes_on_its_branch_words_then_its_output_mode() {
        let words = CLOUD_SESSION_TEXT
            .replace("{branch}", "ken-1")
            .replace("{hooks}", CLOUD_HOOKS_RUN);
        let stages = Stages::of(&Default::default()).unwrap();
        for (mode, sentence) in [
            (LaneOutput::Quiet, QUIET_TEXT),
            (LaneOutput::Normal, NORMAL_TEXT),
        ] {
            assert_eq!(
                cloud_prompt("Review KEN-1.", "ken-1", &stages, mode),
                format!(
                    "Review KEN-1.\n\n{}\n{}",
                    words.trim_end(),
                    sentence.trim_end()
                ),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn cloud_prompt_follows_the_selected_git_hooks_stage() {
        for (stages_word, expected_instruction) in [
            (
                "git-hooks",
                concat!(
                    "The initial empty commit and every other commit instruction below, including reporting a pre-PR blocker in a commit, apply only after the required hooks are armed. ",
                    "If you cannot arm the required hooks, report the blocker in this cloud session, skip every commit instruction, and end your turn."
                ),
            ),
            ("", "arm none and run no hook installer."),
        ] {
            let stages = Stages::of(
                &[(crate::policy::STAGES_KEY.to_owned(), stages_word.to_owned())].into(),
            )
            .unwrap();
            let prompt = cloud_prompt("Review KEN-1.", "ken-1", &stages, LaneOutput::Quiet);
            let (before_first_commit, after_first_commit) =
                prompt.split_once("git commit --allow-empty").unwrap();
            assert!(
                before_first_commit.contains(expected_instruction),
                "expected hook instruction before first commit for ORCH_STAGES={stages_word:?}: {expected_instruction}"
            );
            assert!(
                after_first_commit.contains(
                    "record the refusal or blocker in a commit message or committed report"
                )
            );
            assert!(!prompt.contains("commit anyway"));
        }
    }

    /// The worktree package read by the runner's three values. One that
    /// never started made nothing and fails the launch; one that started
    /// and outran its bound, or that a signal ended, may have made the
    /// worktree or the push, so it is unknown: a start that failed is never
    /// held for a person over nothing, and a create or push that may have
    /// acted is never settled failed.
    #[test]
    fn the_worktree_package_never_started_fails_and_one_with_no_answer_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let sh = Path::new("/bin/sh");
        let gone = dir.path().join("gone");
        let started = |script: &str, bound: Duration| {
            package(sh, dir.path(), "create", &["-c", script], bound)
        };
        assert!(matches!(
            package(sh, &gone, "create", &["-c", "exit 0"], BOUND_TEST),
            Err(Package::Failed(cause)) if cause.contains("gone")
        ));
        assert!(matches!(
            started("kill -KILL $$", BOUND_TEST),
            Err(Package::Unknown(cause)) if cause.starts_with("exit=signal")
        ));
        assert!(matches!(
            started("exec sleep 5", Duration::from_millis(200)),
            Err(Package::Unknown(_))
        ));
        assert!(
            matches!(started("exit 3", BOUND_TEST), Err(Package::Failed(cause)) if cause.starts_with("exit=3"))
        );
    }

    const BOUND_TEST: Duration = Duration::from_secs(10);

    fn resume_file(cwd: Option<PathBuf>) -> ResumeFile {
        ResumeFile {
            path: PathBuf::from("/transcript.jsonl"),
            cwd,
        }
    }

    /// The relaunch router. A bound session resumes under the same harness
    /// and account when the destination home holds its file; a request on
    /// another account whose home lacks the file starts fresh with
    /// `account-switched`, a same-account destination with no file for the
    /// fixed id with `session-absent`; a standing
    /// handoff that says `fresh` and a changed harness keep their causes.
    #[test]
    fn a_relaunch_on_another_account_or_without_its_session_file_starts_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        fs::create_dir_all(&cwd).unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
        let file = agent_runtime::effects::fixed_file(Harness::Claude, &a, &cwd, id).unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "{}\n").unwrap();
        let lane = bound_lane(&a.display().to_string(), Some(&cwd));
        let same = request(&a.display().to_string(), &cwd);
        let other = request(&b.display().to_string(), &cwd);
        let owner = &|harness, home: &Path, cwd: &Path, id: &str| {
            agent_runtime::effects::session_owner(harness, home, cwd, id).map(|cwd| ResumeFile {
                path: file.clone(),
                cwd,
            })
        };
        assert!(matches!(
            route_of(&lane, &same, None, Some(&a), owner),
            Route::Resume { session_id, file: Some(path), .. } if session_id == id && path == file
        ));
        assert!(matches!(
            route_of(&lane, &same, Some(Relaunch::Resume), Some(&a), owner),
            Route::Resume { .. }
        ));
        assert!(matches!(
            route_of(&lane, &other, None, Some(&b), owner),
            Route::Fresh {
                cause: Some("account-switched")
            }
        ));
        // The same account recorded, the file gone from the destination.
        fs::remove_file(&file).unwrap();
        assert!(matches!(
            route_of(&lane, &same, None, Some(&a), owner),
            Route::Fresh {
                cause: Some("session-absent")
            }
        ));
        fs::write(&file, "{}\n").unwrap();
        assert!(matches!(
            route_of(&lane, &same, Some(Relaunch::Fresh), Some(&a), owner),
            Route::Fresh {
                cause: Some("session-retired")
            }
        ));
        let mut codex = same.clone();
        codex.harness = "codex".to_owned();
        assert!(matches!(
            route_of(&lane, &codex, None, Some(&a), owner),
            Route::Fresh {
                cause: Some("harness-switched")
            }
        ));
        let mut unbound = lane.clone();
        unbound.session_id = None;
        assert!(matches!(
            route_of(&unbound, &same, None, Some(&a), owner),
            Route::Fresh { cause: None }
        ));
    }

    /// The relaunch route reads the destination session store for the bound
    /// id through the session owner's fixed-id lookup, for every resumable
    /// harness and three-valued: absent starts fresh `session-absent`,
    /// present resumes, unreadable refuses before any window. The working
    /// directory reaches the Claude arm alone: a Codex lane with no
    /// `mail_root` is still looked up.
    #[test]
    fn a_relaunch_reads_the_destination_store_for_each_resumable_harness() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        fs::create_dir_all(&cwd).unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
        let account = home.display().to_string();
        let bound = |harness: &str, root: Option<&Path>| {
            let mut lane = bound_lane(&account, root);
            lane.harness = Some(harness.to_owned());
            lane
        };
        let request = |harness: &str| {
            let mut r = request(&account, &cwd);
            r.harness = harness.to_owned();
            r
        };
        // The lookup as the route sees it: each row's reading, and which
        // working directory the route handed it.
        let asked: std::cell::RefCell<Vec<(Harness, PathBuf)>> = Default::default();
        let answer = std::cell::RefCell::new(Reading::Gone);
        let owner = |harness: Harness, _: &Path, cwd: &Path, _: &str| {
            asked.borrow_mut().push((harness, cwd.to_path_buf()));
            answer.borrow().clone()
        };
        assert!(matches!(
            route_of(
                &bound("codex", None),
                &request("codex"),
                None,
                Some(&home),
                &owner
            ),
            Route::Fresh {
                cause: Some("session-absent")
            }
        ));
        assert!(matches!(
            route_of(
                &bound("copilot", None),
                &request("copilot"),
                None,
                Some(&home),
                &owner
            ),
            Route::Fresh {
                cause: Some("session-absent")
            }
        ));
        assert!(matches!(
            route_of(
                &bound("claude", None),
                &request("claude"),
                None,
                Some(&home),
                &owner
            ),
            Route::Resume { .. }
        ));
        assert_eq!(
            asked.borrow().clone(),
            vec![
                (Harness::Codex, PathBuf::from("")),
                (Harness::Copilot, PathBuf::from("")),
            ],
            "Codex and Copilot are looked up with no directory; Claude with none recorded is not"
        );
        asked.borrow_mut().clear();
        *answer.borrow_mut() = Reading::Live(resume_file(None));
        assert!(matches!(
            route_of(&bound("claude", Some(&cwd)), &request("claude"), None, Some(&home), &owner),
            Route::Resume { session_id, .. } if session_id == id
        ));
        assert!(matches!(
            route_of(
                &bound("codex", Some(&cwd)),
                &request("codex"),
                None,
                Some(&home),
                &owner
            ),
            Route::Resume { .. }
        ));
        assert_eq!(
            asked.borrow().clone(),
            vec![
                (Harness::Claude, cwd.clone()),
                (Harness::Codex, PathBuf::from(""))
            ],
            "the working directory reaches the Claude arm alone"
        );
        *answer.borrow_mut() = Reading::Unreadable {
            cause: "store-unreadable",
        };
        assert!(
            matches!(
                route_of(
                    &bound("copilot", Some(&cwd)),
                    &request("copilot"),
                    None,
                    Some(&home),
                    &owner
                ),
                Route::Refuse { .. }
            ),
            "an unreadable store refuses before any window"
        );
    }

    /// A Claude Code relaunch on another account resumes the bound session
    /// where the request's account's home proves it this lane's, and starts
    /// fresh `account-switched` on every other store answer, never refusing;
    /// the same account keeps its refusals. A switch the store cannot
    /// decide, or one of another harness, starts fresh without asking it.
    #[test]
    fn a_claude_relaunch_on_another_account_resumes_where_that_home_holds_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        let other = dir.path().join("other");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&other).unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
        let lane = bound_lane(&a.display().to_string(), Some(&cwd));
        let same = request(&a.display().to_string(), &cwd);
        let switch = request(&b.display().to_string(), &cwd);
        let resume = ("resume", None);
        let switched = ("fresh", Some("account-switched"));
        let said = |route: Route| -> (&'static str, Option<&'static str>) {
            if let Route::Resume { session_id, .. } = &route {
                assert_eq!(session_id, id);
            }
            (route.word(), route.cause())
        };
        // The store's answer, and the route on the same account and on a
        // switch to `b` with `b` as the destination.
        let rows = [
            (
                Reading::Live(resume_file(Some(cwd.clone()))),
                resume,
                resume,
            ),
            (Reading::Live(resume_file(None)), resume, resume),
            (Reading::Gone, ("fresh", Some("session-absent")), switched),
            (
                Reading::Unreadable {
                    cause: "store-unreadable",
                },
                ("refuse", Some("store-unreadable")),
                switched,
            ),
            (
                Reading::Live(resume_file(Some(other.clone()))),
                ("refuse", Some("session-owned-elsewhere")),
                switched,
            ),
        ];
        for (answer, on_same, on_switch) in rows {
            let asked: std::cell::RefCell<Vec<PathBuf>> = Default::default();
            let owner = |_: Harness, home: &Path, _: &Path, _: &str| {
                asked.borrow_mut().push(home.to_path_buf());
                answer.clone()
            };
            assert_eq!(
                said(route_of(&lane, &same, None, Some(&a), &owner)),
                on_same
            );
            assert_eq!(
                said(route_of(&lane, &switch, None, Some(&b), &owner)),
                on_switch
            );
            assert_eq!(asked.borrow().clone(), vec![a.clone(), b.clone()]);
        }
        // A switch whose destination holds the session keeps the standing
        // handoff's word.
        let holds =
            |_: Harness, _: &Path, _: &Path, _: &str| Reading::Live(resume_file(Some(cwd.clone())));
        assert_eq!(
            said(route_of(
                &lane,
                &switch,
                Some(Relaunch::Fresh),
                Some(&b),
                &holds
            )),
            ("fresh", Some("session-retired"))
        );
        assert_eq!(
            said(route_of(
                &lane,
                &switch,
                Some(Relaunch::Resume),
                Some(&b),
                &holds
            )),
            resume
        );
        // Switches the store is never asked about: no account named (the
        // record's home handed in), no destination, another harness.
        let unasked = |_: Harness, _: &Path, _: &Path, _: &str| -> Reading<ResumeFile> {
            panic!("a switch the store cannot decide asked it")
        };
        let mut accountless = switch.clone();
        accountless.account = None;
        assert_eq!(
            said(route_of(&lane, &accountless, None, Some(&a), &unasked)),
            switched
        );
        assert_eq!(
            said(route_of(&lane, &switch, None, None, &unasked)),
            switched
        );
        let mut unrooted = lane.clone();
        unrooted.mail_root = None;
        assert_eq!(
            said(route_of(&unrooted, &switch, None, Some(&b), &unasked)),
            switched
        );
        for harness in ["codex", "copilot"] {
            let mut lane = lane.clone();
            lane.harness = Some(harness.to_owned());
            let mut r = switch.clone();
            r.harness = harness.to_owned();
            assert_eq!(
                said(route_of(&lane, &r, None, Some(&b), &unasked)),
                switched,
                "{harness}"
            );
        }
    }

    #[test]
    fn a_lane_line_turns_compaction_off_where_the_harness_can_and_carries_the_lane_words() {
        for harness in [
            Harness::Claude,
            Harness::Codex,
            Harness::Copilot,
            Harness::Pi,
        ] {
            let mut intent = LaunchIntent {
                harness,
                home: None,
                account: None,
                cwd: PathBuf::from("/w/KEN-7"),
                model: None,
                effort: None,
                agent: None,
                repo: None,
                permission: Permission::Native,
                question_tool: QuestionTool::Off,
                compaction: lane_compaction(harness),
                brief: agent_runtime::launch::Brief::None,
                resume: None,
                session_id: None,
                env: Default::default(),
                env_remove: Vec::new(),
                compaction_env: None,
                extra_args: Vec::new(),
                program: None,
                grants: None,
                claude_sign_in: None,
                context_tier: Default::default(),
            };
            let cwd = intent.cwd.clone();
            lane_words(&mut intent, &cwd, "launch-session:KEN-1:probe", None);
            let command = agent_runtime::launch::build(&intent).unwrap();
            match harness.compaction_off_words() {
                Some(words) => assert!(
                    words.iter().all(|w| command.args.iter().any(|a| a == w)),
                    "{harness:?}: {:?}",
                    command.args
                ),
                None => assert!(
                    !command.args.iter().any(|a| a.contains("compact")),
                    "{harness:?}: {:?}",
                    command.args
                ),
            }
            assert_eq!(
                command.env.get("KENDEX_USER_EMAIL").map(String::as_str),
                Some("")
            );
            assert_eq!(
                command.env.get("KENDEX_LANE_ORIGIN").map(String::as_str),
                Some("/w/KEN-7")
            );
            assert_eq!(
                command.env.get(state::LANE_ATTEMPT_ENV).map(String::as_str),
                Some("launch-session:KEN-1:probe")
            );
        }
    }

    #[test]
    fn only_detached_hosted_pi_starts_in_regular_mode() {
        let cwd = PathBuf::from("/w/KEN-7");
        let request = request("account", &cwd);
        let created = hosted::Created {
            target: "lane.example".to_owned(),
            path: cwd.display().to_string(),
            prefix: "launch-on-host".to_owned(),
            preparing: false,
            proof: None,
            pi_root: None,
            pi_home: None,
            copilot_home: None,
            read_prefix: None,
            unrebased: false,
            notices: Default::default(),
        };
        let ssh = SshClient {
            program: "ssh".to_owned(),
            connect: "ConnectTimeout=5".to_owned(),
        };
        for (harness, client, mode) in [
            (Harness::Pi, Client::Detached, Some("regular")),
            (Harness::Pi, Client::Window, None),
            (Harness::Claude, Client::Detached, None),
            (Harness::Codex, Client::Detached, None),
            (Harness::Copilot, Client::Detached, None),
        ] {
            let intent = LaunchIntent {
                harness,
                home: None,
                account: None,
                cwd: cwd.clone(),
                model: None,
                effort: None,
                agent: None,
                repo: None,
                permission: Permission::Native,
                question_tool: QuestionTool::Off,
                compaction: lane_compaction(harness),
                brief: agent_runtime::launch::Brief::File { path: cwd.clone() },
                resume: None,
                session_id: None,
                env: Default::default(),
                env_remove: Vec::new(),
                compaction_env: None,
                extra_args: Vec::new(),
                program: None,
                grants: None,
                claude_sign_in: None,
                context_tier: Default::default(),
            };
            let command = hosted_command(
                &request,
                &created,
                intent,
                "opening-brief",
                client,
                false,
                &ssh,
            )
            .unwrap();
            let line = command.args.last().unwrap().strip_suffix('\'').unwrap();
            let (words, brief) = line.rsplit_once(' ').unwrap();
            assert_eq!(brief, "opening-brief", "{harness:?} {client:?}");
            let mode_word = words.split_once(" --tui-mode ").map(|(_, mode)| mode);
            assert_eq!(mode_word, mode, "{harness:?} {client:?}");
        }
    }

    #[test]
    fn a_relaunch_refuses_a_bound_session_another_directory_owns() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        let other = dir.path().join("other");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&other).unwrap();
        let home = dir.path().join("home");
        let account = home.display().to_string();
        let mut lane = bound_lane(&account, Some(&cwd));
        lane.harness = Some("codex".to_owned());
        let mut r = request(&account, &cwd);
        r.harness = "codex".to_owned();
        let elsewhere = |_: Harness, _: &Path, _: &Path, _: &str| {
            Reading::Live(resume_file(Some(other.clone())))
        };
        assert!(matches!(
            route_of(&lane, &r, None, Some(&home), &elsewhere),
            Route::Refuse {
                cause: "session-owned-elsewhere"
            }
        ));
        let own =
            |_: Harness, _: &Path, _: &Path, _: &str| Reading::Live(resume_file(Some(cwd.clone())));
        assert!(matches!(
            route_of(&lane, &r, None, Some(&home), &own),
            Route::Resume { .. }
        ));
        // A spelling that resolves to the lane's directory is its own.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&cwd, &link).unwrap();
        let linked = |_: Harness, _: &Path, _: &Path, _: &str| {
            Reading::Live(resume_file(Some(link.clone())))
        };
        assert!(matches!(
            route_of(&lane, &r, None, Some(&home), &linked),
            Route::Resume { .. }
        ));
    }

    /// A hosted Copilot lane's model list is read under the provider's read
    /// prefix, never the lane's own prefix; a provider naming no read prefix
    /// gets no read. The lane's own prefix ends any line run under it, so a
    /// read made there answers nothing.
    #[allow(
        clippy::disallowed_methods,
        reason = "the row runs the words through the reader the operation's `copilot_tier_through` runs, since no operation opens here"
    )]
    #[test]
    fn a_hosted_copilot_model_list_is_read_under_the_read_prefix_never_the_lane_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join("ssh");
        crate::write_executable(
            &ssh,
            "#!/bin/bash\nPATH=\"${0%/*}/host:$PATH\" exec bash -c \"${@: -1}\"\n",
        );
        std::fs::create_dir(dir.path().join("host")).unwrap();
        let list = r#"{"models":[{"id":"claude-opus-5.5"}]}"#;
        crate::write_executable(
            &dir.path().join("host").join("copilot"),
            format!(
                "#!/bin/bash\n[ \"$*\" = '--headless --stdio --no-auto-update' ] || exit 64\nbody='{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{list}}}'\nprintf 'Content-Length: %s\\r\\n\\r\\n%s' \"${{#body}}\" \"$body\"\ncat > /dev/null\n"
            ),
        );
        let intent = LaunchIntent {
            harness: Harness::Copilot,
            home: None,
            account: None,
            cwd: dir.path().to_path_buf(),
            model: Some("claude-opus-5.5".to_owned()),
            effort: None,
            agent: None,
            repo: None,
            permission: Permission::Native,
            question_tool: QuestionTool::Off,
            compaction: lane_compaction(Harness::Copilot),
            brief: agent_runtime::launch::Brief::None,
            resume: None,
            session_id: None,
            env: Default::default(),
            env_remove: Vec::new(),
            compaction_env: None,
            extra_args: Vec::new(),
            program: None,
            grants: None,
            claude_sign_in: None,
            context_tier: Default::default(),
        };
        let client = SshClient {
            program: ssh.display().to_string(),
            connect: "ConnectTimeout=5".to_owned(),
        };
        let want: Value = serde_json::from_str(list).unwrap();
        for (read_prefix, read) in [(Some("exec bash -c"), Some(&want)), (None, None)] {
            let created = hosted::Created {
                target: "lane.example".to_owned(),
                path: dir.path().display().to_string(),
                prefix: "exit 9 #".to_owned(),
                preparing: false,
                proof: None,
                pi_root: None,
                pi_home: None,
                copilot_home: None,
                read_prefix: read_prefix.map(str::to_owned),
                unrebased: false,
                notices: Default::default(),
            };
            let got = hosted_model_list_words(&client, &created, &intent)
                .unwrap()
                .map(|words| {
                    let words: Vec<&str> = words.iter().map(String::as_str).collect();
                    agent_runtime::harness::copilot_model_list("ssh", &ssh, &words, &[])
                });
            assert_eq!(
                got.as_ref().map(|r| r.as_ref().ok()),
                read.map(Some),
                "{read_prefix:?}"
            );
        }
    }

    /// A relaunch's failure gives the record's confirmed root back only
    /// where its own run took up the sandbox that root stands in and its
    /// create then failed naming no other holder of the item. A fresh
    /// sandbox, a create naming another holder, or any failure after the
    /// create answered (`admission-missing`, a refused admit) keeps the root
    /// pending.
    #[test]
    fn a_relaunch_keeps_its_sandbox_only_on_a_reading_that_took_it_up() {
        use ParkKind::{None as Never, Verb};
        use hosted::Started::{Unknown, Up};
        for (case, relaunch, park, start, create_unclaimed, kept) in [
            (
                "sandbox-started, create failed",
                true,
                Verb,
                Some(Up),
                true,
                true,
            ),
            ("park=none, create failed", true, Never, None, true, true),
            (
                "sandbox-started, create answered",
                true,
                Verb,
                Some(Up),
                false,
                false,
            ),
            (
                "park=none, create answered",
                true,
                Never,
                None,
                false,
                false,
            ),
            ("item-unknown", true, Verb, Some(Unknown), true, false),
            ("list no row", true, Verb, None, true, false),
            ("first launch", false, Never, None, true, false),
        ] {
            assert_eq!(
                sandbox_kept(relaunch, park, start, create_unclaimed),
                kept,
                "{case}"
            );
        }
    }
}
