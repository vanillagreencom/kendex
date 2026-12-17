//! The four first-class harnesses and what each spells natively: its
//! executable, the environment variable that selects its home, the process
//! name its session runs under, and the launch words it takes for a model,
//! an effort level, a permission posture, its question tool and its own
//! compaction. The words are the installed spellings orch measured; a row
//! that has no word for a setting says so with `None`, and a caller that
//! needs the setting refuses rather than guessing.

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::host;

pub const PI_APPROVE_WORD: &str = "--approve";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    Claude,
    Codex,
    Copilot,
    Pi,
}

/// What a permission spelling selects: the harness's full bypass, which
/// transfers to another harness as its bypass posture, or a narrower grant
/// that stays with the words as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMeaning {
    FullBypass,
    Narrower,
}

/// What a confined session may write under its harness's home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeWrites {
    /// The home is bound read-only, and these folders under it writable:
    /// where the session keeps its transcripts, state and logs.
    Folders(&'static [&'static str]),
    /// The harness cannot start in a read-only home, so the home is bound
    /// writable, and these entries it loads code from stay read-only where
    /// they stand: a bind over an absent one would make it in the home. An
    /// entry is a path under the home; one below its top level needs its
    /// folder bound in place too, since the kernel moves no mount point and
    /// a folder that is none can be renamed away from its read-only entry.
    Whole(&'static [&'static str]),
}

impl Harness {
    pub const ALL: [Harness; 4] = [
        Harness::Claude,
        Harness::Codex,
        Harness::Copilot,
        Harness::Pi,
    ];

    pub fn parse(word: &str) -> Option<Harness> {
        match word {
            "claude" => Some(Harness::Claude),
            "codex" => Some(Harness::Codex),
            "copilot" => Some(Harness::Copilot),
            "pi" => Some(Harness::Pi),
            _ => None,
        }
    }

    /// `word` as a harness, or `harness-unknown` naming the word and the
    /// four this runtime launches: a caller's word for any other harness is
    /// refused by its own name, never read as one of these.
    pub fn named(word: &str) -> Result<Harness> {
        Harness::parse(word).ok_or_else(|| {
            let supported = Harness::ALL.map(Harness::name).join(",");
            Error::refused(
                "harness-unknown",
                &[("harness", word), ("supported", &supported)],
            )
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Copilot => "copilot",
            Harness::Pi => "pi",
        }
    }

    /// The executable on PATH.
    pub fn binary(self) -> &'static str {
        self.name()
    }

