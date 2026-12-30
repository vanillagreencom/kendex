//! Launch intent and the one command builder.
//!
//! A caller states what it wants (harness, home, model, effort, posture,
//! brief) and this module spells the command once: the permission word, the
//! prompt switches, the launch settings, the resume form, the environment a
//! lane must not inherit and the one it must carry. Nothing outside it
//! writes a harness flag. The brief travels as a file: the shell line reads
//! it at run time, so brief newlines never cross terminal input.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::confine::{Confinement, Grants, Word};
use crate::error::{Error, Result};
use crate::harness::{
    COPILOT_LONG_TIER, COPILOT_SERVER_WORDS, Harness, PermissionMeaning, copilot_long_tier_at_par,
    copilot_model_list,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// The harness's own prompts stand.
    #[default]
    Native,
    /// Full bypass: every tool runs with nobody at the pane.
    Bypass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum QuestionTool {
    #[default]
    Off,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Compaction {
    /// The harness compacts on its own.
    #[default]
    Native,
    /// The runtime's context judge owns the window; the harness is told not
    /// to compact. Refused on a harness with no such word.
    Off,
}

/// How the first instruction reaches the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Brief {
    /// No brief: the session opens at its prompt.
    None,
    /// A file whose whole text is the opening instruction.
    File { path: PathBuf },
}

/// A session to continue rather than start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub session_id: String,
    /// Pi resumes by session file, not id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<PathBuf>,
}

/// How a launch on a named Claude account signs in, resolved by the site
/// that named the account ([`crate::accounts::usage::sign_in`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeSignIn {
    /// The account's stored login.
    StoredLogin,
    /// The account's declared token file, whose text the launch exports as
    /// [`CLAUDE_TOKEN_VAR`].
    TokenFile(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchIntent {
    pub harness: Harness,
    /// The account home. `None` keeps the harness's default home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
    /// The account the launch spends, routed to the harness through the
    /// variable its provider reads (`Harness::account_var`). For every
    /// harness but Pi that is the home variable, so `account` and `home`
    /// name one directory or `home` alone is given; a Pi launch on a Claude
    /// seat names the seat here and Pi's own root in `home`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<PathBuf>,
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The name the opener gives the session: a lane's item, `controller`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The repository the session works for, `OWNER/REPO` as the caller
    /// names it: a Herdr terminal carries it as its `kendex.repo` label.
    /// The runtime derives none from the directory or its remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default)]
    pub permission: Permission,
    #[serde(default)]
    pub question_tool: QuestionTool,
    #[serde(default)]
    pub compaction: Compaction,
    #[serde(default = "brief_none")]
    pub brief: Brief,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// The session id a fresh launch records under, for a harness that
    /// takes one (`Harness::session_id_words`); refused on one that does
    /// not, since the caller then binds the session file by appearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Environment the child must see beyond the inherited one: the
    /// opener's own variables, which this builder names none of. A name
    /// also listed in `env_remove` is cleared, then set, so the child never
    /// sees an inherited value under it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Environment names the child must not inherit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_remove: Vec<String>,
    /// The variable the opener reads a Codex session's compaction settings
    /// from: the launch writes there the settings its own command carries
    /// (`codex_compaction_overrides`), empty for a command carrying none,
    /// which also clears an inherited value. The opener names it, since the
    /// reader is the opener's; a launch naming none writes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_env: Option<String>,
    /// Extra words appended as given, for a caller that knows the harness.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// The executable to run in place of the harness's name on `PATH`, for
    /// an install at a configured location. Absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    /// What a worker's launch may reach: the harness runs inside the
    /// wrapper unless its own answer is unconfined. `None` spells no
    /// wrapper, as a controller's launch does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants: Option<Grants>,
    /// The sign-in of the named Claude account the launch bills: set, the
    /// launch clears every inherited credential that would sign it in over
    /// that account's own ([`CLAUDE_OUTRANKING`]); `None` for a launch
    /// naming none, which clears none. Off the JSON contract, so only a site
    /// that resolved the account sets it.
    #[serde(skip)]
    pub claude_sign_in: Option<ClaudeSignIn>,
    /// The context tier the session starts on, decided once by the step
    /// that starts the session ([`build_local`] for a local one) from the
    /// model list of the machine the session signs in on
    /// ([`ContextTier::of_copilot_list`]), and spelled here. Off the JSON
    /// contract, so only a site that decided it sets it.
    #[serde(skip)]
    pub context_tier: ContextTier,
}

/// Give a local Pi lane the same transcript directory its caller reads,
/// and load the caller's read-only model projection when it has one.
pub fn configure_pi_worker(
    intent: &mut LaunchIntent,
    session_dir: &Path,
    fresh_session_id: Option<&str>,
    extension: Option<&Path>,
) -> Result<()> {
    let path_word = |path: &Path| {
        path.is_absolute()
            .then(|| path.to_str().map(str::to_owned))
            .flatten()
            .ok_or_else(|| Error::refused("pi-worker-path-invalid", &[]))
    };
    if intent.harness != Harness::Pi {
        return Err(Error::refused("pi-worker-harness-invalid", &[]));
    }
    let directory = path_word(session_dir)?;
    let extension = extension.map(path_word).transpose()?;
    intent
        .extra_args
        .extend(["--session-dir".to_owned(), directory]);
    if let Some(id) = fresh_session_id {
        intent
            .extra_args
            .extend(["--session-id".to_owned(), id.to_owned()]);
    }
    if let Some(extension) = extension {
        intent
            .extra_args
            .extend(["--extension".to_owned(), extension]);
    }
    Ok(())
}

/// The context tier a launch starts on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ContextTier {
    /// No tier word: the harness's own setting chooses, Copilot's persisted
    /// `contextTier`.
    #[default]
    Native,
    /// Copilot's long-context tier ([`COPILOT_LONG_TIER`]), for a model
    /// Copilot's own list prices the same at both tiers.
    Long,
    /// No tier word, since Copilot's model list could not be read: the cause.
    Unread(String),
}

impl ContextTier {
    /// The tier a Copilot launch of `model` starts on, given its model-list
    /// read ([`copilot_model_list`]): [`ContextTier::Long`] where the list
    /// prices the model the same at both tiers ([`copilot_long_tier_at_par`]),
    /// [`ContextTier::Unread`] with the cause where no list was read, else
    /// [`ContextTier::Native`].
    pub(crate) fn of_copilot_list(
        read: std::result::Result<serde_json::Value, String>,
        model: &str,
    ) -> ContextTier {
        match read {
            Ok(list) if copilot_long_tier_at_par(&list, model) => ContextTier::Long,
            Ok(_) => ContextTier::Native,
            Err(cause) => ContextTier::Unread(cause),
        }
    }

    /// A Copilot caller either spells the tier or handles the unread cause.
    pub fn copilot_words(&self) -> std::result::Result<&'static [&'static str], &str> {
        match self {
            ContextTier::Native => Ok(&[]),
            ContextTier::Long => Ok(&COPILOT_LONG_TIER),
            ContextTier::Unread(cause) => Err(cause),
        }
    }
}

fn brief_none() -> Brief {
    Brief::None
}

/// The spelled command: program, argv, the environment to set and clear,
/// and whether the brief is read from a file at run time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
    /// Variables the pane's shell sets from a file's text when the line
    /// runs, for a secret: the value is never in the line, the launch
    /// script or any process's argv, only in the environment the harness
    /// inherits through `exec`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env_files: BTreeMap<String, PathBuf>,
    pub cwd: PathBuf,
    /// Where the brief sits in `args`: the index whose word is replaced by
    /// the file's text when the line is rendered for a shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_arg: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_path: Option<PathBuf>,
    /// For an intent that names grants: the wrapper the line runs the
    /// program under, or why this harness runs without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confinement: Option<Confinement>,
    /// Why the launch's Copilot model list could not be read, where it
    /// could not ([`ContextTier::Unread`]): the session then starts with no
    /// tier word, on Copilot's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copilot_model_list_unavailable: Option<String>,
}

/// The key an unread Copilot model list's cause is recorded under, on the
/// command (`LaunchCommand::copilot_model_list_unavailable`) and on every
/// launch record and effect outcome that carries it.
pub const COPILOT_MODEL_LIST_UNAVAILABLE: &str = "copilot_model_list_unavailable";

/// The names every launch clears, so the child never writes the launching
/// session's records or answers as it: a tmux window takes the server's
/// environment, so the scrub rides in the rendered line and not in the
/// launcher's process. Claude Code's nested marker, session ids and project
/// root; Codex's thread and sandbox markers; Pi's subagent role and parent
/// session. Account and home
/// variables are not listed: the launch sets the child's own after the
/// scrub. A variable of the opener's own, such as the model a session
/// declares to its review, is the opener's to clear or set
/// (`LaunchIntent::env_remove`, `LaunchIntent::env`).
pub const LAUNCH_SCRUB: [&str; 10] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_SESSION_ID",
    "CLAUDE_PROJECT_DIR",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "PI_SUBAGENT_CHILD_AGENT",
    "PI_SUBAGENT_PARENT_SESSION_ID",
    "PI_BRIDGE_PARENT_SESSION_ID",
];

/// The desktop session's display names, through which a key, pointer or
/// capture tool finds the owner's screen. A worker's launch clears them
/// unless its grants authorize the desktop; a controller acts on the
/// owner's desktop, so its launch keeps what its window's environment
/// holds, which is the server environment its opener started.
pub const DESKTOP_DISPLAY: [&str; 3] =
    ["WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE"];

/// The name a controller's launch gives its session, the one launch that
/// keeps the desktop's display names.
pub const CONTROLLER_AGENT: &str = "controller";

/// The variables a launch declares the model it pins under, read back by
/// `agent-runtime session model` where the session's own record names none,
/// and the name its opener gives the session, which no harness records.
/// Every launch clears these before it sets what it pins, so a session never
/// answers with its opener's.
pub const LAUNCH_MODEL_VAR: &str = "AGENT_RUNTIME_LAUNCH_MODEL";
pub const LAUNCH_AGENT_VAR: &str = "AGENT_RUNTIME_LAUNCH_AGENT";
/// The selected effort, read by `orch-runtime session` for an authenticated
/// launch when the native session did not record one.
pub const LAUNCH_EFFORT_VAR: &str = "AGENT_RUNTIME_LAUNCH_EFFORT";

/// Claude's prompt switches a full-bypass launch sets to `1` in the
/// environment, which the provider reads from the launch environment only
/// (its permission-modes and env-vars pages): the inline-shell and
/// substitution critical-path prompts and, from Claude Code v2.1.311, the
/// whole critical-path removal prompt in bypassPermissions mode. The
/// provider leaves the third without effect while a PermissionRequest
/// hook, a Bash deny or ask rule, or a nested session stands.
pub const CLAUDE_BYPASS_ENV: [&str; 3] = [
    "CLAUDE_CODE_DISABLE_INLINE_SHELL_RM_PROMPT",
    "CLAUDE_CODE_DISABLE_SUBSTITUTION_RM_PROMPT",
    "CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS",
];

/// The Codex compaction-limit keys a launch records.
const CODEX_COMPACTION_KEYS: [&str; 3] = [
    "model_auto_compact_token_limit",
    "model_auto_compact_token_limit_scope",
    "model_post_turn_compact_threshold_percent",
];

/// The shared skills tree a Copilot launch names back: any `COPILOT_HOME`
/// value turns it off. The pane's own shell expands `$HOME` when the line
/// runs (`LaunchCommand::shell_line`), so the same text serves a lane on
/// another machine.
pub const COPILOT_SKILLS_DIRS: &str = "$HOME/.agents/skills";

/// The variable a declared token file's text is exported under.
pub const CLAUDE_TOKEN_VAR: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// The environment a launch on a named Claude account clears, since its
/// tmux window takes the server's environment and an inherited credential
/// bills whoever owns it. Claude Code ranks each above a stored `/login`
/// (https://code.claude.com/docs/en/authentication § Authentication
/// precedence): the provider selections of rank 1, with Claude Platform on
/// AWS, Anthropic-managed Google Cloud and Bedrock's Mantle endpoint beside
/// them (https://code.claude.com/docs/en/env-vars, `CLAUDE_CODE_USE_*`),
/// ranks 2, 3 and 5, and the profile and federation variables of rank 6. A
/// declared token file's export, rank 5, is set over its cleared name, so
/// nothing above it stands. `apiKeyHelper`, an active profile file and a
/// gateway sign-in are settings, files and stored sessions, which no launch
/// environment reaches. `ANTHROPIC_BASE_URL` goes too: Claude Code sends the
/// login's token in `Authorization` to the endpoint it names
/// (https://code.claude.com/docs/en/llm-gateway-protocol § Request headers).
/// A Pi `pi-claude/` seat's launch clears the same names, since the bridge
/// starts its Claude child on the window's environment where no account
/// router supplies one (`pi-extensions/pi-claude-bridge/src/query-options.ts`);
/// a Pi launch on its own `anthropic/` provider bills no named seat
/// ([`crate::harness::Harness::pool`]) and is given no sign-in to clear for.
/// The mailbox's cloud-session send (`lane-mail`, `lm_send_channel`) clears
/// the same names, so a directive reaches the session this account created.
pub const CLAUDE_OUTRANKING: [&str; 13] = [
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_MANTLE",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    CLAUDE_TOKEN_VAR,
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_BASE_URL",
];

/// Spell the command for an intent. Refuses an intent the harness cannot
/// honour: compaction off where it has no word, a model-free lane launch is
/// the caller's to refuse.
pub fn build(intent: &LaunchIntent) -> Result<LaunchCommand> {
    build_command(intent, false)
}

/// The command a local launch of `intent` runs: its context tier decided
/// once, on this final intent, then spelled. Every step that starts a
/// session on this machine builds through here, so none starts a Copilot
/// session without the decision; a hosted launch decides its tier from its
/// host's list ([`crate::effects::Operation::copilot_tier_through`]) and
/// calls [`build`], as a preview build does. A model list
/// that cannot be read leaves the tier native and names its cause on the
/// command (`copilot_model_list_unavailable`), which the caller records.
pub fn build_local(intent: &mut LaunchIntent) -> Result<LaunchCommand> {
    intent.context_tier = copilot_context_tier(intent)?;
    build(intent)
}

/// The caller established that the hosted provider confines file access.
/// A full Claude bypass supplies consent for this launch alone.
pub fn build_with_hosted_claude_consent(intent: &LaunchIntent) -> Result<LaunchCommand> {
    build_command(intent, true)
}

fn build_command(intent: &LaunchIntent, hosted_claude_consent: bool) -> Result<LaunchCommand> {
    let h = intent.harness;
    let mut args: Vec<String> = Vec::new();
    let mut env = intent.env.clone();
    let mut env_remove = intent.env_remove.clone();
    let controller = intent.agent.as_deref() == Some(CONTROLLER_AGENT);
    let desktop: &[&str] = if controller || intent.grants.as_ref().is_some_and(|g| g.desktop) {
        &[]
    } else {
        &DESKTOP_DISPLAY
    };
    let confinement = intent
        .grants
        .as_ref()
        .map(|grants| {
            let mut grants = grants.clone();
            if let Some(program) = intent.program.as_ref().filter(|program| {
                program.is_absolute() && program.is_file() && !grants.readable.contains(program)
            }) {
                grants.readable.push(program.clone());
            }
            crate::confine::confinement(crate::confine::Host::this(), h, &grants)
        })
        .transpose()?;
    for &name in LAUNCH_SCRUB.iter().chain(desktop) {
        if !env_remove.iter().any(|n| n == name) {
            env_remove.push(name.to_owned());
        }
    }
    let effort = intent
        .effort
        .as_deref()
        .filter(|word| !word.is_empty())
        .or_else(|| {
            // `Harness::model_words` passes Pi's existing model suffix through
            // when the launch does not supply a separate level.
            let model = intent.model.as_deref().filter(|_| h == Harness::Pi)?;
            let (_, level) = model.rsplit('/').next()?.rsplit_once(':')?;
            Some(level)
        });
    env.remove(LAUNCH_EFFORT_VAR);
    for (name, pinned) in [
        (LAUNCH_MODEL_VAR, intent.model.as_deref()),
        (LAUNCH_AGENT_VAR, intent.agent.as_deref()),
        (LAUNCH_EFFORT_VAR, effort),
    ] {
        if !env_remove.iter().any(|n| n == name) {
            env_remove.push(name.to_owned());
        }
        if let Some(word) = pinned.filter(|w| !w.is_empty()) {
            env.insert(name.to_owned(), word.to_owned());
        }
    }
    if let Some(program) = &intent.program
        && !program.is_absolute()
    {
        return Err(Error::refused(
            "program-relative",
            &[
                ("harness", h.name()),
                ("program", &program.display().to_string()),
            ],
        ));
    }
    if let Some(home) = &intent.home {
        if !home.is_absolute() {
            return Err(Error::refused(
                "home-relative",
                &[("harness", h.name()), ("home", &home.display().to_string())],
            ));
        }
        env.insert(h.home_var().to_owned(), home.display().to_string());
    }
    if let Some(account) = &intent.account {
        if !account.is_absolute() {
            return Err(Error::refused(
                "account-relative",
                &[
                    ("harness", h.name()),
                    ("account", &account.display().to_string()),
                ],
            ));
        }
        let var = h.account_var(intent.model.as_deref());
        // The account's variable is the home's on every harness but a Pi
        // launch on another provider's seat: there the home names Pi's root
        // and the account the seat. One variable with two directories is a
        // request this builder cannot spell, so it is refused, never judged.
        match env.get(var) {
            Some(home) if home != &account.display().to_string() => {
                return Err(Error::refused(
                    "account-home-conflict",
                    &[
                        ("harness", h.name()),
                        ("variable", var),
                        ("home", home),
                        ("account", &account.display().to_string()),
                    ],
                ));
            }
            Some(_) => {}
            None => {
                env.insert(var.to_owned(), account.display().to_string());
            }
        }
    }
    let full_bypass = full_bypass(h, intent.permission, &intent.extra_args);
    let claude_consent = hosted_claude_consent && h == Harness::Claude && full_bypass;
    // Claude reads one overlay. Compaction and hosted consent merge with the
    // common settings below when either applies.
    if h != Harness::Claude || (intent.compaction == Compaction::Native && !claude_consent) {
        args.extend(
            h.settings_words_for(controller)
                .into_iter()
                .map(str::to_owned),
        );
    }
    env.extend(
        h.settings_env()
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned())),
    );
    let copilot_model_list_unavailable = match (&intent.context_tier, h) {
        (tier, Harness::Copilot) => match tier.copilot_words() {
            Ok(words) => {
                args.extend(words.iter().map(|word| (*word).to_owned()));
                None
            }
            Err(cause) => Some(cause.to_owned()),
        },
        (ContextTier::Native, Harness::Claude | Harness::Codex | Harness::Pi) => None,
        (
            ContextTier::Long | ContextTier::Unread(_),
            Harness::Claude | Harness::Codex | Harness::Pi,
        ) => {
            return Err(Error::Unsupported {
                operation: "context-tier",
                subject: h.name().to_owned(),
                cause: "the harness has no launch word for a context tier".to_owned(),
            });
        }
    };
    if let Some(model) = &intent.model {
        args.extend(h.model_words(model, intent.effort.as_deref()));
    } else if let Some(effort) = &intent.effort {
        args.extend(h.effort_words(effort));
    }
    // The canonical word is added only where no permission word stands, so
    // it is never doubled under an alias such as `--yolo`. The prompt
    // switches and the Copilot trust grant ride a full bypass alone: the
    // provider gives the switches no effect outside bypassPermissions mode.
    if full_bypass && h.permission_word_in(&intent.extra_args).is_none() {
        args.extend(h.bypass_words().into_iter().map(str::to_owned));
    }
    match h {
        Harness::Claude => {
            env.insert("CLAUDE_CODE_RETRY_WATCHDOG".to_owned(), "1".to_owned());
            // The launch already chose between a resume and a fresh start, so
            // Claude Code's question on a session another account started
            // has no one to answer it. The variable turns the question off
            // (Claude Code 2.1.339's changelog).
            env.insert(
                "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG".to_owned(),
                "1".to_owned(),
            );
            // Long usage waits belong to the watch's account wall route.
            env.insert(
                "CLAUDE_CODE_RETRY_WATCHDOG_MAX_USAGE_LIMIT_WAIT_MS".to_owned(),
                "1000".to_owned(),
            );
            if full_bypass {
                for name in CLAUDE_BYPASS_ENV {
                    env.insert(name.to_owned(), "1".to_owned());
                }
            }
        }
        Harness::Copilot => {
            // `true` also trusts the folder and loads its hooks; every
            // other command carries it empty so an inherited value does
            // not reach the lane.
            env.insert(
                "COPILOT_ALLOW_ALL".to_owned(),
                if full_bypass { "true" } else { "" }.to_owned(),
            );
            // The lane's own gh commands use GH_TOKEN and GITHUB_TOKEN.
            env_remove.push(crate::confine::COPILOT_TOKEN_VAR.to_owned());
            // A confined launch hands Copilot its token through the
            // environment, which Copilot passes to every shell command and
            // MCP server it starts unless this option names the variable
            // (`copilot --help`, 1.0.124). The option takes several names,
            // so the one-word form keeps it from taking the next word.
            if let Some(Confinement::Confined { .. }) = &confinement {
                args.push(format!(
                    "--secret-env-vars={}",
                    crate::confine::COPILOT_TOKEN_VAR
                ));
            }
            env.entry("COPILOT_SKILLS_DIRS".to_owned())
                .or_insert_with(|| COPILOT_SKILLS_DIRS.to_owned());
        }
        Harness::Pi | Harness::Codex => {}
    }
    let mut env_files = BTreeMap::new();
    if let Some(sign_in) = &intent.claude_sign_in {
        for name in CLAUDE_OUTRANKING {
            if !env_remove.iter().any(|n| n == name) {
                env_remove.push(name.to_owned());
            }
        }
        match sign_in {
            ClaudeSignIn::StoredLogin => {}
            ClaudeSignIn::TokenFile(file) => {
                env_files.insert(CLAUDE_TOKEN_VAR.to_owned(), file.clone());
            }
        }
    }
    match intent.question_tool {
        QuestionTool::Off => args.extend(h.question_off_words().into_iter().map(str::to_owned)),
        QuestionTool::Keep => {}
    }
    match (intent.compaction, claude_consent) {
        (Compaction::Native | Compaction::Off, true) => {
            let overlay =
                crate::harness::claude_settings(intent.compaction == Compaction::Off, true);
            args.extend(["--settings".to_owned(), overlay]);
        }
        (Compaction::Native, false) => {}
        (Compaction::Off, false) => match h.compaction_off_words() {
            Some(words) => args.extend(words),
            None => {
                return Err(Error::Unsupported {
                    operation: "compaction-off",
                    subject: h.name().to_owned(),
                    cause: "the harness has no launch word that turns its own compaction off"
                        .to_owned(),
                });
            }
        },
    }
    if let Some(resume) = &intent.resume {
        match h {
            Harness::Claude => args.extend(["--resume".to_owned(), resume.session_id.clone()]),
            Harness::Codex => args.extend(["resume".to_owned(), resume.session_id.clone()]),
            Harness::Copilot => args.push(format!("--resume={}", resume.session_id)),
            Harness::Pi => {
                let Some(file) = &resume.session_file else {
                    return Err(Error::refused(
                        "resume-file-missing",
                        &[("harness", "pi"), ("session", &resume.session_id)],
                    ));
                };
                args.extend(["--session".to_owned(), file.display().to_string()]);
            }
        }
    }
    if let Some(id) = &intent.session_id {
        match h.session_id_words(id) {
            Some(words) => args.extend(words),
            None => {
                return Err(Error::Unsupported {
                    operation: "session-id",
                    subject: h.name().to_owned(),
                    cause: "the harness has no launch word that fixes its session id".to_owned(),
                });
            }
        }
    }
    args.extend(intent.extra_args.iter().cloned());
    if h == Harness::Codex
        && let Some(name) = &intent.compaction_env
    {
        env.insert(name.clone(), codex_compaction_overrides(&args));
    }
    let mut brief_arg = None;
    let mut brief_path = None;
    match &intent.brief {
        Brief::None => {}
        Brief::File { path } => {
            if !path.is_absolute() {
                return Err(Error::refused(
                    "brief-relative",
                    &[("path", &path.display().to_string())],
                ));
            }
            match h {
                Harness::Copilot => {
                    args.push("-i".to_owned());
                }
                Harness::Claude | Harness::Codex | Harness::Pi => {}
            }
            brief_arg = Some(args.len());
            args.push("{brief}".to_owned());
            brief_path = Some(path.clone());
        }
    }
    Ok(LaunchCommand {
        program: intent
            .program
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| h.binary().to_owned()),
        args,
        env,
        env_remove,
        env_files,
        cwd: intent.cwd.clone(),
        brief_arg,
        brief_path,
        confinement,
        copilot_model_list_unavailable,
    })
}