    /// The environment variable that selects the account home the harness
    /// reads and writes its own state under.
    pub fn home_var(self) -> &'static str {
        match self {
            Harness::Claude => "CLAUDE_CONFIG_DIR",
            Harness::Codex => "CODEX_HOME",
            Harness::Copilot => "COPILOT_HOME",
            Harness::Pi => "PI_CODING_AGENT_DIR",
        }
    }

    /// The home entries the grant planner must account for. Claude's list
    /// identifies directories the seat view keeps local or shares for
    /// transcript readback. Other harnesses use their existing home grants.
    pub fn home_writes(self) -> HomeWrites {
        match self {
            Harness::Claude => HomeWrites::Folders(&[
                crate::session::CLAUDE_PROJECTS,
                "sessions",
                "shell-snapshots",
                "session-env",
                "file-history",
                "plans",
                "tasks",
                "todos",
                "paste-cache",
                "telemetry",
            ]),
            Harness::Copilot => HomeWrites::Folders(&[crate::session::COPILOT_SESSION_STATE]),
            // Codex opens its state databases at the home's top level as it
            // starts, and refuses to start where it cannot. It only reads
            // its hook registration and scripts and its instructions. It
            // writes its command rules only when a person answers an
            // approval prompt with a save option, appending to
            // `rules/default.rules`; a rule saved there allows or blocks
            // commands and hosts in the operator's next session, so the
            // folder stays read-only. Codex warns on the refused save and
            // the session goes on (codex-rs `exec_policy.rs`
            // `default_policy_path`, rust-v0.172.0). `plugins/` and
            // `skills/` stay writable: Codex writes its plugin cache and
            // install staging and stages `skills/.system` while it runs. A
            // skill planted there instructs
            // the next session whether or not an `AGENTS.md` stands, so an
            // absent one is left unmade; a planted plugin runs only where
            // the read-only `config.toml` enables it.
            Harness::Codex => HomeWrites::Whole(&["hooks.json", "hooks", "AGENTS.md", "rules"]),
            // Pi takes a lock folder beside its top-level files as it starts
            // (`trust.json.lock`), and stops where it cannot. The pi-hooks
            // carrier runs the global hooks `kendex/hooks.json` registers,
            // from `kendex/hooks/`; kendex's other packages write their
            // session state beside them under `kendex/`.
            Harness::Pi => HomeWrites::Whole(&[
                "extensions",
                "hooks",
                "packages",
                "kendex/hooks.json",
                "kendex/hooks",
            ]),
        }
    }

    /// The variable the account a launch spends is routed through, for a
    /// launch of this harness on `model`: the harness's own home variable,
    /// except a Pi launch, which spends the account its model's provider
    /// bills. `pi-claude/` is pi-claude-bridge on a Claude seat, so the seat
    /// is `CLAUDE_CONFIG_DIR`; `openai-codex/` is `CODEX_HOME`;
    /// `github-copilot/` and `anthropic/` are Pi's own root. Any other Pi
    /// provider, or a Pi model naming none, takes the Claude variable
    /// too. Stored session records are read back through
    /// this routing (a successor's home, an adopted pane's seat), so a
    /// fresh launch's need routes where the launch is prepared instead.
    pub fn account_var(self, model: Option<&str>) -> &'static str {
        self.billed(model.unwrap_or_default())
            .unwrap_or(Harness::Claude)
            .home_var()
    }

    /// The kind of account a launch of this harness on `model` spends: its
    /// own, except a Pi launch, which spends what its model's provider
    /// bills: a Claude seat for `pi-claude/`, a Codex account for
    /// `openai-codex/`, the Pi root for `github-copilot/`, `anthropic/` and
    /// `vercel-ai-gateway/`.
    /// A Pi model naming any other provider or none is unmeasured (`None`).
    pub fn billed(self, model: &str) -> Option<Harness> {
        match self {
            Harness::Claude | Harness::Codex | Harness::Copilot => Some(self),
            Harness::Pi if model.starts_with("pi-claude/") => Some(Harness::Claude),
            Harness::Pi if model.starts_with("openai-codex/") => Some(Harness::Codex),
            Harness::Pi
                if model.starts_with("github-copilot/")
                    || model.starts_with("anthropic/")
                    || model.starts_with("vercel-ai-gateway/") =>
            {
                Some(Harness::Pi)
            }
            Harness::Pi => None,
        }
    }

    /// Whether a launch of this harness on `model` spends a key its own
    /// root holds for a provider nothing bills: a Pi model naming a
    /// provider outside [`Harness::billed`]'s table, which includes
    /// `openai-codex/`. Pi reads such a provider's key from its root's
    /// `auth.json` (pi 1.6.0, the package's `providers.md`). A Pi model
    /// naming none is not one: Pi resolves such a word by pattern to a
    /// provider the launch never named.
    pub fn names_unbilled_provider(self, model: &str) -> bool {
        self.billed(model).is_none() && model.contains('/')
    }

    /// Whether Pi's named model bills a Codex account.
    pub fn is_pi_codex_model(self, model: &str) -> bool {
        self == Harness::Pi && self.billed(model) == Some(Harness::Codex)
    }

    /// Whether an opted-in local task checks the credential in its Pi root.
    /// The gateway budget is measured by the fleet provider. A local task
    /// uses Pi's credential check, as it does for native Codex OAuth and
    /// providers with no budget reader.
    pub fn checks_pi_root_key(self, model: &str) -> bool {
        self.names_unbilled_provider(model)
            || self.is_pi_codex_model(model)
            || self.pool(model) == "gateway"
    }

    /// The pool a launch of this harness on `model` spends: a Pi
    /// `anthropic/` model the API credit, a Pi `vercel-ai-gateway/` model
    /// the gateway budget, Copilot and a Pi `github-copilot/` model the
    /// Copilot pool, any other launch its plan.
    pub fn pool(self, model: &str) -> &'static str {
        match self {
            Harness::Pi if model.starts_with("anthropic/") => "api-credit",
            Harness::Pi if model.starts_with("vercel-ai-gateway/") => "gateway",
            Harness::Copilot => "copilot",
            Harness::Pi if model.starts_with("github-copilot/") => "copilot",
            Harness::Claude | Harness::Codex | Harness::Pi => "plan",
        }
    }

    /// Whether output a background process writes after a turn ended starts
    /// a new turn in the idle session, so a running follow of the fleet's
    /// watch can wake it. Claude Code's `Monitor` turns each line into a
    /// turn; Pi's background task sends each output with a turn trigger;
    /// Copilot CLI starts a turn when a background command exits, which a
    /// single pass does. Codex starts none, for a detached process or a
    /// running exec session alike.
    pub fn starts_turn_on_output(self) -> bool {
        match self {
            Harness::Claude => true,
            Harness::Codex => false,
            Harness::Copilot => true,
            Harness::Pi => true,
        }
    }

    /// Whether a process name is this harness's own session process.
    pub fn owns_process(self, name: &str) -> bool {
        match self {
            // Copilot CLI's Linux process is named for its main thread.
            Harness::Copilot => name == "copilot" || name == "MainThread",
            other => name == other.name(),
        }
    }

    /// Whether a process name is this harness's session process when it
    /// runs as `program`, an executable at a configured path: the harness's
    /// own names, or the program's basename as the kernel records a command
    /// name, which is its first 15 bytes.
    pub fn owns_process_of(self, program: Option<&Path>, name: &str) -> bool {
        if self.owns_process(name) {
            return true;
        }
        let Some(base) = program.and_then(Path::file_name).and_then(|n| n.to_str()) else {
            return false;
        };
        name == base || (name.len() == COMM_LEN && base.starts_with(name))
    }

    /// The words that fix the session id a fresh launch records under, so
    /// the session's own native file is known before it is written. Claude
    /// Code and Copilot CLI take one (`--session-id <uuid>`, which Copilot
    /// 1.0.124's `--help` gives as setting a new session's UUID); Codex and
    /// Pi mint their own, and a launch of those binds the file that appears
    /// instead. Callers use the Copilot executable's help to establish
    /// whether that installed version accepts the option.
    pub fn session_id_words(self, id: &str) -> Option<Vec<String>> {
        match self {
            Harness::Claude | Harness::Copilot => {
                Some(vec!["--session-id".to_owned(), id.to_owned()])
            }
            Harness::Codex | Harness::Pi => None,
        }
    }

    /// Whether this harness has a spelling for a fixed session id.
    pub fn fixes_session_id(self) -> bool {
        self.session_id_words("").is_some()
    }

    /// Whether this harness records its session's start before it takes
    /// typed input: the session-start-row hook's `SessionStart` row, written
    /// from the harness's own start event, so a brief may be typed once that
    /// row stands. Measured on Pi 1.7.0, whose row stood with its composer
    /// drawn and took a paste made at once. Codex CLI 0.172.0 fires its
    /// SessionStart only at its first prompt, and Copilot CLI 1.0.118 fires
    /// none before its first prompt, its workspace.yaml standing before its
    /// composer takes input (a paste made at once was lost). Claude Code's is
    /// unmeasured, so it is not relied on.
    pub fn records_start_before_input(self) -> bool {
        match self {
            Harness::Pi => true,
            Harness::Claude | Harness::Codex | Harness::Copilot => false,
        }
    }

    /// Whether a fresh session of this harness writes its native file only
    /// at its first user turn, so a brief held for its composer is typed
    /// before the session can be bound. Codex CLI 0.169.0 writes no rollout
    /// before its first turn, nor Pi 1.7.0 its session file before its first
    /// user or assistant message (`dist/core/session-manager.js`,
    /// `_persist`); Claude Code's file is named by its fixed id, and Copilot
    /// CLI's workspace.yaml stands as the session opens.
    pub fn session_written_at_first_turn(self) -> bool {
        match self {
            Harness::Codex | Harness::Pi => true,
            Harness::Claude | Harness::Copilot => false,
        }
    }

    /// The word before a model id, with the model as the next argument.
    pub fn model_flag(self) -> &'static str {
        match self {
            Harness::Claude | Harness::Pi | Harness::Copilot => "--model",
            Harness::Codex => "-m",
        }
    }

    /// The words that carry an effort level. Codex takes a config
    /// assignment behind `-c`; Pi appends `:level` to the model.
    pub fn effort_words(self, effort: &str) -> Vec<String> {
        match self {
            Harness::Claude => vec!["--effort".into(), effort.into()],
            Harness::Codex => vec!["-c".into(), format!("model_reasoning_effort={effort}")],
            Harness::Copilot => vec!["--reasoning-effort".into(), effort.into()],
            // Pi spells effort on the model word itself; see `model_words`.
            Harness::Pi => Vec::new(),
        }
    }

    /// The words that select a model, with the effort folded in where the
    /// harness spells it that way.
    pub fn model_words(self, model: &str, effort: Option<&str>) -> Vec<String> {
        match (self, effort) {
            (Harness::Pi, Some(effort)) => vec!["--model".into(), format!("{model}:{effort}")],
            (Harness::Pi, None) => vec!["--model".into(), model.into()],
            (h, Some(effort)) => {
                let mut words = vec![h.model_flag().to_owned(), model.to_owned()];
                words.extend(h.effort_words(effort));
                words
            }
            (h, None) => vec![h.model_flag().to_owned(), model.to_owned()],
        }
    }

    /// The full-bypass permission words a launch writes: the first
    /// full-bypass spelling of [`Harness::permission_spellings`]. Pi has no
    /// permission word: its native posture asks nothing.
    pub fn bypass_words(self) -> Vec<&'static str> {
        self.permission_spellings()
            .into_iter()
            .find(|(_, meaning)| *meaning == PermissionMeaning::FullBypass)
            .map(|(spelling, _)| spelling)
            .into_iter()
            .collect()
    }

    /// Every permission spelling an unattended launch of this harness
    /// accepts, with its meaning; the first full-bypass spelling is the one
    /// a launch writes. A `FLAG=VALUE` spelling also matches the two-word
    /// `FLAG VALUE` form. The builder adds its own permission word only
    /// where none of these stands, and a `native` posture carrying a
    /// full-bypass spelling is a mismatch.
    pub fn permission_spellings(self) -> Vec<(&'static str, PermissionMeaning)> {
        use PermissionMeaning::{FullBypass, Narrower};
        match self {
            Harness::Claude => vec![
                ("--dangerously-skip-permissions", FullBypass),
                ("--permission-mode=bypassPermissions", FullBypass),
                ("--permission-mode=dontAsk", Narrower),
            ],
            Harness::Codex => vec![
                ("--dangerously-bypass-approvals-and-sandbox", FullBypass),
                ("--approve-for-me", Narrower),
                ("--ask-for-approval=never", Narrower),
                ("-a=never", Narrower),
            ],
            Harness::Copilot => vec![
                ("--allow-all", FullBypass),
                ("--yolo", FullBypass),
                ("--allow-all-tools", Narrower),
            ],
            Harness::Pi => Vec::new(),
        }
    }

    /// The first permission word `words` carry for this harness, with its
    /// meaning: a plain spelling, or a `FLAG=VALUE` spelling given as the two
    /// words `FLAG VALUE`. `None` where no permission word stands.
    pub fn permission_word_in(self, words: &[String]) -> Option<(String, PermissionMeaning)> {
        let spellings = self.permission_spellings();
        words.iter().enumerate().find_map(|(i, word)| {
            spellings.iter().find_map(|(spelling, meaning)| {
                if word == spelling {
                    return Some(((*spelling).to_owned(), *meaning));
                }
                let (flag, value) = spelling.split_once('=')?;
                (word == flag && words.get(i + 1).map(String::as_str) == Some(value))
                    .then(|| (format!("{flag} {value}"), *meaning))
            })
        })
    }

    /// The first word of `words` that spells this harness's full bypass, in
    /// either the plain or the two-word `FLAG VALUE` form. Every word is
    /// read, so a narrower permission word before a full-bypass one does not
    /// hide it.
    pub fn bypass_word_in(self, words: &[String]) -> Option<String> {
        let spellings = self.permission_spellings();
        words.iter().enumerate().find_map(|(i, word)| {
            spellings
                .iter()
                .filter(|(_, meaning)| *meaning == PermissionMeaning::FullBypass)
                .find_map(|(spelling, _)| {
                    if word == spelling {
                        return Some((*spelling).to_owned());
                    }
                    let (flag, value) = spelling.split_once('=')?;
                    (word == flag && words.get(i + 1).map(String::as_str) == Some(value))
                        .then(|| format!("{flag} {value}"))
                })
        })
    }

    /// The posture and launch words a Claude session that stated the
    /// permission `mode` takes, from its recorded `words`: every permission
    /// word of [`Harness::permission_spellings`] goes, a `FLAG=VALUE`
    /// spelling's flag with whatever value it carries, and every other word
    /// stays. The full bypass takes no word, since the builder writes its
    /// own, and every other mode takes `--permission-mode` with the mode, as
    /// Claude's CLI spells them. The modes are those Claude's hook input
    /// documents (code.claude.com/docs/en/hooks) and its CLI accepts; any
    /// other is `mode-unknown`, as is any mode of another harness, whose
    /// successor keeps its recorded words.
    pub fn reported_posture(
        self,
        mode: &str,
        words: &[String],
    ) -> std::result::Result<(crate::launch::Permission, Vec<String>), &'static str> {
        use crate::launch::Permission::{Bypass, Native};
        const BYPASS: &str = "bypassPermissions";
        const MODES: [&str; 7] = [
            "default",
            "acceptEdits",
            "plan",
            "dontAsk",
            "auto",
            "manual",
            BYPASS,
        ];
        if self != Harness::Claude || !MODES.contains(&mode) {
            return Err("mode-unknown");
        }
        let mut kept = self.without_permission_words(words);
        if mode == BYPASS {
            return Ok((Bypass, kept));
        }
        kept.extend(["--permission-mode".to_owned(), mode.to_owned()]);
        Ok((Native, kept))
    }

    /// `words` less every permission word this harness spells.
    fn without_permission_words(self, words: &[String]) -> Vec<String> {
        let spellings = self.permission_spellings();
        let valued = |word: &str| {
            spellings.iter().any(|(spelling, _)| {
                spelling.split_once('=').is_some_and(|(flag, _)| {
                    word == flag
                        || word
                            .strip_prefix(flag)
                            .is_some_and(|rest| rest.starts_with('='))
                })
            })
        };
        let mut kept = Vec::new();
        let mut rest = words.iter();
        while let Some(word) = rest.next() {
            if spellings.iter().any(|(spelling, _)| word == spelling) {
                continue;
            }
            if valued(word) {
                if !word.contains('=') {
                    rest.next();
                }
                continue;
            }
            kept.push(word.clone());
        }
        kept
    }

    /// The settings words every unattended launch carries.
    pub fn settings_words(self) -> Vec<&'static str> {
        match self {
            Harness::Claude => vec![CLAUDE_UNATTENDED_WORD.as_str()],
            Harness::Codex => vec![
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
            // The context tier is no setting every launch carries: the
            // builder adds `COPILOT_LONG_TIER` to a launch whose step decided
            // the long tier from the model list of the machine its session
            // signs in on (`launch::ContextTier::of_copilot_list`).
            Harness::Copilot => vec![
                "--autopilot",
                "--max-autopilot-continues",
                "3",
                "--no-auto-update",
                "--stream=off",
            ],
            // Pi asks "Trust project folder?" before its composer in a folder
            // holding project resources (`.agents/skills` among them) whose
            // trust its root does not record; `--approve` trusts them for the
            // run, and came in the release that added the question.
            Harness::Pi => vec![PI_APPROVE_WORD],
        }
    }

    pub fn settings_words_for(self, controller: bool) -> Vec<&'static str> {
        let mut words = self.settings_words();
        if controller && self == Harness::Copilot {
            // A task_complete call ends Autopilot; controllers must keep
            // accepting turns from their background waits.
            words.extend(["--excluded-tools", "task_complete"]);
        }
        words
    }

    /// Settings the harness reads from the child environment instead of argv.
    pub fn settings_env(self) -> &'static [(&'static str, &'static str)] {
        match self {
            // Pi's environment-variables.md distinguishes this version notice
            // from `--offline`, which also disables startup model catalog refreshes.
            Harness::Pi => &[("PI_SKIP_VERSION_CHECK", "1")],
            Harness::Claude | Harness::Codex | Harness::Copilot => &[],
        }
    }

    /// The words that take the harness's question tool away, so an
    /// unattended session asks through mail rather than a dialog nobody
    /// answers.
    pub fn question_off_words(self) -> Vec<&'static str> {
        match self {
            Harness::Claude => vec!["--disallowedTools=AskUserQuestion,EnterPlanMode"],
            Harness::Codex => vec!["-c", "features.default_mode_request_user_input=false"],
            Harness::Copilot => vec!["--no-ask-user"],
            Harness::Pi => vec!["--exclude-tools", "question"],
        }
    }

    /// The words that turn the harness's own compaction off, so the
    /// runtime's context judge sees the real window. `None` where the
    /// harness has no such word on the command line.
    pub fn compaction_off_words(self) -> Option<Vec<String>> {
        match self {
            Harness::Claude => Some(vec![format!("--settings={}", claude_settings(true, false))]),
            Harness::Codex => Some(
                [
                    "-c",
                    "model_auto_compact_token_limit=9223372036854775807",
                    "-c",
                    "model_auto_compact_token_limit_scope=body_after_prefix",
                    "-c",
                    "model_post_turn_compact_threshold_percent=0",
                ]
                .map(str::to_owned)
                .into(),
            ),
            Harness::Copilot | Harness::Pi => None,
        }
    }

    /// The fallback context capacity for a model, in tokens. A session's
    /// declared limit takes precedence. The fleet's Claude fallback table is
    /// `CLAUDE_CONTEXT_CAPACITY`, walked in order on the lowercased model,
    /// the first row that matches, the default for a model matching none:
    /// an exact id first, so a model with a measured window is read at it,
    /// then the family word anywhere in the model, so an alias or an
    /// undeclared id of that family reads the family's budget. Codex,
    /// Copilot and Pi declare no capacity here: each
    /// names its window in its own session record, which the adapter reads.
    /// A harness update re-reads this table beside the launch words.
    pub fn context_capacity(self, model: &str) -> Option<u64> {
        match self {
            Harness::Claude => {
                let model = model.to_ascii_lowercase();
                Some(
                    CLAUDE_CONTEXT_CAPACITY
                        .iter()
                        .find(|(row, _)| row.matches(&model))
                        .map_or(CLAUDE_CONTEXT_DEFAULT, |(_, capacity)| *capacity),
                )
            }
            Harness::Codex | Harness::Copilot | Harness::Pi => None,
        }
    }
}

/// With `DISABLE_COMPACT`, Claude Code applies a positive declaration before
/// resolving the model's context window. The transcript alone cannot establish
/// which models honor a declaration while compaction is enabled.
/// https://code.claude.com/docs/en/model-config#which-ids-claude_code_max_context_tokens-applies-to
pub(crate) fn claude_declared_context_capacity(
    model: &str,
    max_tokens: &str,
    disable_compact: bool,
) -> Option<u64> {
    if model.is_empty() || !disable_compact {
        return None;
    }
    // Claude Code 2.1.332 bounds its grouped and scientific forms to 32 characters.
    const MAX_FORMATTED_LEN: usize = 32;
    let max_tokens = claude_env_trim(max_tokens);
    let separators = [',', '_', ' ', '\u{00a0}', '\u{202f}'];
    let tokens: f64 = if let Some(separator) = max_tokens.chars().find(|ch| separators.contains(ch))
    {
        // Grouped values use one separator consistently between three-digit groups.
        let (first, rest) = max_tokens.split_once(separator)?;
        let first = first.strip_prefix(['+', '-']).unwrap_or(first);
        if max_tokens.chars().count() > MAX_FORMATTED_LEN
            || !(1..=3).contains(&first.len())
            || !first.bytes().all(|byte| byte.is_ascii_digit())
            || !rest
                .split(separator)
                .all(|group| group.len() == 3 && group.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return None;
        }
        max_tokens.replace(separator, "").parse().ok()?
    } else {
        if max_tokens.len() > MAX_FORMATTED_LEN && max_tokens.contains(['e', 'E']) {
            return None;
        }
        max_tokens.parse().ok()?
    };
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if tokens.fract() != 0.0 || !(1.0..=MAX_SAFE_INTEGER).contains(&tokens) {
        return None;
    }
    Some(tokens as u64)
}