/// The command that starts Copilot's SDK server for `intent`'s session, the
/// server [`copilot_model_list`] reads: the program, directory and
/// environment the session's own command gets, with
/// [`COPILOT_SERVER_WORDS`] in place of its words, and no brief or
/// confinement wrapper, since the server runs no prompt. A hosted
/// launch runs its [`LaunchCommand::shell_line`] on the lane's host. Refuses
/// what the build refuses.
pub fn copilot_server(intent: &LaunchIntent) -> Result<LaunchCommand> {
    let mut native = intent.clone();
    native.context_tier = ContextTier::Native;
    let mut server = build(&native)?;
    server.args = COPILOT_SERVER_WORDS.map(str::to_owned).to_vec();
    server.brief_arg = None;
    server.brief_path = None;
    server.confinement = None;
    Ok(server)
}

/// The tier a local Copilot launch of `intent` starts on, decided by
/// [`build_local`] before its build. Copilot's own model list is read from
/// [`copilot_server`], so the read runs the program the session runs under
/// the environment it gets: each name the command clears set empty, which
/// Copilot CLI 1.0.116 reads as unset,
/// then each name it sets. A local launch therefore reads the list of the
/// account its session signs in as on this machine; a hosted launch's tier
/// comes from its host's list, which orch's `hosted_copilot_tier` reads over
/// ssh. The tier is [`ContextTier::of_copilot_list`]; a launch on another
/// harness or naming no model takes [`ContextTier::Native`] with no read.
/// Refuses what the build refuses.
fn copilot_context_tier(intent: &LaunchIntent) -> Result<ContextTier> {
    let model = match (intent.harness, intent.model.as_deref()) {
        (Harness::Copilot, Some(model)) if !model.is_empty() => model,
        (Harness::Copilot | Harness::Claude | Harness::Codex | Harness::Pi, _) => {
            return Ok(ContextTier::Native);
        }
    };
    let command = copilot_server(intent)?;
    let env: Vec<(&str, &OsStr)> = command
        .env_remove
        .iter()
        .map(|name| (name.as_str(), OsStr::new("")))
        .chain(
            command
                .env
                .iter()
                .map(|(name, value)| (name.as_str(), OsStr::new(value))),
        )
        .collect();
    Ok(ContextTier::of_copilot_list(
        copilot_model_list(
            Harness::Copilot.binary(),
            Path::new(&command.program),
            &command.args.iter().map(String::as_str).collect::<Vec<_>>(),
            &env,
        ),
        model,
    ))
}

/// Whether a launch of `harness` under `permission` with the caller's
/// `words` runs at full bypass. The caller's own words may already carry a
/// permission word, in any supported spelling (a same-harness succession
/// keeps the caller's argv as given): a narrower grant the caller chose
/// keeps its prompts, and under `bypass` with no word the builder adds the
/// harness's own.
pub fn full_bypass(harness: Harness, permission: Permission, words: &[String]) -> bool {
    match (permission, harness.permission_word_in(words)) {
        (Permission::Native, _) => false,
        (Permission::Bypass, None | Some((_, PermissionMeaning::FullBypass))) => true,
        (Permission::Bypass, Some((_, PermissionMeaning::Narrower))) => false,
    }
}

/// The compaction settings a Codex argv carries, in the JSON the hook's
/// reader parses (`{"harness":"codex","settings":{key: value}}`, keys
/// sorted), or empty where it carries none. A setting is a `-c`, `--config`
/// or attached `-c<key>=<value>` word, read up to a bare `--`; the value is
/// trimmed and loses one layer of double quotes.
fn codex_compaction_overrides(args: &[String]) -> String {
    let mut settings: BTreeMap<String, String> = BTreeMap::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let assignment = match word.as_str() {
            "--" => break,
            "-c" | "--config" => match words.next() {
                Some(next) => next.as_str(),
                None => break,
            },
            w => match w.strip_prefix("--config=").or_else(|| w.strip_prefix("-c")) {
                Some(rest) if !rest.is_empty() => rest,
                _ => continue,
            },
        };
        let Some((key, value)) = assignment.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !CODEX_COMPACTION_KEYS.contains(&key) {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        settings.insert(key.to_owned(), value.to_owned());
    }
    if settings.is_empty() {
        return String::new();
    }
    serde_json::json!({"harness": "codex", "settings": settings}).to_string()
}

pub fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ',')
        })
    {
        return word.to_owned();
    }
    let mut out = String::from("'");
    for c in word.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// One `NAME=VALUE` word for `env`. A value opening with `$HOME/` names a
/// path under the pane's own home, which that shell expands: the one place
/// the builder names a directory of the person rather than of the harness.
fn env_word(name: &str, value: &str) -> String {
    match value.strip_prefix("$HOME/") {
        Some(rest) => format!("{}=\"$HOME\"/{}", shell_quote(name), shell_quote(rest)),
        None => shell_quote(&format!("{name}={value}")),
    }
}

/// `NAME=VALUE && [ -n "$NAME" ] && export NAME && `, for a secret whose
/// `VALUE` is a command substitution. A plain assignment exits with its
/// substitution's status, where `export NAME="$(...)"` exits 0 whatever the
/// command did: a read that fails or prints nothing stops the line, never
/// starting the harness on an empty token with every other credential
/// cleared.
fn checked_export(name: &str, value: &str) -> String {
    format!("{name}={value} && [ -n \"${name}\" ] && export {name} && ")
}

pub const COPILOT_TOKEN_UNREAD: &str = "copilot-token-unread";
pub(crate) const BWRAP_OPTIONS_INVALID: &str = "bwrap-options-invalid";
pub const HARNESS_BINARY_UNAVAILABLE_IN_VIEW: &str = "harness-binary-unavailable-in-view";