/// Trim a Claude Code environment value as JavaScript's String.trim does.
pub(crate) fn claude_env_trim(value: &str) -> &str {
    value.trim_matches(|ch: char| ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{0085}'))
}

static CLAUDE_UNATTENDED_WORD: LazyLock<String> =
    LazyLock::new(|| format!("--settings={}", claude_settings(false, false)));

pub(crate) fn claude_settings(compaction_off: bool, bypass_consent: bool) -> String {
    let mut settings = serde_json::json!({
        "env": {"DISABLE_AUTOUPDATER": "1"},
        "prefersReducedMotion": true,
        "spinnerTipsEnabled": false,
    });
    if compaction_off {
        settings["env"]["DISABLE_AUTO_COMPACT"] = serde_json::json!("1");
    }
    if bypass_consent {
        settings[CLAUDE_BYPASS_CONSENT] = serde_json::Value::Bool(true);
    }
    settings.to_string()
}

pub(crate) const CLAUDE_BYPASS_CONSENT: &str = "skipDangerousModePermissionPrompt";

/// The Claude model families a launch may name by their alias alone, which
/// Claude Code resolves to a concrete id only once the session runs.
const CLAUDE_FAMILIES: [&str; 4] = ["sonnet", "haiku", "opus", "fable"];

/// Which side of a model check a Claude model word stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelWord<'a> {
    /// The word a launch recorded: a family alias stays the alias, since
    /// it is the launch's intent and no id it resolved to was recorded.
    Recorded,
    /// The id a session reports it runs (`PostModelSwitch`'s `to_model`),
    /// beside the word its launch recorded.
    Observed { launched: &'a str },
}

/// A Claude model word as a model check compares it: lowercased, its
/// `[1m]` window suffix dropped, a bare `<family>-<version>` id under its
/// `claude-` prefix, every version field kept. An observed id compares as
/// the alias its launch recorded only inside that alias's own family, so a
/// switch to another family under an alias launch still reads as a switch.
/// `None` where the word names no Claude model id: an unresolved alias, or
/// any word that is not `claude-` and a version, never compares equal.
pub fn claude_model_id(word: &str, side: ModelWord<'_>) -> Option<String> {
    fn plain(word: &str) -> String {
        let lowered = word.to_ascii_lowercase();
        lowered
            .strip_suffix("[1m]")
            .map_or_else(|| lowered.clone(), str::to_owned)
    }
    fn versioned(id: &str, family: &str) -> bool {
        id.strip_prefix(family)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit())
    }
    let model = plain(word);
    if side == ModelWord::Recorded && CLAUDE_FAMILIES.contains(&model.as_str()) {
        return Some(model);
    }
    let model = if CLAUDE_FAMILIES
        .iter()
        .any(|family| versioned(&model, family))
    {
        format!("claude-{model}")
    } else {
        model
    };
    let id = model
        .strip_prefix("claude-")
        .is_some_and(|rest| rest.contains(|c: char| c.is_ascii_digit()))
        && !model.contains(char::is_whitespace);
    if !id {
        return None;
    }
    if let ModelWord::Observed { launched } = side {
        let launched = plain(launched);
        let bare = model.strip_prefix("claude-").unwrap_or(&model);
        if CLAUDE_FAMILIES.contains(&launched.as_str()) && versioned(bare, &launched) {
            return Some(launched);
        }
    }
    Some(model)
}

/// What a row of Claude Code's capacity table matches a lowercased model
/// on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelMatch {
    /// The whole model id.
    Id(&'static str),
    /// A family word anywhere in the model.
    Family(&'static str),
}

impl ModelMatch {
    fn matches(self, model: &str) -> bool {
        match self {
            ModelMatch::Id(id) => model == id,
            ModelMatch::Family(word) => model.contains(word),
        }
    }
}

/// The fleet's fallback capacity per Claude model, in the order the walk reads
/// them: the ids with a measured 1,000,000-token window before the family
/// that would read them at 200,000.
const CLAUDE_CONTEXT_CAPACITY: [(ModelMatch, u64); 7] = [
    (ModelMatch::Id("claude-sonnet-5-5"), 1_000_000),
    (ModelMatch::Id("claude-sonnet-5"), 1_000_000),
    (ModelMatch::Id("claude-haiku-5-5"), 1_000_000),
    (ModelMatch::Family("fable"), 1_000_000),
    (ModelMatch::Family("opus"), 1_000_000),
    (ModelMatch::Family("sonnet"), 200_000),
    (ModelMatch::Family("haiku"), 200_000),
];

/// The fleet's fallback for a Claude model matching no row of the table.
const CLAUDE_CONTEXT_DEFAULT: u64 = 200_000;

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What an installed harness answers for itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub harness: Harness,
    pub binary: String,
    pub version: Option<String>,
}

/// The bound on a harness answering `--version`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Ask the installed harness its version. A harness missing from PATH is a
/// refusal; a binary that answers nothing readable records `None`.
pub fn probe(harness: Harness) -> Result<Installed> {
    probe_executable(harness, OsStr::new(harness.binary())).map(|(installed, _)| installed)
}

/// `probe` at `executable` also retains whether it exited successfully.
fn probe_executable(harness: Harness, executable: &OsStr) -> Result<(Installed, bool)> {
    let caller = host::Caller {
        program: harness.binary(),
        operation: "version",
        tag: Some("probe"),
    };
    match host::start(
        caller,
        executable,
        &["--version"],
        host::Place::default(),
        None,
        false,
        PROBE_TIMEOUT,
    ) {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let line = text
                .lines()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_owned());
            Ok((
                Installed {
                    harness,
                    binary: harness.binary().to_owned(),
                    version: line,
                },
                out.status.success(),
            ))
        }
        Err(host::Failed::Spawn(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::refused(
                "harness-missing",
                &[("harness", harness.name()), ("binary", harness.binary())],
            ))
        }
        Err(failed) => Err(failed.into_error(caller)),
    }
}

/// The first Claude Code release that honours the project-folder setting.
/// https://code.claude.com/docs/en/sessions#name-the-project-directory-yourself
const CLAUDE_PROJECT_MINIMUM: (u32, u32, u32) = (2, 1, 234);

fn release_number(word: &str) -> Option<(u32, u32, u32)> {
    let mut parts = word.splitn(3, '.');
    let number = |part: &str| {
        if part.bytes().all(|byte| byte.is_ascii_digit()) {
            part.parse::<u32>().ok()
        } else {
            None
        }
    };
    Some((
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
    ))
}

pub(crate) fn require_claude_project_version(binary: &Path) -> Result<()> {
    let read = probe_executable(Harness::Claude, binary.as_os_str());
    let version = read
        .as_ref()
        .ok()
        .and_then(|(installed, _)| installed.version.as_deref())
        .and_then(|line| line.split_ascii_whitespace().next());
    if read.as_ref().is_ok_and(|(_, success)| *success)
        && version
            .and_then(release_number)
            .is_some_and(|release| release >= CLAUDE_PROJECT_MINIMUM)
    {
        return Ok(());
    }

    let (major, minor, patch) = CLAUDE_PROJECT_MINIMUM;
    let minimum = format!("{major}.{minor}.{patch}");
    let binary = binary.display().to_string();
    let mut fields = vec![("minimum", minimum.as_str()), ("binary", binary.as_str())];
    if let Some(version) = version {
        fields.push(("version", version));
    }
    let detail = read.as_ref().err().map(ToString::to_string);
    if let Some(detail) = detail.as_deref() {
        fields.push(("detail", detail));
    }
    Err(Error::refused("claude-project-version", &fields))
}

/// The words that start a Copilot session on its long-context tier. Copilot
/// reads them over the persisted `contextTier` setting (`copilot --help`), so
/// a launch carrying none leaves the tier to that setting; unset, a model
/// starts on the tier its catalog entry prefers, else `default` (`copilot
/// help config`).
pub const COPILOT_LONG_TIER: [&str; 2] = ["--context", "long_context"];

/// The prices of one tier of a Copilot model, by their names in its model
/// list's `billing.tokenPrices` (Copilot SDK `ModelBillingTokenPrices`, the
/// long tier's under `longContext`).
const COPILOT_TIER_PRICES: [&str; 5] = [
    "inputPrice",
    "outputPrice",
    "cacheReadPrice",
    "cacheWritePrice",
    "cacheWrite1hPrice",
];

/// Whether Copilot's model list, the `result` of its `models.list` answer,
/// prices `model` at its long-context tier as at its default tier: every
/// entry whose `id` is `model` names an input and an output price at both
/// tiers, and every price either tier names is the same at the other. The
/// owner pays per token and takes no tier that bills more; a model the list
/// does not name, or names no long tier or no price for, is not at par.
pub fn copilot_long_tier_at_par(list: &serde_json::Value, model: &str) -> bool {
    let Some(models) = list.get("models").and_then(serde_json::Value::as_array) else {
        return false;
    };
    let mut entries = models
        .iter()
        .filter(|entry| entry.get("id").and_then(serde_json::Value::as_str) == Some(model))
        .peekable();
    entries.peek().is_some()
        && entries.all(|entry| {
            let default = entry.pointer("/billing/tokenPrices");
            let long = entry.pointer("/billing/tokenPrices/longContext");
            let price = |tier: Option<&serde_json::Value>, name: &str| {
                tier.and_then(|t| t.get(name))
                    .map(serde_json::Value::as_f64)
            };
            ["inputPrice", "outputPrice"]
                .iter()
                .all(|name| matches!(price(default, name), Some(Some(_))))
                && COPILOT_TIER_PRICES
                    .iter()
                    .all(|name| price(default, name) == price(long, name))
        })
}

/// The JSON-RPC request id of the model-list read.
const COPILOT_LIST_ID: u64 = 1;

/// How long the model-list read may take, start to exit: Copilot CLI 1.0.116
/// answered in 1 to 3 seconds and exited within a second of its input
/// closing.
const COPILOT_LIST_BOUND: Duration = Duration::from_secs(10);

/// The words that start the server Copilot's SDK starts
/// (`CopilotClient.startCLIServer`), which answers [`copilot_model_list`].
pub(crate) const COPILOT_SERVER_WORDS: [&str; 3] = ["--headless", "--stdio", "--no-auto-update"];