/// A candidate refusal lets the local lane try the next PATH entry. Failure
/// to enter or read the view leaves the entire preflight unconfirmed.
#[allow(
    clippy::disallowed_methods,
    reason = "check the selected program inside the same Bubblewrap view as setup"
)]
pub fn check_confined_program(
    command: &LaunchCommand,
    program: &Path,
    pane_path: Option<&str>,
) -> Result<Option<PathBuf>> {
    if !matches!(command.confinement, Some(Confinement::Confined { .. })) {
        return Ok(None);
    }
    let unavailable = |detail: &str| {
        Error::refused(
            HARNESS_BINARY_UNAVAILABLE_IN_VIEW,
            &[
                ("program", &program.display().to_string()),
                ("detail", detail),
                ("setting", crate::settings::HARNESS_BINARIES_KEY),
            ],
        )
    };
    // The shell follows exactly the links visible in this view. Opening the
    // regular file also proves that an executable-only inode is not accepted.
    const CHECK: &str = r#"unavailable() { printf 'agent-runtime: unavailable-in-view %s\n' "$1"; exit 77; }
check_file() {
    [ -f "$1" ] && [ -r "$1" ] && [ -x "$1" ] && ( : < "$1" ) ||
        unavailable "$1"
}
path=$2
if [ "$1" = search ]; then
    case $path in
        */*) ;;
        *) path=$(command -v -- "$2") || unavailable "$2" ;;
    esac
fi
check_file "$path"
case $1 in
    search) printf '%s' "$path" ;;
    read) command -p head -c "$3" -- "$path" ;;
    range) command -p dd if="$path" iflag=skip_bytes,count_bytes skip="$3" count="$4" status=none ;;
esac"#;
    let mut published = false;
    let mut observe = |mode: &str,
                       path: &Path,
                       offset: u64,
                       length: usize,
                       lookup: Option<&str>|
     -> Result<Vec<u8>> {
        let path = path
            .to_str()
            .ok_or_else(|| unavailable("program path is not UTF-8"))?;
        let args = ["-c", CHECK, "agent-runtime-program-check", mode, path];
        let mut args: Vec<_> = args.into_iter().map(str::to_owned).collect();
        if mode == "range" {
            args.push(offset.to_string());
        }
        args.push(length.to_string());
        let start = command.prepare_setup("/bin/sh".into(), args)?;
        if !published {
            start.publish_inputs()?;
            published = true;
        }
        let environment = lookup.map(|value| [("PATH", OsStr::new(value))]);
        let out = crate::host::run_tagged_in(
            "launch",
            "program-check",
            Path::new("/bin/sh"),
            "check confined program",
            &["-c", &start.line],
            crate::host::Place {
                cwd: None,
                env: environment.as_ref().map_or(&[], |env| env.as_slice()),
            },
            Duration::from_secs(30),
        )?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        if out.status.code() == Some(77)
            && let Some(detail) =
                crate::host::stdout_text(&out).strip_prefix("agent-runtime: unavailable-in-view ")
        {
            return Err(unavailable(detail.trim_end_matches('\n')));
        }
        let stderr = crate::host::stderr_text(&out);
        let detail = stderr.lines().rev().find(|line| !line.trim().is_empty());
        Err(Error::refused(
            "confinement-failed",
            &[
                ("program", &program.display().to_string()),
                (
                    "detail",
                    detail.unwrap_or("program check exited before reporting a result"),
                ),
            ],
        ))
    };
    let mut files = Vec::new();
    let mut path = command.cwd.join(program);
    let mut search: Option<String> = None;
    // Linux's binfmt recursion bound limits how many interpreter scripts can
    // be opened while resolving one exec. The kernel uses a 256-byte header.
    for _ in 0..5 {
        if files.contains(&path) {
            return Err(unavailable(&format!(
                "interpreter cycle at {}",
                path.display()
            )));
        }
        let prefix = observe("read", &path, 0, 4096, None)?;
        files.push(path.clone());
        if prefix.starts_with(b"\x7fELF") {
            let invalid = || unavailable(&format!("invalid ELF header at {}", path.display()));
            if let Some(loader) = elf_interpreter(&prefix, |offset, length| {
                observe("range", &path, offset, length, None)
            })?
            .ok_or_else(invalid)?
            {
                observe("check", &loader, 0, 0, None)?;
            }
            let Some(search) = search else {
                return Ok(None);
            };
            let interpreter = Path::new(&search);
            let found = match observe("search", interpreter, 0, 0, pane_path) {
                Err(error)
                    if pane_path.is_some() && error.key() == HARNESS_BINARY_UNAVAILABLE_IN_VIEW =>
                {
                    observe("search", interpreter, 0, 0, None)?
                }
                result => result?,
            };
            if search.contains('/') {
                return Ok(None);
            }
            let found = String::from_utf8(found)
                .map_err(|_| unavailable("interpreter path is not UTF-8"))?;
            return Ok(command.cwd.join(found).parent().map(Path::to_path_buf));
        }
        let prefix = &prefix[..prefix.len().min(256)];
        let script = prefix.strip_prefix(b"#!").ok_or_else(|| {
            unavailable(&format!(
                "unsupported executable format at {}",
                path.display()
            ))
        })?;
        let end = script.iter().position(|byte| *byte == b'\n' || *byte == 0);
        let line = std::str::from_utf8(&script[..end.unwrap_or(script.len())])
            .map_err(|_| unavailable(&format!("non-UTF-8 interpreter at {}", path.display())))?
            .trim_start_matches([' ', '\t']);
        let end_of_name = line.find([' ', '\t']);
        let name = &line[..end_of_name.unwrap_or(line.len())];
        if name.is_empty() || (end.is_none() && end_of_name.is_none() && prefix.len() == 256) {
            return Err(unavailable(&format!(
                "invalid interpreter at {}",
                path.display()
            )));
        }
        path = command.cwd.join(name);
        if matches!(name, "/usr/bin/env" | "/bin/env") {
            let argument = &line[name.len()..].trim_matches([' ', '\t']);
            let word = argument
                .strip_prefix("-S ")
                .or_else(|| argument.strip_prefix("-S\t"))
                .map(|rest| rest.split_ascii_whitespace().next().unwrap_or_default())
                .unwrap_or(argument);
            // Validate the program whose name is literal in the supported
            // env forms. Assignments, shell expansion and quoting cannot
            // identify an interpreter by a literal PATH lookup.
            if word.is_empty()
                || word.starts_with('-')
                || word.contains(['=', ' ', '\t', '\r', '\\', '\'', '"', '$'])
            {
                return Err(unavailable(&format!(
                    "unsupported env interpreter in {}",
                    files.last().unwrap().display()
                )));
            }
            search = Some(word.to_owned());
        }
    }
    Err(unavailable(&format!(
        "interpreter chain too long at {}",
        path.display()
    )))
}

fn elf_interpreter(
    header: &[u8],
    mut read_range: impl FnMut(u64, usize) -> Result<Vec<u8>>,
) -> Result<Option<Option<PathBuf>>> {
    let Some((little, offset, count, size, file_offset, file_size, width)) =
        elf_program_table(header)
    else {
        return Ok(None);
    };
    let mut read = |offset: u64, length: u64| -> Result<Vec<u8>> {
        let length = length as usize; // callers use the ELF bounds below
        if let Ok(start) = usize::try_from(offset)
            && let Some(end) = start.checked_add(length)
            && let Some(bytes) = header.get(start..end)
        {
            return Ok(bytes.to_vec());
        }
        read_range(offset, length)
    };
    let rows = read(offset, count * size)?;
    if rows.len() != (count * size) as usize {
        return Ok(None);
    }
    for row in rows.chunks_exact(size as usize) {
        if elf_number(little, row, 0, 4) != Some(3) {
            // PT_INTERP
            continue;
        }
        let len = elf_number(little, row, file_size, width).unwrap();
        if !(2..=4096).contains(&len) {
            return Ok(None);
        }
        let offset = elf_number(little, row, file_offset, width).unwrap();
        let name = read(offset, len)?;
        if name.len() != len as usize {
            return Ok(None);
        }
        return Ok(name
            .strip_suffix(&[0])
            .and_then(|name| std::str::from_utf8(name).ok())
            .filter(|name| !name.is_empty() && !name.contains('\0'))
            .map(|name| Some(PathBuf::from(name))));
    }
    Ok(Some(None))
}

fn elf_program_table(header: &[u8]) -> Option<(bool, u64, u64, u64, usize, usize, usize)> {
    // ELF's class controls the offsets and widths of e_phoff, e_phentsize,
    // e_phnum and of PT_INTERP's p_offset and p_filesz. See <elf.h>.
    let little = match *header.get(5)? {
        1 => true,
        2 => false,
        _ => return None,
    };
    let (offset, entry, count, size, file_offset, file_size, width): (_, _, _, u64, _, _, _) =
        match *header.get(4)? {
            1 => (28, 42, 44, 32, 4, 16, 4),
            2 => (32, 54, 56, 56, 8, 32, 8),
            _ => return None,
        };
    if elf_number(little, header, entry, 2)? != size {
        return None;
    }
    let count = elf_number(little, header, count, 2)?;
    // Linux rejects program header tables larger than 64 KiB.
    if count == 0 || count * size > 65536 {
        return None;
    }
    let offset = elf_number(little, header, offset, width)?;
    Some((little, offset, count, size, file_offset, file_size, width))
}

fn elf_number(little: bool, bytes: &[u8], offset: usize, width: usize) -> Option<u64> {
    let part = bytes.get(offset..offset + width)?;
    let mut wide = [0; 8];
    if little {
        wide[..width].copy_from_slice(part);
        Some(u64::from_le_bytes(wide))
    } else {
        wide[8 - width..].copy_from_slice(part);
        Some(u64::from_be_bytes(wide))
    }
}

#[derive(Default)]
struct Startup<'a> {
    register: &'a str,
    token_unread: &'a str,
    options_invalid: &'a str,
}

/// Publish the inputs only after the caller owns the launch or its setup.
pub struct TmuxStart<'a> {
    pub line: String,
    grants: Option<&'a crate::confine::Wrapper>,
    options: Option<Vec<u8>>,
}

impl TmuxStart<'_> {
    pub fn publish_inputs(&self) -> Result<()> {
        let Some(wrapper) = self.grants else {
            return Ok(());
        };
        let grants = format!("{}\n", wrapper.text);
        let permissions = match std::fs::symlink_metadata(&wrapper.file) {
            Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(Error::io("inspect launch grants", &wrapper.file, error)),
        };
        let permissions = publish_input(&wrapper.file, grants.as_bytes(), permissions)?;
        if let Some(words) = &self.options {
            publish_input(
                &wrapper.file.with_added_extension("bwrap-args"),
                words,
                Some(permissions),
            )?;
        }
        Ok(())
    }
}

fn publish_input(
    path: &Path,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<std::fs::Permissions> {
    let staged = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(|error| Error::io("create launch input", &staged, error))?;
    let saved = (|| {
        if let Some(permissions) = permissions {
            output.set_permissions(permissions)?;
        }
        output.write_all(bytes)?;
        let p = output.metadata()?.permissions();
        std::fs::rename(&staged, path)?;
        Ok(p)
    })();
    saved.map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        Error::io("save launch input", path, error)
    })
}

fn checksum(bytes: &[u8]) -> String {
    let mut checksum = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(checksum, "{byte:02x}").expect("writing to a string does not fail");
    }
    checksum
}

fn checksum_command() -> Result<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cwd = std::env::current_dir().map_err(|e| Error::io("read working directory", ".", e))?;
    for (program, options) in [("sha256sum", ""), ("shasum", " -a 256")] {
        for dir in std::env::split_paths(&path) {
            let candidate = cwd.join(dir).join(program);
            if std::fs::metadata(&candidate).is_ok_and(|meta| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    meta.is_file() && meta.permissions().mode() & 0o111 != 0
                }
                #[cfg(not(unix))]
                meta.is_file()
            }) && let Some(name) = candidate
                .to_str()
                .filter(|name| !name.contains(['\r', '\n']))
            {
                return Ok(format!("{}{options}", shell_quote(name)));
            }
        }
    }
    Err(Error::refused("launch-checksum-unavailable", &[]))
}

impl LaunchCommand {
    /// Keep the checked env interpreter first without losing paths that the
    /// pane's login shell adds after tmux creates it.
    pub fn use_interpreter_directory(&mut self, dir: PathBuf) {
        if let Some(Confinement::Confined { wrapper }) = &mut self.confinement {
            wrapper
                .env
                .push(("PATH".to_owned(), Word::Plain(dir.display().to_string())));
        }
    }

    /// The launch preparation runs as argv inside the host's first-start
    /// guard. Herdr supplies the local terminal id only after spawning it.
    /// Keep the same grant, secret-file and brief handling as the tmux line.
    pub(crate) fn prepare_herdr(&self, core_id: &str) -> Result<TmuxStart<'_>> {
        let terminal = crate::host::HERDR_TERMINAL_VAR;
        let core_id = shell_quote(core_id);
        let mut script = format!(
            "export {terminal}={core_id}/\"${{HC_TERMINAL_ID:?}}\" && unset CLAUDE_CODE_CHILD_SESSION || exit 1\n"
        );
        if let Some(Confinement::Confined { wrapper }) = &self.confinement {
            script.push_str(&wrapper.herdr_socket_directory_check());
            script.push_str(&format!(
                " || {{ herdr_launch_receipt socket-directory-unsafe || exit 1; exit {}; }}\n",
                crate::host::HERDR_SOCKET_REFUSAL_EXIT
            ));
        }
        let mut start = self.prepare_start(
            Some(terminal),
            Some(Startup {
                register: "herdr_launch_receipt opened",
                token_unread: &format!("herdr_launch_receipt {COPILOT_TOKEN_UNREAD}; exit 1"),
                options_invalid: &format!("herdr_launch_receipt {BWRAP_OPTIONS_INVALID}; exit 1"),
            }),
        )?;
        script.push_str(&start.line);
        start.line = script;
        Ok(start)
    }

    /// The one-line shell form a pane runs: `cd DIR && exec env -u ...
    /// NAME=VALUE ... PROGRAM ARGS`, with the brief read from its file at
    /// run time. The shell is replaced, so the pane lives exactly as long
    /// as the harness: a pane gone is a harness exited, which is the one
    /// positive reading of an exit a launcher can take from the host.
    /// A confined command writes its grants file first, exports the
    /// wrapper's variables with the shell's own `export`, which starts no
    /// process, and runs the wrapper as the program, the harness its
    /// command: the wrapper's process holds the pane, the harness below it.
    /// A launch variable of a name the wrapper sets is left out, so the
    /// wrapper's value stands. The Copilot token is read and checked at
    /// execution. The shell exports it only after preparing the brief and
    /// writing any startup receipt, so these commands cannot inherit it.
    pub fn shell_line(&self) -> String {
        self.shell_line_for(None, Some(Startup::default()), false)
    }

    /// Keep the protected tmux line below terminal input limits by passing
    /// its static Bubblewrap options through a descriptor Bubblewrap closes.
    pub fn prepare_tmux(&self) -> Result<TmuxStart<'_>> {
        self.prepare_start(None, Some(Startup::default()))
    }

    fn prepare_start(
        &self,
        terminal_var: Option<&str>,
        startup: Option<Startup<'_>>,
    ) -> Result<TmuxStart<'_>> {
        let Some(Confinement::Confined { wrapper: original }) = &self.confinement else {
            return Ok(TmuxStart {
                line: self.shell_line_for(terminal_var, startup, true),
                grants: None,
                options: None,
            });
        };
        let checksum_command = checksum_command()?;
        let grants_path = shell_quote(&original.file.display().to_string());
        let grants_bytes = format!("{}\n", original.text);
        let grants_checksum = checksum(grants_bytes.as_bytes());
        let grants_check = format!(
            "[ -f {grants_path} ] && [ \"$({checksum_command} <{grants_path})\" = '{grants_checksum}  -' ]"
        );
        let options_invalid = startup
            .as_ref()
            .map_or("", |startup| startup.options_invalid);
        let diagnostic = format!("echo 'agent-runtime: {BWRAP_OPTIONS_INVALID}' >&2");
        let options_invalid = if options_invalid.is_empty() {
            diagnostic
        } else {
            format!("{diagnostic}; {options_invalid}")
        };
        // Some command producers supply a wrapper other than Bubblewrap.
        // Its grants still travel by file, and its own argv is left intact.
        if original.words.is_empty() {
            return Ok(TmuxStart {
                line: format!(
                    "{{ if {grants_check}; then {}; else {options_invalid}; false; fi; }}",
                    self.shell_line_for(terminal_var, startup, true),
                ),
                grants: Some(original),
                options: None,
            });
        }
        let mut launch = self.clone();
        let Some(Confinement::Confined { wrapper }) = &mut launch.confinement else {
            unreachable!("cloned confined launch");
        };
        let start = if wrapper.program == crate::confine::WRAPPER {
            0
        } else {
            wrapper
                .words
                .iter()
                .position(|word| matches!(word, Word::Plain(word) if word == "--"))
                .expect("shared SQLite options end with --")
                + 1
        };
        let end = wrapper
            .words
            .iter()
            .position(|word| matches!(word, Word::Display(_)))
            .map_or(wrapper.words.len() - 1, |index| index - 1);
        let mut words = Vec::new();
        for word in &wrapper.words[start..end] {
            let Word::Plain(word) = word else {
                unreachable!("static Bubblewrap options")
            };
            words.extend_from_slice(word.as_bytes());
            words.push(0);
        }
        wrapper.words.splice(
            start..end,
            [Word::Plain("--args".into()), Word::Plain("3".into())],
        );
        let path = shell_quote(
            &wrapper
                .file
                .with_added_extension("bwrap-args")
                .display()
                .to_string(),
        );
        let checksum = checksum(&words);
        // Hash the descriptor that Bubblewrap will read, even if the pathname changes.
        // Redirect a tested group so a failed open gets the same refusal as a failed hash.
        Ok(TmuxStart {
            line: format!(
                "{{ agent_runtime_bwrap_ok=0; if {grants_check} && [ -f {path} ] && {{ if [ \"$({checksum_command} </proc/self/fd/3)\" = '{checksum}  -' ]; then agent_runtime_bwrap_ok=1; {}; else false; fi; }} 3<{path}; then :; elif [ \"$agent_runtime_bwrap_ok\" = 0 ]; then {options_invalid}; false; else false; fi; }}",
                launch.shell_line_for(terminal_var, startup, true),
            ),
            grants: Some(original),
            options: Some(words),
        })
    }

    pub(crate) fn prepare_receipt(
        &self,
        token_unread: &str,
        options_invalid: &str,
    ) -> Result<TmuxStart<'_>> {
        self.prepare_start(
            None,
            Some(Startup {
                token_unread,
                options_invalid,
                ..Startup::default()
            }),
        )
    }

    /// Setup and the wrapper trial share the confinement grants. They
    /// must never read or inherit the Copilot seat's token.
    pub fn prepare_setup(&self, program: String, args: Vec<String>) -> Result<TmuxStart<'_>> {
        let setup = Self {
            program,
            args,
            brief_arg: None,
            brief_path: None,
            ..self.clone()
        };
        let TmuxStart { line, options, .. } = setup.prepare_start(None, None)?;
        // The replacement program changes neither the grants nor Bubblewrap's words.
        let grants = match &self.confinement {
            Some(Confinement::Confined { wrapper }) => Some(wrapper),
            Some(Confinement::Unconfined { .. }) | None => None,
        };
        Ok(TmuxStart {
            line,
            grants,
            options,
        })
    }

    fn shell_line_for(
        &self,
        terminal_var: Option<&str>,
        startup: Option<Startup<'_>>,
        grants_written: bool,
    ) -> String {
        let mut line = String::new();
        let wrapper = match &self.confinement {
            Some(Confinement::Confined { wrapper }) => Some(wrapper),
            Some(Confinement::Unconfined { .. }) | None => None,
        };
        let copilot_token = wrapper.and_then(|wrapper| {
            wrapper
                .env
                .iter()
                .find(|(_, value)| matches!(value, Word::CopilotToken(_)))
        });
        let register = startup
            .as_ref()
            .map(|startup| startup.register)
            .unwrap_or("");
        if copilot_token.is_none() && !register.is_empty() {
            line.push_str(&format!("{register} && "));
        }
        if let Some((name, _)) = copilot_token {
            // Assignment would retain an inherited variable's export flag.
            line.push_str(&format!("unset {name} && "));
        }
        line.push_str("cd ");
        line.push_str(&shell_quote(&self.cwd.display().to_string()));
        line.push_str(" && ");
        if let Some(wrapper) = wrapper {
            if !grants_written {
                line.push_str(&format!(
                    "printf '%s\\n' {} > {} && ",
                    shell_quote(&wrapper.text),
                    shell_quote(&wrapper.file.display().to_string())
                ));
            }
            let mut exported = wrapper
                .env
                .iter()
                .filter(|(_, value)| !matches!(value, Word::CopilotToken(_)))
                .peekable();
            if exported.peek().is_some() {
                line.push_str("export");
                for (name, value) in exported {
                    line.push_str(&format!(" {name}={}", value.shell()));
                    if name == "PATH" {
                        line.push_str("\"${PATH:+:$PATH}\"");
                    }
                }
                line.push_str(" && ");
            }
        }
        for (name, file) in &self.env_files {
            line.push_str(&checked_export(
                name,
                &format!("\"$(cat {})\"", shell_quote(&file.display().to_string())),
            ));
        }
        let git_config = |name: &str| {
            wrapper.is_some()
                && (name == "GIT_CONFIG_COUNT"
                    || name
                        .strip_prefix("GIT_CONFIG_KEY_")
                        .or_else(|| name.strip_prefix("GIT_CONFIG_VALUE_"))
                        .is_some_and(|index| {
                            !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
                        }))
        };
        if wrapper.is_some() {
            // Append to the effective pane environment, including pairs set by the launch.
            for name in self.env_remove.iter().filter(|name| git_config(name)) {
                if !self.env_files.contains_key(name) {
                    line.push_str(&format!("unset {} && ", shell_quote(name)));
                }
            }
            for (name, value) in self.env.iter().filter(|(name, _)| git_config(name)) {
                if !self.env_files.contains_key(name) {
                    line.push_str(&format!("export {} && ", env_word(name, value)));
                }
            }
            line.push_str(concat!(
                "{ agent_runtime_git_count=${GIT_CONFIG_COUNT:-0}; ",
                "case \"$agent_runtime_git_count\" in *[!0-9]*) echo 'invalid GIT_CONFIG_COUNT' >&2; exit 1;; esac; ",
                "while [ \"${agent_runtime_git_count#0}\" != \"$agent_runtime_git_count\" ]; do agent_runtime_git_count=${agent_runtime_git_count#0}; done; ",
                "agent_runtime_git_count=${agent_runtime_git_count:-0}; ",
                "{ [ \"${#agent_runtime_git_count}\" -le 10 ] && [ \"$agent_runtime_git_count\" -le 2147483645 ]; } || ",
                "{ echo 'invalid GIT_CONFIG_COUNT' >&2; exit 1; }; ",
                "export \"GIT_CONFIG_KEY_$agent_runtime_git_count=commit.gpgsign\" \"GIT_CONFIG_VALUE_$agent_runtime_git_count=false\" && ",
                "agent_runtime_git_count=$((agent_runtime_git_count + 1)) && ",
                "export \"GIT_CONFIG_KEY_$agent_runtime_git_count=tag.gpgsign\" \"GIT_CONFIG_VALUE_$agent_runtime_git_count=false\" ",
                "\"GIT_CONFIG_COUNT=$((agent_runtime_git_count + 1))\" && unset agent_runtime_git_count; } && ",
            ));
        }
        let read_brief = self
            .brief_path
            .as_ref()
            .map(|path| format!("\"$(cat {})\"", shell_quote(&path.display().to_string())));
        let mut brief = read_brief.as_deref().unwrap_or("\"\"");
        if let (Some((name, value)), Some(startup)) = (copilot_token, startup) {
            if self.brief_arg.is_some() {
                line.push_str(&format!("copilot_launch_brief={brief} && "));
                brief = "\"$copilot_launch_brief\"";
            }
            let read = format!("{name}={} && [ -n \"${name}\" ]", value.shell());
            if startup.token_unread.is_empty() {
                line.push_str(&format!("{read} && "));
            } else {
                line.push_str(&format!(
                    "{{ {read} || {{ {}; }}; }} && ",
                    startup.token_unread
                ));
            }
            if !register.is_empty() {
                line.push_str(&format!("{register} && "));
            }
            line.push_str(&format!("export {name} && "));
        }
        let set = |name: &str| {
            terminal_var == Some(name)
                || (terminal_var.is_some() && name == "CLAUDE_CODE_CHILD_SESSION")
                || wrapper.is_some_and(|w| w.env.iter().any(|(n, _)| n == name))
                || self.env_files.contains_key(name)
                || git_config(name)
        };
        let env_remove: Vec<&String> = self.env_remove.iter().filter(|n| !set(n)).collect();
        let env: Vec<(&String, &String)> = self.env.iter().filter(|(n, _)| !set(n)).collect();
        if !env_remove.is_empty() || !env.is_empty() {
            line.push_str("exec env");
            for name in env_remove {
                line.push_str(" -u ");
                line.push_str(&shell_quote(name));
            }
            for (name, value) in env {
                line.push(' ');
                line.push_str(&env_word(name, value));
            }
            line.push(' ');
        } else {
            line.push_str("exec ");
        }
        if let Some(wrapper) = wrapper {
            line.push_str(&shell_quote(&wrapper.program));
            for (index, word) in wrapper.words.iter().enumerate() {
                if terminal_var.is_some() && index + 1 == wrapper.words.len() {
                    // The mask follows every grant that could expose the directory.
                    line.push_str(crate::confine::Wrapper::HERDR_SOCKET_MASK);
                }
                line.push(' ');
                line.push_str(&word.shell());
            }
            line.push(' ');
        }
        line.push_str(&shell_quote(&self.program));
        for (index, arg) in self.args.iter().enumerate() {
            line.push(' ');
            if Some(index) == self.brief_arg {
                line.push_str(brief);
            } else {
                line.push_str(&shell_quote(arg));
            }
        }
        if copilot_token.is_some() && !register.is_empty() {
            // A different preparation failure still leaves Herdr a receipt
            // by which to settle its terminal.
            line.push_str(&format!(" || {{ {register}; exit 1; }}"));
        }
        line
    }

    /// Whether this command needs the brief file to stand when it runs.
    pub fn reads_brief(&self, path: &Path) -> bool {
        self.brief_path.as_deref() == Some(path)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    #[test]
    fn the_confined_shell_appends_git_config_to_launch_and_pane_pairs() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = LaunchCommand {
            program: "/usr/bin/env".into(),
            args: Vec::new(),
            env: BTreeMap::from([
                ("GIT_CONFIG_KEY_1".into(), "fixture.launch".into()),
                ("GIT_CONFIG_VALUE_1".into(), "launch-value".into()),
            ]),
            env_remove: Vec::new(),
            env_files: Default::default(),
            cwd: dir.path().to_path_buf(),
            brief_arg: None,
            brief_path: None,
            confinement: Some(Confinement::Confined {
                wrapper: crate::confine::Wrapper {
                    program: "/usr/bin/env".into(),
                    env: Vec::new(),
                    words: Vec::new(),
                    file: dir.path().join("grants.json"),
                    text: "{}".into(),
                },
            }),
            copilot_model_list_unavailable: None,
        };
        let show = |line: String| {
            let output = Command::new("/bin/sh")
                .args(["-c", &line])
                .env_clear()
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "fixture.pane")
                .env("GIT_CONFIG_VALUE_0", "pane-value")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        let protected = show(command.shell_line());
        for pair in [
            "GIT_CONFIG_COUNT=4",
            "GIT_CONFIG_KEY_0=fixture.pane",
            "GIT_CONFIG_VALUE_0=pane-value",
            "GIT_CONFIG_KEY_1=fixture.launch",
            "GIT_CONFIG_VALUE_1=launch-value",
            "GIT_CONFIG_KEY_2=commit.gpgsign",
            "GIT_CONFIG_VALUE_2=false",
            "GIT_CONFIG_KEY_3=tag.gpgsign",
            "GIT_CONFIG_VALUE_3=false",
        ] {
            assert!(protected.lines().any(|line| line == pair), "{protected}");
        }
        command.confinement = None;
        let bare = show(command.shell_line());
        assert!(bare.lines().any(|line| line == "GIT_CONFIG_COUNT=2"));
        assert!(!bare.contains("gpgsign"), "{bare}");
    }

    fn intent(h: Harness) -> LaunchIntent {
        LaunchIntent {
            harness: h,
            home: Some(PathBuf::from("/home/x/.1claude")),
            account: None,
            cwd: PathBuf::from("/work/tree"),
            model: Some("opus".into()),
            effort: Some("high".into()),
            agent: None,
            repo: None,
            permission: Permission::Bypass,
            question_tool: QuestionTool::Off,
            compaction: Compaction::Native,
            brief: Brief::File {
                path: PathBuf::from("/work/tree/tmp/brief.md"),
            },
            resume: None,
            session_id: None,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            compaction_env: None,
            extra_args: Vec::new(),
            program: None,
            grants: None,
            claude_sign_in: None,
            context_tier: ContextTier::Native,
        }
    }

    /// An intent on `h` under its own home, no brief.
    fn bare(h: Harness) -> LaunchIntent {
        let mut i = intent(h);
        i.home = Some(PathBuf::from(format!("/home/x/.1{h}")));
        i.brief = Brief::None;
        i
    }

    #[test]
    fn only_copilot_controller_launch_excludes_task_complete() {
        let mut intent = bare(Harness::Copilot);
        intent.agent = Some("rust".to_owned());
        let lane = build(&intent).unwrap().args;

        intent.agent = Some(CONTROLLER_AGENT.to_owned());
        let mut controller = build(&intent).unwrap().args;
        let exclusion = controller
            .windows(2)
            .position(|words| words == ["--excluded-tools", "task_complete"])
            .expect("the Copilot controller excludes task_complete");
        drop(controller.drain(exclusion..exclusion + 2));

        assert!(!lane.iter().any(|word| word == "--excluded-tools"));
        assert_eq!(controller, lane);
        for harness in [Harness::Claude, Harness::Codex, Harness::Pi] {
            let mut controller = bare(harness);
            controller.agent = Some(CONTROLLER_AGENT.to_owned());
            let words = build(&controller).unwrap().args;
            assert!(
                !words.iter().any(|word| word == "--excluded-tools"),
                "{harness}"
            );
        }
    }

    #[test]
    fn only_claude_lane_and_controller_launches_carry_the_claude_launch_switches() {
        for harness in [
            Harness::Claude,
            Harness::Codex,
            Harness::Copilot,
            Harness::Pi,
        ] {
            for agent in [Some("runtime"), Some(CONTROLLER_AGENT)] {
                let mut launch = bare(harness);
                launch.agent = agent.map(str::to_owned);
                let command = build(&launch).unwrap();
                for (name, value) in [
                    ("CLAUDE_CODE_RETRY_WATCHDOG", "1"),
                    ("CLAUDE_CODE_RETRY_WATCHDOG_MAX_USAGE_LIMIT_WAIT_MS", "1000"),
                    ("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1"),
                ] {
                    assert_eq!(
                        command.env.get(name).map(String::as_str),
                        (harness == Harness::Claude).then_some(value),
                        "{harness} {agent:?} {name}"
                    );
                }
            }
        }
    }

    /// The environment a child of the rendered line sees: the line is run
    /// by `sh` in `dir` with a recorder as the harness, every scrubbed name,
    /// both declared launch names, every name the intent removes, every
    /// Claude credential a named account's launch clears, a Copilot token
    /// and `HOME` set on the child shell; the recorder prints its
    /// environment one `NAME=VALUE` a line.
    fn child_env(dir: &Path, i: LaunchIntent) -> BTreeMap<String, String> {
        let (line, out) = run_line(dir, i);
        assert!(
            out.status.success(),
            "{line}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
            .collect()
    }

    /// The credentials Claude Code ranks above a stored `/login`, and the
    /// endpoint it would send one to, named here apart from the builder's
    /// list so a name the builder stops clearing stays planted and is seen.
    const CLAUDE_CREDENTIALS: [&str; 13] = [
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "CLAUDE_CODE_USE_ANTHROPIC_AWS",
        "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
        "CLAUDE_CODE_USE_MANTLE",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_PROFILE",
        "ANTHROPIC_FEDERATION_RULE_ID",
        "ANTHROPIC_ORGANIZATION_ID",
        "ANTHROPIC_BASE_URL",
    ];

    /// The rendered line of `i` and the output of `sh` running it, under
    /// the environment [`child_env`] describes.
    fn run_line(dir: &Path, mut i: LaunchIntent) -> (String, std::process::Output) {
        let recorder = dir.join("show-env");
        crate::host::write_executable(&recorder, "#!/bin/sh\nexec env\n");
        i.cwd = dir.to_path_buf();
        i.program = Some(recorder);
        let line = build(&i).unwrap().shell_line();
        let mut sh = Command::new("sh");
        sh.args(["-c", &line])
            .env_clear()
            .env("HOME", dir)
            .env("COPILOT_GITHUB_TOKEN", "fixture-copilot-token")
            .env("GH_TOKEN", "fixture-gh-token")
            .env("GITHUB_TOKEN", "fixture-github-token");
        for name in LAUNCH_SCRUB
            .iter()
            .chain(&DESKTOP_DISPLAY)
            .copied()
            .chain([LAUNCH_MODEL_VAR, LAUNCH_AGENT_VAR, LAUNCH_EFFORT_VAR])
            .chain(CLAUDE_CREDENTIALS)
            .chain(i.env_remove.iter().map(String::as_str))
        {
            sh.env(name, "parent");
        }
        let out = sh.output().unwrap();
        (line, out)
    }

    /// A variable read from a file reaches the harness's environment with
    /// the file's text, over an inherited value and a removal naming it,
    /// and never any process's argv or the line: `env`, first on `PATH`,
    /// records the words it was given before it runs the harness.
    #[test]
    fn a_variable_read_from_a_file_reaches_the_harness_environment_and_no_argv() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let token = dir.join("token");
        fs::write(&token, "planted-token\n").unwrap();
        let bin = dir.join("bin");
        fs::create_dir(&bin).unwrap();
        let words = dir.join("env.words");
        crate::host::write_executable(
            &bin.join("env"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec /usr/bin/env \"$@\"\n",
                words.display()
            ),
        );
        let seen = dir.join("harness.env");
        let harness = dir.join("harness");
        crate::host::write_executable(
            &harness,
            format!("#!/bin/sh\n/usr/bin/env > '{}'\n", seen.display()),
        );
        let mut i = bare(Harness::Claude);
        i.cwd = dir.to_path_buf();
        i.program = Some(harness.clone());
        i.env_remove = vec!["CLAUDE_CODE_OAUTH_TOKEN".into()];
        let mut cmd = build(&i).unwrap();
        cmd.env_files
            .insert("CLAUDE_CODE_OAUTH_TOKEN".into(), token.clone());
        let line = cmd.shell_line();
        assert!(!line.contains("planted-token"), "{line}");
        let out = Command::new("sh")
            .args(["-c", &line])
            .env_clear()
            .env("HOME", dir)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("CLAUDE_CODE_OAUTH_TOKEN", "inherited")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{line}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let words = fs::read_to_string(&words).unwrap();
        assert!(
            words.lines().any(|w| w == harness.display().to_string()),
            "the line ran through the recording env: {words}"
        );
        assert!(!words.contains("planted-token"), "{words}");
        let seen = fs::read_to_string(&seen).unwrap();
        assert!(
            seen.lines()
                .any(|l| l == "CLAUDE_CODE_OAUTH_TOKEN=planted-token"),
            "{seen}"
        );
    }

    /// The fixed session id goes before the brief, so a harness that reads
    /// its last word as the opening instruction still does; a harness with
    /// no such word refuses the intent before anything runs.
    #[test]
    fn a_fixed_session_id_precedes_the_brief_and_is_refused_where_unspelled() {
        for h in [Harness::Claude, Harness::Copilot] {
            let mut i = intent(h);
            i.session_id = Some("0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c".into());
            let cmd = build(&i).unwrap();
            let at = cmd.args.iter().position(|a| a == "--session-id").unwrap();
            assert_eq!(cmd.args[at + 1], "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c");
            assert_eq!(cmd.args.last().unwrap(), "{brief}");
            // Copilot's brief is the word after its `-i`.
            let brief = cmd.brief_arg.unwrap();
            let opening = if h == Harness::Copilot {
                brief - 1
            } else {
                brief
            };
            assert!(at + 1 < opening, "{h}");
        }
        for h in [Harness::Codex, Harness::Pi] {
            let mut i = intent(h);
            i.home = None;
            i.session_id = Some("0f6e".into());
            assert!(
                matches!(
                    build(&i),
                    Err(Error::Unsupported {
                        operation: "session-id",
                        ..
                    })
                ),
                "{h}"
            );
        }
    }

    #[test]
    fn every_harness_s_bypass_launch_carries_its_permission_word_and_settings() {
        type Row<'a> = (Harness, Option<&'a str>, &'a [&'a str], &'a [&'a str]);
        let rows: [Row; 4] = [
            (
                Harness::Claude,
                Some("--dangerously-skip-permissions"),
                &[],
                &["--disallowedTools=AskUserQuestion,EnterPlanMode"],
            ),
            (
                Harness::Codex,
                Some("--dangerously-bypass-approvals-and-sandbox"),
                &[
                    "-c",
                    "tui.animations=false",
                    "-c",
                    "check_for_update_on_startup=false",
                    "-c",
                    "features.daemon_auto_start=false",
                    "-c",
                    "notice.hide_rate_limit_model_nudge=true",
                    "--dangerously-bypass-hook-trust",
                ],
                &["-c", "features.default_mode_request_user_input=false"],
            ),
            (
                Harness::Copilot,
                Some("--allow-all"),
                &[
                    "--autopilot",
                    "--max-autopilot-continues",
                    "3",
                    "--no-auto-update",
                    "--stream=off",
                ],
                &["--no-ask-user"],
            ),
            (
                Harness::Pi,
                None,
                &["--approve"],
                &["--exclude-tools", "question"],
            ),
        ];
        for (h, word, settings, question) in rows {
            let cmd = build(&bare(h)).unwrap();
            let args = cmd.args;
            match word {
                Some(word) => assert_eq!(
                    args.iter().filter(|a| *a == word).count(),
                    1,
                    "{h}: the bypass word once: {args:?}"
                ),
                None => assert!(
                    h.permission_word_in(&args).is_none(),
                    "{h}: no permission word: {args:?}"
                ),
            }
            assert_eq!(&args[..settings.len()], settings, "{h}: the settings lead");
            assert!(
                args.windows(question.len()).any(|w| w == question),
                "{h}: the question-tool words: {args:?}"
            );
            assert_eq!(
                cmd.env.get("PI_SKIP_VERSION_CHECK").map(String::as_str),
                (h == Harness::Pi).then_some("1"),
                "{h}: only Pi reads the startup version-check setting"
            );
            if h == Harness::Copilot {
                assert!(
                    args.iter().all(|word| !word.starts_with("--screen-reader")),
                    "Copilot's screen-reader flag can prompt: {args:?}"
                );
            }
        }
    }

    #[test]
    fn claude_launch_combines_display_and_compaction_settings_in_one_overlay() {
        for (compaction, expected_env) in [
            (
                Compaction::Native,
                serde_json::json!({"DISABLE_AUTOUPDATER": "1"}),
            ),
            (
                Compaction::Off,
                serde_json::json!({"DISABLE_AUTOUPDATER": "1", "DISABLE_AUTO_COMPACT": "1"}),
            ),
        ] {
            let mut intent = bare(Harness::Claude);
            intent.compaction = compaction;
            let command = build(&intent).unwrap();
            let mut settings = command
                .args
                .iter()
                .filter(|arg| arg.starts_with("--settings"));
            let overlay = settings
                .next()
                .unwrap()
                .strip_prefix("--settings=")
                .unwrap();
            assert!(settings.next().is_none(), "{:?}", command.args);
            let observed: serde_json::Value = serde_json::from_str(overlay).unwrap();
            assert_eq!(
                observed,
                serde_json::json!({
                    "env": expected_env,
                    "prefersReducedMotion": true,
                    "spinnerTipsEnabled": false,
                }),
                "{compaction:?}"
            );
        }
    }

    /// A local Copilot launch's tier is decided from Copilot's own model list
    /// and spelled by the builder: the long tier only for a model priced the
    /// same at both tiers. The stand-in is the CLI's SDK server: it answers
    /// only its server form under the launch's home, reads one framed
    /// `models.list` request, refuses it where its input has already ended,
    /// as the real server does, and sends an event before the answer
    /// carrying the request's id, then waits for its input to end. The
    /// prices are Copilot CLI 1.0.116's own for these two models. A CLI
    /// that gives no answer, or answers with an error, leaves the tier to
    /// Copilot's own setting, and the command names why the list was not
    /// read.
    #[test]
    fn a_copilot_launch_takes_the_long_tier_only_for_a_model_its_list_prices_alike_at_both() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".1copilot");
        let list = dir.path().join("list.json");
        fs::write(
            &list,
            serde_json::json!({"models": [
                {"id": "claude-opus-5.5", "billing": {"tokenPrices": {
                    "inputPrice": 400, "outputPrice": 2000, "cacheReadPrice": 20,
                    "cacheWritePrice": 500, "cacheWrite1hPrice": 800,
                    "longContext": {
                        "inputPrice": 400, "outputPrice": 2000, "cacheReadPrice": 20,
                        "cacheWritePrice": 500, "cacheWrite1hPrice": 800}}}},
                {"id": "gpt-6.2-sol", "billing": {"tokenPrices": {
                    "inputPrice": 200, "outputPrice": 1000, "cacheReadPrice": 10,
                    "cacheWritePrice": 250,
                    "longContext": {
                        "inputPrice": 400, "outputPrice": 1500, "cacheReadPrice": 20,
                        "cacheWritePrice": 500}}}},
            ]})
            .to_string(),
        )
        .unwrap();
        // The SDK server's form: the answer to request `$id` is `reply`.
        let stand_in = |name: &str, reply: &str| {
            let path = dir.path().join(name);
            crate::host::write_executable(
                &path,
                format!(
                    r#"#!/bin/bash
[ "$*" = "--headless --stdio --no-auto-update" ] || exit 2
[ "$COPILOT_HOME" = '{home}' ] || exit 3
IFS= read -r head
IFS= read -r blank
length=${{head#Content-Length: }}
body=$(head -c "${{length%?}}")
case $body in *'"method":"models.list"'*) ;; *) exit 4 ;; esac
read -r -t 0 && exit 5
id=$(printf '%s' "$body" | sed 's/.*"id":\([0-9]*\).*/\1/')
frame() {{ printf 'Content-Length: %s\r\n\r\n%s' "${{#1}}" "$1"; }}
frame '{{"jsonrpc":"2.0","method":"session.event","params":{{}}}}'
frame "{{\"jsonrpc\":\"2.0\",\"id\":$id,{reply}}}"
cat > /dev/null
"#,
                    home = home.display(),
                ),
            );
            path
        };
        let server = stand_in(
            "copilot",
            &format!(r#"\"result\":$(cat '{}')"#, list.display()),
        );
        let erring = stand_in(
            "erring",
            r#"\"error\":{\"code\":-32000,\"message\":\"not signed in\"}"#,
        );
        let silent = dir.path().join("silent");
        crate::host::write_executable(&silent, "#!/bin/sh\nexit 1\n");
        #[derive(Debug, PartialEq)]
        enum Want {
            Long,
            Native,
            Unread,
        }
        let rows = [
            ("claude-opus-5.5", &server, Want::Long),
            ("gpt-6.2-sol", &server, Want::Native),
            ("claude-opus-5.5", &silent, Want::Unread),
            ("claude-opus-5.5", &erring, Want::Unread),
        ];
        for (model, program, want) in rows {
            let mut i = bare(Harness::Copilot);
            i.home = Some(home.clone());
            i.program = Some(program.clone());
            i.model = Some(model.to_owned());
            let command = build_local(&mut i).unwrap();
            let got = match &i.context_tier {
                ContextTier::Long => Want::Long,
                ContextTier::Native => Want::Native,
                ContextTier::Unread(_) => Want::Unread,
            };
            assert_eq!(got, want, "{model} through {}", program.display());
            assert_eq!(
                command.args.windows(2).any(|w| w == COPILOT_LONG_TIER),
                want == Want::Long,
                "{model}: {:?}",
                command.args
            );
            assert!(
                command.args.iter().filter(|a| *a == "--context").count() <= 1,
                "{:?}",
                command.args
            );
            let cause = match &i.context_tier {
                ContextTier::Unread(cause) => Some(cause.clone()),
                ContextTier::Long | ContextTier::Native => None,
            };
            assert!(cause.as_ref().is_none_or(|c| !c.is_empty()), "{model}");
            assert_eq!(command.copilot_model_list_unavailable, cause, "{model}");
        }
        // A launch naming no model, or on another harness, reads no list.
        let mut unnamed = bare(Harness::Copilot);
        unnamed.program = Some(silent.clone());
        unnamed.model = None;
        assert_eq!(copilot_context_tier(&unnamed).unwrap(), ContextTier::Native);
        let mut claude = bare(Harness::Claude);
        claude.program = Some(silent.clone());
        assert_eq!(copilot_context_tier(&claude).unwrap(), ContextTier::Native);
    }

    /// The provider gives the switches no effect outside bypassPermissions
    /// mode, so they follow the full bypass and not the posture word alone.
    #[test]
    fn claude_s_prompt_switches_ride_a_full_bypass_launch_alone() {
        let rows: [(&str, Permission, &[&str], bool, bool); 5] = [
            ("bypass", Permission::Bypass, &[], false, true),
            (
                "bypass alias",
                Permission::Bypass,
                &["--permission-mode=bypassPermissions"],
                false,
                true,
            ),
            ("resumed bypass", Permission::Bypass, &[], true, true),
            (
                "narrower grant",
                Permission::Bypass,
                &["--permission-mode=dontAsk"],
                false,
                false,
            ),
            ("native", Permission::Native, &[], false, false),
        ];
        for (name, permission, words, resumed, switched) in rows {
            let mut i = intent(Harness::Claude);
            i.permission = permission;
            i.extra_args = words.iter().map(|w| (*w).to_owned()).collect();
            if resumed {
                i.resume = Some(Resume {
                    session_id: "0f6e".into(),
                    session_file: None,
                });
            }
            let cmd = build(&i).unwrap();
            for switch in CLAUDE_BYPASS_ENV {
                assert_eq!(
                    cmd.env.get(switch).map(String::as_str),
                    switched.then_some("1"),
                    "{name}: {switch}"
                );
            }
            if resumed {
                let at = cmd.args.iter().position(|a| a == "--resume").unwrap();
                assert_eq!(cmd.args[at + 1], "0f6e");
                assert_eq!(cmd.args.last().unwrap(), "{brief}", "{name}");
            }
        }
        for h in [Harness::Codex, Harness::Copilot, Harness::Pi] {
            let cmd = build(&bare(h)).unwrap();
            assert!(
                CLAUDE_BYPASS_ENV.iter().all(|s| !cmd.env.contains_key(*s)),
                "{h}: no Claude switch"
            );
        }
    }

    /// The line is run with every scrubbed name, and every name the opener
    /// clears, set on the child shell: a tmux window takes the server's
    /// environment, so the builder's map proves nothing and the child's own
    /// environment is the reading. A name the opener both clears and sets
    /// reaches the child as the opener's value, never the inherited one.
    #[test]
    fn every_launch_clears_the_launching_session_s_identity() {
        let dir = tempfile::tempdir().unwrap();
        for h in Harness::ALL {
            let mut i = bare(h);
            i.home = Some(dir.path().join(format!(".1{h}")));
            i.model = Some("pi-claude/claude-fable-5-1".into());
            i.effort = None;
            i.env_remove = vec!["OPENER_DECLARED".into(), "OPENER_CLEARED".into()];
            i.env
                .insert("OPENER_DECLARED".into(), "the opener's".into());
            let env = child_env(dir.path(), i);
            for name in LAUNCH_SCRUB.iter().chain(&DESKTOP_DISPLAY) {
                let left = env.get(*name);
                assert!(left.is_none(), "{h}: {name} reached the child as {left:?}");
            }
            assert_eq!(
                env.get("OPENER_DECLARED").map(String::as_str),
                Some("the opener's"),
                "{h}"
            );
            assert!(!env.contains_key("OPENER_CLEARED"), "{h}");
        }
    }

    /// A launch on a named Claude account, Claude's own or a Pi
    /// `pi-claude/` seat, signs in as that account alone: every inherited
    /// credential that would outrank its sign-in and the endpoint that would
    /// receive it are cleared, and a declared token file's text is the token
    /// the child holds. A launch naming no Claude account clears none. A
    /// token file gone or emptied once the launch was built starts no
    /// harness. The sign-in is off the intent's JSON: a round trip carries
    /// none.
    #[test]
    fn a_named_claude_accounts_launch_signs_in_as_that_account_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("account.token");
        fs::write(&file, "file-token\n").unwrap();
        let pi_claude = "pi-claude/claude-fable-5-1";
        let token = Some(ClaudeSignIn::TokenFile(file.clone()));
        let stored = Some(ClaudeSignIn::StoredLogin);
        // The case, the harness and model, and the sign-in.
        let rows = [
            (
                "a Claude home by stored login",
                Harness::Claude,
                "opus",
                stored.clone(),
            ),
            (
                "a Claude home by token file",
                Harness::Claude,
                "opus",
                token.clone(),
            ),
            ("a Pi seat by stored login", Harness::Pi, pi_claude, stored),
            ("a Pi seat by token file", Harness::Pi, pi_claude, token),
            (
                "an accountless Claude launch",
                Harness::Claude,
                "opus",
                None,
            ),
        ];
        let launch = |h: Harness, model: &str, sign_in: Option<ClaudeSignIn>| {
            let mut i = bare(h);
            i.home = Some(dir.path().join(format!(".1{h}")));
            i.model = Some(model.into());
            i.effort = None;
            i.claude_sign_in = sign_in;
            i
        };
        for (case, h, model, sign_in) in rows {
            let env = child_env(dir.path(), launch(h, model, sign_in.clone()));
            for name in CLAUDE_CREDENTIALS {
                let expected = match (&sign_in, name) {
                    (None, _) => Some("parent"),
                    (Some(ClaudeSignIn::TokenFile(_)), "CLAUDE_CODE_OAUTH_TOKEN") => {
                        Some("file-token")
                    }
                    (Some(_), _) => None,
                };
                assert_eq!(
                    env.get(name).map(String::as_str),
                    expected,
                    "{case}: {name}"
                );
            }
        }
        for (case, text) in [("gone", None), ("emptied", Some("\n"))] {
            let late = dir.path().join(format!("{case}.token"));
            if let Some(text) = text {
                fs::write(&late, text).unwrap();
            }
            let sign_in = Some(ClaudeSignIn::TokenFile(late));
            let (line, out) = run_line(dir.path(), launch(Harness::Claude, "opus", sign_in));
            assert!(!out.status.success(), "{case}: {line}");
            assert!(out.stdout.is_empty(), "{case}: the harness ran: {line}");
        }
        let mut i = bare(Harness::Claude);
        i.claude_sign_in = Some(ClaudeSignIn::TokenFile(file));
        let back: LaunchIntent = serde_json::from_str(&serde_json::to_string(&i).unwrap()).unwrap();
        assert_eq!(back.claude_sign_in, None);
    }

    /// A controller acts on the owner's desktop: its child reads the display
    /// names its window holds, where a lane's child on the same window reads
    /// none. The identity scrub holds for both.
    #[test]
    fn a_controller_keeps_the_display_its_window_holds_and_a_lane_finds_none() {
        let dir = tempfile::tempdir().unwrap();
        for h in Harness::ALL {
            for (agent, display) in [(CONTROLLER_AGENT, Some("parent")), ("KEN-7", None)] {
                let mut i = bare(h);
                i.home = Some(dir.path().join(format!(".1{h}")));
                i.agent = Some(agent.into());
                let env = child_env(dir.path(), i);
                for name in DESKTOP_DISPLAY {
                    assert_eq!(
                        env.get(name).map(String::as_str),
                        display,
                        "{h} {agent}: {name}"
                    );
                }
                for name in LAUNCH_SCRUB {
                    assert!(!env.contains_key(name), "{h} {agent}: {name}");
                }
            }
        }
    }

    /// The child of every harness reads the model, effort and name its launch
    /// pinned under the declared names, and none where the launch pins none:
    /// the opener's own values never reach it.
    #[test]
    fn a_launch_declares_its_values_and_clears_its_opener_s() {
        let dir = tempfile::tempdir().unwrap();
        for h in Harness::ALL {
            let mut i = bare(h);
            i.home = Some(dir.path().join(format!(".1{h}")));
            i.model = Some("gpt-6.1-sol".into());
            i.agent = Some("KEN-7".into());
            i.effort = Some("high".into());
            let env = child_env(dir.path(), i.clone());
            let declared = |env: &BTreeMap<String, String>| {
                [LAUNCH_MODEL_VAR, LAUNCH_AGENT_VAR, LAUNCH_EFFORT_VAR].map(|n| env.get(n).cloned())
            };
            assert_eq!(
                declared(&env),
                [
                    Some("gpt-6.1-sol".into()),
                    Some("KEN-7".into()),
                    Some("high".into())
                ],
                "{h}"
            );
            i.model = None;
            i.agent = None;
            i.effort = None;
            i.env.insert(LAUNCH_EFFORT_VAR.into(), "opener".into());
            assert_eq!(
                declared(&child_env(dir.path(), i.clone())),
                [None, None, None],
                "{h}"
            );
            if h == Harness::Pi {
                i.model = Some("github-copilot/claude-opus-5.5:high".into());
                assert_eq!(
                    declared(&child_env(dir.path(), i))[2].as_deref(),
                    Some("high")
                );
            }
        }
    }

    /// The skills tree is read after the pane's shell expanded the line,
    /// under the HOME the row gives the child, since the builder never sees
    /// a HOME.
    #[test]
    fn copilot_s_environment_names_the_shared_skills_tree_clears_the_token_and_grants_trust_on_a_full_bypass_alone()
     {
        let dir = tempfile::tempdir().unwrap();
        let rows: [(&str, Permission, &[&str], &str); 4] = [
            ("allow-all", Permission::Bypass, &[], "true"),
            ("yolo", Permission::Bypass, &["--yolo"], "true"),
            ("tools only", Permission::Bypass, &["--allow-all-tools"], ""),
            ("native", Permission::Native, &[], ""),
        ];
        for (name, permission, words, allow) in rows {
            let mut i = bare(Harness::Copilot);
            i.home = Some(dir.path().join(".1copilot"));
            i.permission = permission;
            i.extra_args = words.iter().map(|w| (*w).to_owned()).collect();
            let cmd = build(&i).unwrap();
            assert_eq!(
                cmd.env.get("COPILOT_ALLOW_ALL").map(String::as_str),
                Some(allow),
                "{name}"
            );
            let env = child_env(dir.path(), i);
            assert_eq!(
                env.get("COPILOT_SKILLS_DIRS").map(String::as_str),
                Some(dir.path().join(".agents/skills").to_str().unwrap()),
                "{name}: the tree under the child's HOME"
            );
            assert_eq!(
                env.get("COPILOT_ALLOW_ALL").map(String::as_str),
                Some(allow),
                "{name}"
            );
            assert!(!env.contains_key("COPILOT_GITHUB_TOKEN"), "{name}");
            assert_eq!(
                env.get("GH_TOKEN").map(String::as_str),
                Some("fixture-gh-token"),
                "{name}"
            );
            assert_eq!(
                env.get("GITHUB_TOKEN").map(String::as_str),
                Some("fixture-github-token"),
                "{name}"
            );
        }
    }

    /// The JSON is pinned as the hook's reader parses it, keys sorted, the
    /// caller's own `-c` spellings included, under the variable the opener
    /// names. Without that variable, the fixture exports its home, model
    /// and effort declarations alone.
    #[test]
    fn a_codex_launch_hands_its_compaction_overrides_to_the_hook_s_reader() {
        const NAMED: &str = "OPENER_COMPACTION";
        let named = |h: Harness| {
            let mut i = bare(h);
            i.compaction_env = Some(NAMED.to_owned());
            i
        };
        let mut off = named(Harness::Codex);
        off.compaction = Compaction::Off;
        assert_eq!(
            build(&off).unwrap().env.get(NAMED).unwrap(),
            r#"{"harness":"codex","settings":{"model_auto_compact_token_limit":"9223372036854775807","model_auto_compact_token_limit_scope":"body_after_prefix","model_post_turn_compact_threshold_percent":"0"}}"#
        );
        let mut own = named(Harness::Codex);
        own.extra_args = vec![
            "--config=model_post_turn_compact_threshold_percent= 5 ".into(),
            "-cmodel_auto_compact_token_limit=\"300000\"".into(),
            "--".into(),
            "-c".into(),
            "model_auto_compact_token_limit_scope=body_after_prefix".into(),
        ];
        assert_eq!(
            build(&own).unwrap().env.get(NAMED).unwrap(),
            r#"{"harness":"codex","settings":{"model_auto_compact_token_limit":"300000","model_post_turn_compact_threshold_percent":"5"}}"#
        );
        assert_eq!(
            build(&named(Harness::Codex))
                .unwrap()
                .env
                .get(NAMED)
                .unwrap(),
            ""
        );
        let mut unnamed = bare(Harness::Codex);
        unnamed.compaction = Compaction::Off;
        assert_eq!(
            build(&unnamed).unwrap().env.keys().collect::<Vec<_>>(),
            [LAUNCH_EFFORT_VAR, LAUNCH_MODEL_VAR, "CODEX_HOME"],
            "the home and the declared model and effort alone"
        );
        for h in [Harness::Claude, Harness::Copilot, Harness::Pi] {
            let mut i = named(h);
            i.compaction = Compaction::Native;
            assert!(!build(&i).unwrap().env.contains_key(NAMED), "{h}");
        }
    }

    /// A confined line hands the wrapper the lane's token, and every other
    /// variable the wrapper sets, in the wrapper's environment, which bwrap
    /// passes to the harness: no word of the wrapper's command line holds
    /// the token, since every local user reads a process's words through
    /// `/proc`. A launch variable of a name the wrapper sets does not
    /// displace the wrapper's value. A stub wrapper records both.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_confined_line_hands_the_wrapper_its_token_in_its_environment_never_its_words() {
        const TOKEN: &str = "ghs_tokenargv_fixture";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        crate::host::write_executable(
            &bin.join(crate::confine::WRAPPER),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{root}/argv'\nenv > '{root}/env'\n",
                root = root.display()
            ),
        );
        let token = root.join("gh-token");
        fs::write(&token, TOKEN).unwrap();
        let file = root.join("grants.json");
        let mut i = bare(Harness::Pi);
        i.cwd = root.to_path_buf();
        i.program = Some(root.join("harness"));
        i.env.insert("TMPDIR".to_owned(), "/host".to_owned());
        i.grants = Some(Grants {
            readable: Vec::new(),
            writable: vec![root.to_path_buf()],
            seats: Vec::new(),
            seat_mounts: Vec::new(),
            shared_sqlite: None,
            read_only: Vec::new(),
            runtime_dir: None,
            sockets: Vec::new(),
            desktop: false,
            kvm: false,
            gh_token: Some(token),
            copilot_token: None,
            unconfined: None,
            file: file.clone(),
        });
        let line = build(&i).unwrap().shell_line();
        let out = Command::new("sh")
            .args(["-c", &line])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let argv = fs::read_to_string(root.join("argv")).unwrap();
        assert!(!argv.contains(TOKEN), "the token is on the wrapper's words");
        let env: BTreeMap<String, String> = fs::read_to_string(root.join("env"))
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
            .collect();
        let grants = file.display().to_string();
        for (name, value) in [
            ("GH_TOKEN", TOKEN),
            ("AGENT_RUNTIME_CONFINED", "1"),
            ("AGENT_RUNTIME_GRANTS", &grants),
            ("TMPDIR", "/tmp"),
            ("CLAUDE_CODE_TMPDIR", "/tmp"),
            ("CLAUDE_TMPDIR", "/tmp"),
            ("BUN_TMPDIR", "/tmp"),
            ("SQLITE_TMPDIR", "/tmp"),
        ] {
            assert_eq!(env.get(name).map(String::as_str), Some(value), "{name}");
        }
    }

    /// A recorder prints its argv, so the brief is read as the harness
    /// would receive it, after the pane's shell and the command
    /// substitution.
    #[test]
    fn the_brief_path_is_quoted_once_whatever_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let brief_dir = dir.path().join("my tree (2)");
        fs::create_dir(&brief_dir).unwrap();
        let brief = brief_dir.join("it's $x.md");
        fs::write(&brief, "line one 'quoted' $HOME `x`\nline two\n").unwrap();
        let recorder = dir.path().join("record-args");
        crate::host::write_executable(&recorder, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
        let mut i = intent(Harness::Codex);
        i.home = Some(dir.path().join(".1codex"));
        i.cwd = dir.path().to_path_buf();
        i.brief = Brief::File {
            path: brief.clone(),
        };
        i.program = Some(recorder);
        let cmd = build(&i).unwrap();
        let line = cmd.shell_line();
        assert!(
            line.ends_with(&format!(
                "\"$(cat {})\"",
                shell_quote(&brief.display().to_string())
            )),
            "{line}"
        );
        let out = Command::new("sh")
            .args(["-c", &line])
            .env_clear()
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let words = String::from_utf8(out.stdout).unwrap();
        assert!(
            words.ends_with("--dangerously-bypass-approvals-and-sandbox\n-c\nfeatures.default_mode_request_user_input=false\nline one 'quoted' $HOME `x`\nline two\n"),
            "{words}"
        );
    }

    /// Copilot's `--resume` takes an optional value, so its brief must ride
    /// `-i` and never follow the id as a bare word.
    #[test]
    fn the_resume_forms_continue_each_harness_s_own_session_with_the_brief_after() {
        let rows: [(Harness, &[&str]); 4] = [
            (Harness::Claude, &["--resume", "0f6e", "{brief}"]),
            (Harness::Codex, &["resume", "0f6e", "{brief}"]),
            (Harness::Copilot, &["--resume=0f6e", "-i", "{brief}"]),
            (
                Harness::Pi,
                &["--session", "/home/x/.1pi/sessions/s.jsonl", "{brief}"],
            ),
        ];
        for (h, tail) in rows {
            let mut i = intent(h);
            i.home = Some(PathBuf::from(format!("/home/x/.1{h}")));
            i.resume = Some(Resume {
                session_id: "0f6e".into(),
                session_file: (h == Harness::Pi)
                    .then(|| PathBuf::from("/home/x/.1pi/sessions/s.jsonl")),
            });
            let args = build(&i).unwrap().args;
            assert_eq!(&args[args.len() - tail.len()..], tail, "{h}: {args:?}");
        }
        let fresh = build(&intent(Harness::Copilot)).unwrap();
        let brief = fresh.brief_arg.unwrap();
        assert_eq!(fresh.args[brief - 1], "-i");
        let mut pi = intent(Harness::Pi);
        pi.resume = Some(Resume {
            session_id: "0f6e".into(),
            session_file: None,
        });
        assert!(matches!(
            build(&pi),
            Err(Error::Refused {
                key: "resume-file-missing",
                ..
            })
        ));
    }

    /// Under the bypass posture the canonical bypass word is added only
    /// where no full-bypass spelling already stands, so an alias the caller
    /// gave (`--yolo`, `--permission-mode=bypassPermissions`) is never
    /// doubled; a caller word that is not a full bypass still gets no word.
    #[test]
    fn a_bypass_launch_adds_no_second_word_under_an_alias() {
        let bypass = |h: Harness, words: &[&str]| {
            let mut i = intent(h);
            i.home = Some(PathBuf::from("/home/x/.1home"));
            i.brief = Brief::None;
            i.extra_args = words.iter().map(|w| (*w).to_owned()).collect();
            build(&i).unwrap().args
        };
        // Copilot `--yolo` keeps its own word and gains no `--allow-all`.
        let copilot = bypass(Harness::Copilot, &["--yolo"]);
        assert!(copilot.contains(&"--yolo".to_owned()));
        assert!(!copilot.contains(&"--allow-all".to_owned()));
        // Claude's alias spelling is not doubled by the canonical word.
        let claude = bypass(Harness::Claude, &["--permission-mode=bypassPermissions"]);
        assert_eq!(
            claude
                .iter()
                .filter(|a| a.starts_with("--permission-mode")
                    || *a == "--dangerously-skip-permissions")
                .count(),
            1
        );
        assert!(!claude.contains(&"--dangerously-skip-permissions".to_owned()));
        // A narrower permission word the caller chose stands alone: no word
        // is added beside it.
        let dont_ask = bypass(Harness::Claude, &["--permission-mode=dontAsk"]);
        assert!(!dont_ask.contains(&"--dangerously-skip-permissions".to_owned()));
        assert!(dont_ask.contains(&"--permission-mode=dontAsk".to_owned()));
    }

    /// A configured executable replaces the name on `PATH` and nothing
    /// else about the command; a relative one is refused before any run.
    #[test]
    fn a_configured_program_path_runs_in_place_of_the_name() {
        let mut i = intent(Harness::Claude);
        i.program = Some(PathBuf::from("/opt/claude/bin/claude"));
        let cmd = build(&i).unwrap();
        assert_eq!(cmd.program, "/opt/claude/bin/claude");
        assert!(cmd.shell_line().contains(" /opt/claude/bin/claude "));
        i.program = Some(PathBuf::from("bin/claude"));
        assert!(matches!(
            build(&i),
            Err(Error::Refused {
                key: "program-relative",
                ..
            })
        ));
    }

    /// The account routing is the builder's: a Pi launch on a `pi-claude/`
    /// model carries Pi's root in `PI_CODING_AGENT_DIR` and the chosen
    /// Claude seat in `CLAUDE_CONFIG_DIR`; a Pi launch on the Copilot pool
    /// routes the account through Pi's own variable; a Claude account is
    /// its home; and two directories for one variable refuse.
    #[test]
    fn the_account_is_routed_through_the_provider_s_variable() {
        let mut i = intent(Harness::Pi);
        i.home = Some(PathBuf::from("/home/x/pi-home"));
        i.account = Some(PathBuf::from("/home/x/.2claude"));
        i.model = Some("pi-claude/claude-fable-5-1".into());
        i.effort = None;
        let cmd = build(&i).unwrap();
        assert_eq!(
            cmd.env.get("PI_CODING_AGENT_DIR").unwrap(),
            "/home/x/pi-home"
        );
        assert_eq!(
            cmd.env.get("CLAUDE_CONFIG_DIR").unwrap(),
            "/home/x/.2claude"
        );
        assert!(cmd.args.contains(&"--model".to_owned()));
        assert!(cmd.args.contains(&"pi-claude/claude-fable-5-1".to_owned()));
        let mut pool = intent(Harness::Pi);
        pool.home = None;
        pool.account = Some(PathBuf::from("/home/x/.1pi"));
        pool.model = Some("github-copilot/claude-opus-5.5".into());
        let cmd = build(&pool).unwrap();
        assert_eq!(cmd.env.get("PI_CODING_AGENT_DIR").unwrap(), "/home/x/.1pi");
        assert!(!cmd.env.contains_key("CLAUDE_CONFIG_DIR"));
        let mut same = intent(Harness::Claude);
        same.account = Some(PathBuf::from("/home/x/.1claude"));
        let cmd = build(&same).unwrap();
        assert_eq!(
            cmd.env.get("CLAUDE_CONFIG_DIR").unwrap(),
            "/home/x/.1claude"
        );
        let mut conflict = intent(Harness::Claude);
        conflict.account = Some(PathBuf::from("/home/x/.2claude"));
        assert!(matches!(
            build(&conflict),
            Err(Error::Refused {
                key: "account-home-conflict",
                ..
            })
        ));
        let mut relative = intent(Harness::Claude);
        relative.home = None;
        relative.account = Some(PathBuf::from(".2claude"));
        assert!(matches!(
            build(&relative),
            Err(Error::Refused {
                key: "account-relative",
                ..
            })
        ));
    }

    #[test]
    fn compaction_off_refuses_where_the_harness_has_no_word() {
        let mut i = intent(Harness::Pi);
        i.compaction = Compaction::Off;
        i.home = Some(PathBuf::from("/home/x/.1pi"));
        assert!(matches!(build(&i), Err(Error::Unsupported { .. })));
        let mut c = intent(Harness::Codex);
        c.compaction = Compaction::Off;
        c.home = Some(PathBuf::from("/home/x/.1codex"));
        let cmd = build(&c).unwrap();
        assert!(
            cmd.args
                .iter()
                .any(|a| a.starts_with("model_auto_compact_token_limit="))
        );
    }

    #[test]
    fn a_relative_home_or_brief_is_refused_before_anything_runs() {
        let mut i = intent(Harness::Claude);
        i.home = Some(PathBuf::from(".1claude"));
        assert!(matches!(
            build(&i),
            Err(Error::Refused {
                key: "home-relative",
                ..
            })
        ));
        let mut i = intent(Harness::Claude);
        i.brief = Brief::File {
            path: PathBuf::from("tmp/brief.md"),
        };
        assert!(matches!(
            build(&i),
            Err(Error::Refused {
                key: "brief-relative",
                ..
            })
        ));
    }
}