/// Copilot's own model list, the `result` of the `models.list` request its
/// SDK server answers, read from `executable` started with `args` and `env`
/// added to the inherited environment, under `program` as the runner names
/// it. The executable is the Copilot CLI started with
/// [`COPILOT_SERVER_WORDS`], or a client that starts that server elsewhere
/// and relays its standard streams, such as `ssh` to a lane's host. The
/// request is framed as JSON-RPC with `Content-Length` headers, and the list
/// sends no prompt. Its stdin stays open until the answer stands, since a
/// server whose input ends first answers that its connection is no longer
/// active. `Err` names why no list stands: the runner's own cause where the
/// program cannot start or gives no answer within [`COPILOT_LIST_BOUND`],
/// the server's `error.message` where it answers with an error, or that no
/// framed answer came.
pub fn copilot_model_list(
    program: &'static str,
    executable: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
) -> std::result::Result<serde_json::Value, String> {
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": COPILOT_LIST_ID,
        "method": "models.list",
        "params": {},
    })
    .to_string();
    let framed = format!("Content-Length: {}\r\n\r\n{request}", request.len());
    let out = host::run_tagged_fed_own_group(
        "copilot-models",
        program,
        executable,
        "models-list",
        args,
        host::Place { cwd: None, env },
        framed.as_bytes(),
        Some(host::Hold {
            answered: |stdout| copilot_list_reply(stdout).is_some(),
            limit: COPILOT_LIST_BOUND,
        }),
        COPILOT_LIST_BOUND,
    )
    .map_err(|e| e.to_string())?;
    let reply = copilot_list_reply(&out.stdout).ok_or_else(|| {
        let stderr = host::stderr_text(&out);
        format!(
            "no models.list reply: exit={} stderr={}",
            out.status.code().unwrap_or(-1),
            stderr.lines().next().unwrap_or("")
        )
    })?;
    if let Some(result) = reply.get("result") {
        return Ok(result.clone());
    }
    let message = reply
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("an error with no message");
    Err(format!("models.list answered: {message}"))
}

/// Normalize the SDK's server-level models.list result for kendex's launch
/// resolver. The SDK exposes model policy state alongside each model ID.
/// https://docs.github.com/en/copilot/how-tos/copilot-sdk/troubleshooting/compatibility
pub(crate) fn copilot_launch_models(
    list: &serde_json::Value,
) -> std::result::Result<Vec<serde_json::Value>, String> {
    use serde_json::{Value, json};
    list.get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "models.list has no model array".to_owned())?
        .iter()
        .map(|entry| {
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
                .ok_or_else(|| "models.list entry has no usable model ID".to_owned())?;
            Ok(json!({
                "provider": "github-copilot", "id": id, "isDefault": false,
                "allowed": entry.get("policy").is_none_or(|policy| policy.is_null() || policy["state"] == "enabled"),
                "chat": entry.pointer("/capabilities/type").is_none_or(|kind| kind == "chat"),
            }))
        })
        .collect()
}

/// The whole message answering the model-list request among the framed
/// messages `stdout` holds so far, `None` until one stands whole.
fn copilot_list_reply(mut stdout: &[u8]) -> Option<serde_json::Value> {
    const END: &[u8] = b"\r\n\r\n";
    loop {
        let head_end = stdout.windows(END.len()).position(|w| w == END)?;
        let head = std::str::from_utf8(&stdout[..head_end]).ok()?;
        let length = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })?;
        let start = head_end + END.len();
        let body = stdout.get(start..start.checked_add(length)?)?;
        let message: serde_json::Value = serde_json::from_slice(body).ok()?;
        if message.get("id").and_then(serde_json::Value::as_u64) == Some(COPILOT_LIST_ID) {
            return Some(message);
        }
        stdout = &stdout[start + length..];
    }
}

/// The bytes the kernel keeps of a command name (`TASK_COMM_LEN` less the
/// terminator).
const COMM_LEN: usize = 15;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_declaration_is_used_only_where_settings_allow_it() {
        let rows = [
            ("claude-haiku-4-5", "400000", true, Some(400_000)),
            ("claude-haiku-4-5", "400000", false, None),
            ("my-gateway-opus", "400000", false, None),
            ("my-gateway-opus[1m]", "400000", true, Some(400_000)),
            ("my-gateway-opus", "1_200_000", true, Some(1_200_000)),
            ("my-gateway-opus", "4e5", true, Some(400_000)),
            ("claude-haiku-4-5", "400,000", true, Some(400_000)),
            ("claude-haiku-4-5", "400 000", true, Some(400_000)),
            ("claude-haiku-4-5", "400\u{00a0}000", true, Some(400_000)),
            ("claude-haiku-4-5", "400\u{202f}000", true, Some(400_000)),
            ("claude-haiku-4-5", "1,200_000", true, None),
            ("claude-haiku-4-5", "40 00", true, None),
            ("my-gateway-opus", "0", true, None),
            ("my-gateway-opus", "invalid", true, None),
        ];
        for (model, tokens, disable_compact, expected) in rows {
            assert_eq!(
                claude_declared_context_capacity(model, tokens, disable_compact),
                expected,
                "{model} {tokens} {disable_compact}"
            );
        }
    }

    /// The rows are the spellings orch records: a measured id, a family word
    /// inside a full id or a class alias, a measured id with the `[1m]`
    /// suffix (an alias, which an id matched by containment would read at the
    /// measured figure), case ignored, the default for a model naming no
    /// family, and `None` for every other harness.
    #[test]
    fn the_declared_capacity_follows_the_model_id_then_its_family_and_only_claude_declares_one() {
        let rows = [
            ("claude-fable-5-1", Some(1_000_000)),
            ("Fable", Some(1_000_000)),
            ("opus[1m]", Some(1_000_000)),
            ("claude-sonnet-5-5", Some(1_000_000)),
            ("Claude-Sonnet-5-5", Some(1_000_000)),
            ("claude-sonnet-5", Some(1_000_000)),
            ("sonnet", Some(200_000)),
            ("claude-sonnet-4-5", Some(200_000)),
            ("claude-sonnet-5-5[1m]", Some(200_000)),
            ("claude-haiku-5-5", Some(1_000_000)),
            ("claude-haiku-4-5", Some(200_000)),
            ("haiku", Some(200_000)),
            ("", Some(200_000)),
            ("some-other-model", Some(200_000)),
        ];
        for (model, want) in rows {
            assert_eq!(Harness::Claude.context_capacity(model), want, "{model}");
        }
        for harness in [Harness::Codex, Harness::Copilot, Harness::Pi] {
            assert_eq!(
                harness.context_capacity("claude-sonnet-5-5"),
                None,
                "{harness}"
            );
        }
    }

    /// A probe of a stand-in harness is one counted start under `probe`
    /// and reads the first non-blank line it prints; a binary that is not
    /// there is the `harness-missing` refusal and no start.
    #[test]
    fn a_probe_counts_one_start_under_probe_and_a_missing_binary_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("claude");
        host::write_executable(&stub, "#!/bin/sh\nprintf '\\n2.1.0 (Claude Code)\\n'\n");
        let before = host::counts().of("claude", Some("probe"));
        let (installed, success) = probe_executable(Harness::Claude, stub.as_os_str()).unwrap();
        assert!(success);
        assert!(matches!(installed.harness, Harness::Claude));
        assert_eq!(installed.binary, "claude");
        assert_eq!(installed.version.as_deref(), Some("2.1.0 (Claude Code)"));
        assert_eq!(host::counts().of("claude", Some("probe")), before + 1);
        let missing = dir.path().join("none").join("claude");
        let refused = probe_executable(Harness::Claude, missing.as_os_str()).unwrap_err();
        assert!(
            matches!(&refused, Error::Refused { key, .. } if *key == "harness-missing"),
            "{refused:?}"
        );
        assert_eq!(host::counts().of("claude", Some("probe")), before + 1);
    }

    /// One Copilot model list, each entry's billing as Copilot CLI 1.0.116
    /// lists it for that model, beside entries no answer names today: a
    /// long tier that is dearer only for cached reads, and one id listed
    /// twice, once at par and once dearer. Only a model whose every entry
    /// names the same prices at both tiers is at par.
    #[test]
    fn a_copilot_model_is_at_par_only_where_its_list_prices_both_tiers_alike() {
        let opus = serde_json::json!({
            "inputPrice": 400, "outputPrice": 2000, "cacheReadPrice": 20,
            "cacheWritePrice": 500, "cacheWrite1hPrice": 800, "maxPromptTokens": 200000,
            "batchSize": 1000000,
            "longContext": {
                "inputPrice": 400, "outputPrice": 2000, "cacheReadPrice": 20,
                "cacheWritePrice": 500, "cacheWrite1hPrice": 800, "maxPromptTokens": 1000000}});
        let gpt = serde_json::json!({
            "inputPrice": 200, "outputPrice": 1000, "cacheReadPrice": 10,
            "cacheWritePrice": 250, "maxPromptTokens": 272000, "batchSize": 1000000,
            "longContext": {
                "inputPrice": 400, "outputPrice": 1500, "cacheReadPrice": 20,
                "cacheWritePrice": 500, "maxPromptTokens": 1050000}});
        let entry = |id: &str, prices: &serde_json::Value| serde_json::json!({"id": id, "billing": {"tokenPrices": prices}});
        let mut cache_dearer = opus.clone();
        cache_dearer["longContext"]["cacheReadPrice"] = serde_json::json!(40);
        let list = serde_json::json!({"models": [
            {"id": "auto", "name": "Auto", "capabilities": {}},
            entry("claude-opus-5.5", &opus),
            entry("gpt-6.2-sol", &gpt),
            entry("gpt-5.3-codex", &serde_json::json!({
                "inputPrice": 175, "outputPrice": 1400, "maxPromptTokens": 272000})),
            entry("cache-dearer", &cache_dearer),
            entry("twin", &opus),
            entry("twin", &gpt),
        ]});
        let rows = [
            ("claude-opus-5.5", true),
            ("gpt-6.2-sol", false),
            ("gpt-5.3-codex", false),
            ("auto", false),
            ("cache-dearer", false),
            ("twin", false),
            ("not-listed", false),
            ("", false),
        ];
        for (model, at_par) in rows {
            assert_eq!(copilot_long_tier_at_par(&list, model), at_par, "{model}");
        }
        assert!(!copilot_long_tier_at_par(
            &serde_json::json!({}),
            "claude-opus-5.5"
        ));
    }

    /// The harness's own names, and the configured program's basename as the
    /// kernel records it, whole or cut to its first 15 bytes.
    #[test]
    fn a_configured_program_s_basename_is_the_harness_s_process_too() {
        let program = Path::new("/opt/stubs/stub-unconfirmed-build");
        assert!(Harness::Claude.owns_process_of(Some(program), "claude"));
        assert!(Harness::Claude.owns_process_of(Some(program), "stub-unconfirmed-build"));
        assert!(Harness::Claude.owns_process_of(Some(program), "stub-unconfirme"));
        assert!(!Harness::Claude.owns_process_of(Some(program), "stub-unconfirm"));
        assert!(!Harness::Claude.owns_process_of(Some(program), "bash"));
        assert!(!Harness::Claude.owns_process_of(None, "stub-unconfirmed-build"));
        assert!(Harness::Copilot.owns_process_of(None, "MainThread"));
    }

    #[test]
    fn model_and_effort_words_follow_each_harness_spelling() {
        assert_eq!(
            Harness::Claude.model_words("opus", Some("high")),
            vec!["--model", "opus", "--effort", "high"]
        );
        assert_eq!(
            Harness::Codex.model_words("gpt-6.1-sol", Some("high")),
            vec!["-m", "gpt-6.1-sol", "-c", "model_reasoning_effort=high"]
        );
        assert_eq!(
            Harness::Copilot.model_words("claude-opus-5.5", Some("high")),
            vec!["--model", "claude-opus-5.5", "--reasoning-effort", "high"]
        );
        assert_eq!(
            Harness::Pi.model_words("github-copilot/claude-opus-5.5", Some("high")),
            vec!["--model", "github-copilot/claude-opus-5.5:high"]
        );
    }

    /// The answers the adapter's shell rule gave for the same words, run
    /// once: an alias stands for its own family only, `[1m]` and case are
    /// spelling, a bare family id takes its prefix, and anything that is no
    /// `claude-` id with a version names nothing.
    #[test]
    fn a_claude_model_id_matches_an_alias_only_in_its_own_family_and_keeps_every_version_field() {
        let recorded = ModelWord::Recorded;
        let observed = |launched| ModelWord::Observed { launched };
        for (word, side, want) in [
            ("opus", recorded, Some("opus")),
            ("Opus[1m]", recorded, Some("opus")),
            ("claude-opus-5-5[1m]", recorded, Some("claude-opus-5-5")),
            ("opus-5-5", recorded, Some("claude-opus-5-5")),
            ("Claude-Sonnet-4-5", recorded, Some("claude-sonnet-4-5")),
            ("gpt-5", recorded, None),
            ("claude-opus", recorded, None),
            ("claude-opus 5", recorded, None),
            ("", recorded, None),
            ("claude-opus-5-5", observed("opus"), Some("opus")),
            ("claude-opus-5-5[1m]", observed("opus[1m]"), Some("opus")),
            (
                "claude-sonnet-4-5",
                observed("opus"),
                Some("claude-sonnet-4-5"),
            ),
            ("opus", observed("opus"), None),
            ("opus-5-5", observed("opus"), Some("opus")),
            (
                "claude-opus-5-5",
                observed("claude-opus-5-1"),
                Some("claude-opus-5-5"),
            ),
            ("claude-fable-5-2", observed("fable"), Some("fable")),
            ("claude-haiku-5-5", observed(""), Some("claude-haiku-5-5")),
            ("gpt-5", observed("opus"), None),
            ("claude-opus-x5", observed("opus"), Some("claude-opus-x5")),
        ] {
            assert_eq!(
                claude_model_id(word, side).as_deref(),
                want,
                "{word} {side:?}"
            );
        }
    }

    #[test]
    fn claude_and_copilot_take_a_fixed_session_id() {
        for h in [Harness::Claude, Harness::Copilot] {
            assert_eq!(
                h.session_id_words("5c3b"),
                Some(vec!["--session-id".to_owned(), "5c3b".to_owned()]),
                "{h}"
            );
            assert!(h.fixes_session_id(), "{h}");
        }
        for h in [Harness::Codex, Harness::Pi] {
            assert_eq!(h.session_id_words("5c3b"), None, "{h}");
            assert!(!h.fixes_session_id(), "{h}");
        }
    }

    /// A word for a harness outside the four, OpenCode's among them, is
    /// refused naming the word and the four, by the one parse and by a
    /// record's read alike, and is never taken for one of the four.
    #[test]
    fn a_harness_outside_the_four_is_refused_by_its_own_name() {
        for h in Harness::ALL {
            assert_eq!(Harness::named(h.name()).unwrap(), h);
        }
        let Err(Error::Refused { key, fields }) = Harness::named("opencode") else {
            panic!("opencode parsed as a harness");
        };
        assert_eq!(key, "harness-unknown");
        assert_eq!(
            fields,
            [
                ("harness".to_owned(), "opencode".to_owned()),
                ("supported".to_owned(), "claude,codex,copilot,pi".to_owned()),
            ]
        );
        let read = serde_json::from_str::<Harness>("\"opencode\"")
            .unwrap_err()
            .to_string();
        assert!(
            read.contains(
                "unknown variant `opencode`, expected one of `claude`, `codex`, `copilot`, `pi`"
            ),
            "{read}"
        );
    }

    /// The account routing table: every harness but Pi routes its account
    /// through its home variable; Pi routes by its model's provider.
    #[test]
    fn the_account_variable_follows_the_harness_and_pi_s_provider() {
        assert_eq!(Harness::Claude.account_var(None), "CLAUDE_CONFIG_DIR");
        assert_eq!(
            Harness::Codex.account_var(Some("gpt-6.1-sol")),
            "CODEX_HOME"
        );
        assert_eq!(Harness::Copilot.account_var(None), "COPILOT_HOME");
        assert_eq!(
            Harness::Pi.account_var(Some("pi-claude/claude-fable-5-1")),
            "CLAUDE_CONFIG_DIR"
        );
        assert_eq!(
            Harness::Pi.account_var(Some("openai-codex/gpt-5.5")),
            "CODEX_HOME"
        );
        assert_eq!(
            Harness::Pi.account_var(Some("github-copilot/claude-opus-5.5")),
            "PI_CODING_AGENT_DIR"
        );
        assert_eq!(
            Harness::Pi.account_var(Some("anthropic/claude-opus-5-5")),
            "PI_CODING_AGENT_DIR"
        );
        assert_eq!(
            Harness::Pi.account_var(Some("ollama/x")),
            "CLAUDE_CONFIG_DIR"
        );
        assert_eq!(Harness::Pi.account_var(None), "CLAUDE_CONFIG_DIR");
    }

    /// Only a Pi model naming a provider nothing bills spends a key its
    /// root holds: a billed provider, a class word Pi resolves by pattern,
    /// the native default and another harness's model are none.
    #[test]
    fn only_a_pi_model_naming_a_provider_nothing_bills_spends_its_roots_key() {
        let rows = [
            (Harness::Pi, "openai/gpt-5", true),
            (Harness::Pi, "openai-codex/gpt-5.5", false),
            (Harness::Pi, "pi-claude/claude-opus-5-5", false),
            (Harness::Pi, "github-copilot/gpt-5", false),
            (Harness::Pi, "anthropic/claude-opus-5-5", false),
            (Harness::Pi, "sonnet", false),
            (Harness::Pi, "", false),
            (Harness::Codex, "openai/gpt-5", false),
        ];
        for (harness, model, expected) in rows {
            assert_eq!(
                harness.names_unbilled_provider(model),
                expected,
                "{harness} {model}"
            );
        }
    }

    /// The full-bypass spelling table: every supported spelling is
    /// recognized, a `FLAG=VALUE` spelling in its two-word form too, and a
    /// non-bypass permission word is not a bypass.
    #[test]
    fn a_full_bypass_spelling_is_recognized_in_any_of_its_forms() {
        let words = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            Harness::Claude.bypass_word_in(&words(&["--permission-mode=bypassPermissions"])),
            Some("--permission-mode=bypassPermissions".to_owned())
        );
        assert_eq!(
            Harness::Claude.bypass_word_in(&words(&["--permission-mode", "bypassPermissions"])),
            Some("--permission-mode bypassPermissions".to_owned())
        );
        assert_eq!(
            Harness::Claude.bypass_word_in(&words(&["--dangerously-skip-permissions"])),
            Some("--dangerously-skip-permissions".to_owned())
        );
        // A non-bypass permission word is not a full bypass, and one before a
        // full bypass does not hide it.
        assert_eq!(
            Harness::Claude.bypass_word_in(&words(&["--permission-mode=dontAsk"])),
            None
        );
        assert_eq!(
            Harness::Claude.bypass_word_in(&words(&[
                "--permission-mode=dontAsk",
                "--dangerously-skip-permissions"
            ])),
            Some("--dangerously-skip-permissions".to_owned())
        );
        assert_eq!(
            Harness::Copilot.bypass_word_in(&words(&["--yolo"])),
            Some("--yolo".to_owned())
        );
        assert_eq!(
            Harness::Copilot.bypass_word_in(&words(&["--allow-all-tools"])),
            None
        );
        assert_eq!(Harness::Pi.bypass_word_in(&words(&["--yolo"])), None);
        // Narrower grants are permission words with their own meaning, in
        // either form.
        assert_eq!(
            Harness::Codex.permission_word_in(&words(&["-a", "never"])),
            Some(("-a never".to_owned(), PermissionMeaning::Narrower))
        );
        assert_eq!(
            Harness::Codex.permission_word_in(&words(&["--approve-for-me"])),
            Some(("--approve-for-me".to_owned(), PermissionMeaning::Narrower))
        );
        assert_eq!(
            Harness::Copilot.permission_word_in(&words(&["--allow-all-tools"])),
            Some(("--allow-all-tools".to_owned(), PermissionMeaning::Narrower))
        );
        assert_eq!(
            Harness::Claude.permission_word_in(&words(&["--model", "opus"])),
            None
        );
    }

    #[test]
    fn pi_has_no_bypass_word_and_claude_turns_its_compaction_off() {
        assert!(Harness::Pi.bypass_words().is_empty());
        assert!(Harness::Claude.compaction_off_words().is_some());
        assert!(Harness::Copilot.compaction_off_words().is_none());
    }

    /// A mode Claude stated replaces the posture and only its own
    /// permission words, and no other harness's mode maps: each row is the
    /// harness, the mode, the recorded words, and the posture and words a
    /// successor takes.
    #[test]
    fn a_stated_mode_replaces_only_the_harness_permission_words() {
        use crate::launch::Permission::{Bypass, Native};
        let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        type Case<'a> = (
            Harness,
            &'a str,
            &'a [&'a str],
            std::result::Result<(crate::launch::Permission, Vec<String>), &'static str>,
        );
        let cases: [Case; 7] = [
            (
                Harness::Claude,
                "plan",
                &["--dangerously-skip-permissions"],
                Ok((Native, words(&["--permission-mode", "plan"]))),
            ),
            (
                Harness::Claude,
                "bypassPermissions",
                &["--permission-mode", "plan"],
                Ok((Bypass, Vec::new())),
            ),
            (
                Harness::Claude,
                "default",
                &["--permission-mode=dontAsk", "--verbose"],
                Ok((
                    Native,
                    words(&["--verbose", "--permission-mode", "default"]),
                )),
            ),
            (
                Harness::Claude,
                "acceptEdits",
                &["--permission-mode=bypassPermissions"],
                Ok((Native, words(&["--permission-mode", "acceptEdits"]))),
            ),
            (Harness::Claude, "yolo", &[], Err("mode-unknown")),
            (
                Harness::Copilot,
                "bypassPermissions",
                &["--allow-all"],
                Err("mode-unknown"),
            ),
            (
                Harness::Codex,
                "bypassPermissions",
                &["-a", "untrusted"],
                Err("mode-unknown"),
            ),
        ];
        for (harness, mode, recorded, expected) in cases {
            assert_eq!(
                harness.reported_posture(mode, &words(recorded)),
                expected,
                "{harness:?} {mode} {recorded:?}"
            );
        }
    }
}
