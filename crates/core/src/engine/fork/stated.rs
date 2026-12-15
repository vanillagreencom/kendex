//! What a rendered agent file says about itself, and what a fork would
//! change about it. Every harness writes tool access and the agent's
//! settings in its own keys, so both the file on disk and the file the
//! fork would render are read here, by one reader, and compared. Reading
//! them the same way is what makes each harness's own rules — Claude's
//! fleet denies, Pi's delegation set — count on both sides rather than
//! read as a difference.

use crate::manifest::FrontmatterOverrides;
use crate::model::HarnessId;
use crate::render::permission::{Access, Widened};

/// The one value an override can state that means "no effort at all": the
/// renderers filter it out rather than writing it.
const NO_EFFORT: &str = "none";
pub(super) const LEGACY_CLAUDE_QUESTION_DENY: &str = "AskUserQuestion";

pub(super) fn carry_settings(
    harness: HarnessId,
    on_disk: &Stated,
    after: &Stated,
    recorded: Option<&Stated>,
    pi_denies: bool,
) -> Result<FrontmatterOverrides, String> {
    if let Some(problem) = dropped(on_disk, after, harness, pi_denies) {
        return Err(problem);
    }
    let clears_color = harness == HarnessId::Pi
        && on_disk.color.is_none()
        && recorded.is_some_and(|recorded| recorded.color.is_some());
    let cleared = uncleared(
        harness,
        on_disk,
        after,
        recorded.unwrap_or(after),
        clears_color,
    );
    if !cleared.is_empty() {
        if harness == HarnessId::Pi && recorded.is_none() {
            return Err(format!(
                "its omitted Pi settings ({}) because Kendex could not verify the previous render",
                cleared.join(", ")
            ));
        }
        return Err(format!(
            "the {} setting{} deleted from its {} file: {}",
            cleared.len(),
            if cleared.len() == 1 { "" } else { "s" },
            harness.display_name(),
            cleared.join(", ")
        ));
    }
    let mut edits = carried_edits(on_disk, after, recorded);
    if clears_color {
        edits.color = Some(String::new());
    }
    edits.pane = match on_disk.pane {
        Pane::Other => return Err("the pane setting its Pi file states. Keep a copy of the edits and use a boolean `pane` setting".to_string()),
        Pane::Alias(value) => Some(value),
        Pane::Native(false) => Some(false),
        Pane::Native(true) if recorded.is_none() && !after.pane.enabled() => {
            return Err("the pane setting its Pi file states because Kendex could not verify the previous render. Keep a copy of the edits and re-create the agent from its source".to_string());
        }
        Pane::Native(true) => recorded.filter(|old| !old.pane.enabled()).map(|_| true),
        Pane::Omitted => recorded.filter(|old| on_disk.frontmatter && old.pane.enabled()).map(|_| false),
    };
    Ok(edits)
}

/// What the fork would give the agent back that the rendering on disk
/// keeps from it, said in the words the refusal prints. `None` is the
/// answer that lets the fork run.
///
/// Both sides are read out of a rendered file by the same reader: the
/// fork's side is generated here from what it will actually hold, so the
/// harness's own deny rules — Claude's fleet denies, Pi's delegation set —
/// count on both sides and never read as a difference.
fn dropped(
    on_disk: &Stated,
    after: &Stated,
    harness: HarnessId,
    pi_denies: bool,
) -> Option<String> {
    let given_back = match (after.access.widened_over(&on_disk.access), pi_denies) {
        // The file states an allowlist and the fork would state none, so
        // what comes back is every tool the harness offers — a set no
        // reading of either file can name.
        (Widened::PastAnAllowlist(kept), _) => {
            return Some(format!(
                "the tool allowlist its {} file states: {}",
                harness.display_name(),
                kept.join(", ")
            ));
        }
        (Widened::Tools(tools), false) => tools,
        (Widened::No, false) => Vec::new(),
        // Pi can distinguish names the shared access comparison folds together.
        (Widened::No | Widened::Tools(_), true) => on_disk
            .access
            .deny
            .iter()
            .filter(|tool| {
                let name = crate::render::agent::pi::normalize(tool);
                !after
                    .access
                    .deny
                    .iter()
                    .any(|kept| crate::render::agent::pi::normalize(kept) == name)
            })
            .cloned()
            .collect(),
    };
    // A hook the person put in the file gates tool use from inside it, and
    // no override table holds one — a hook is a `[[custom-hooks]]` entry
    // with a selector, not a field. One the fork would not run again is a
    // restriction it cannot carry.
    let ungated: Vec<String> = on_disk
        .hooks
        .iter()
        .filter(|gate| !after.hooks.contains(gate))
        .map(Gate::shown)
        .collect();
    if !ungated.is_empty() {
        return Some(format!(
            "the {} gate{} its {} file sets on tool use: {}",
            ungated.len(),
            if ungated.len() == 1 { "" } else { "s" },
            harness.display_name(),
            ungated.join(", ")
        ));
    }
    (!given_back.is_empty()).then(|| {
        format!(
            "the {} tool{} its {} file keeps from it: {}",
            given_back.len(),
            if given_back.len() == 1 { "" } else { "s" },
            harness.display_name(),
            given_back.join(", ")
        )
    })
}

/// What one rendered agent file states in the keys a fork has to answer
/// for: its tool access, and the settings a fork can hand back as an
/// override. `allow` is `None` where the file names no allowlist, which
/// every harness reads as its own default rather than as nothing allowed.
#[derive(Default)]
pub(super) struct Stated {
    /// Whether this file is still the harness's own rendering rather than
    /// a document the person wrote over the top of it.
    rendering: bool,
    frontmatter: bool,
    /// The tool policy the file states, read into the type a derived
    /// policy uses, so one comparison answers both.
    access: Access,
    /// Pi's delegation list: which child agents this one may invoke. An
    /// allowlist like `tools`, in a key only Pi writes.
    pub(super) subagents: Option<Vec<String>>,
    /// Every gate the file's own hook block sets. Claude gates tool use on
    /// these from inside the agent file, so one stated here and not in the
    /// fork's rendering is a gate the fork drops.
    hooks: Vec<Gate>,
    color: Option<String>,
    effort: Option<String>,
    model: Option<String>,
    isolation: Option<String>,
    memory: Option<String>,
    background: Option<bool>,
    pane: Pane,
}

#[derive(Clone, Copy, Default)]
enum Pane {
    #[default]
    Omitted,
    Native(bool),
    Alias(bool),
    Other,
}

impl Pane {
    fn enabled(&self) -> bool {
        matches!(self, Self::Native(true) | Self::Alias(true))
    }

    fn from_pi(map: &crate::frontmatter::Map) -> Self {
        use crate::frontmatter::Value;
        // pi-agents-tmux's agents.ts reads pane ?? persistentPane, then
        // normalizes booleans and strings. This reader erases YAML scalar
        // types, so it cannot tell numeric 1 from the string "1".
        let value = match map.get("pane") {
            None | Some(Value::Null) => map.get("persistentPane"),
            Some(value) => {
                return match value
                    .as_str()
                    .map(|word| word.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("true") => Self::Native(true),
                    Some("false") => Self::Native(false),
                    word => Self::alias(word),
                };
            }
        };
        match value {
            None | Some(Value::Null) => Self::Omitted,
            Some(value) => Self::alias(
                value
                    .as_str()
                    .map(|word| word.trim().to_ascii_lowercase())
                    .as_deref(),
            ),
        }
    }

    fn alias(word: Option<&str>) -> Self {
        match word {
            Some("true" | "yes" | "pane") => Self::Alias(true),
            Some("false" | "no" | "0") => Self::Alias(false),
            _ => Self::Other,
        }
    }
}

impl Stated {
    // Matching the old render cannot establish who authored a deny.
    // Keep it if the edit still states it with the same spelling.
    pub(super) fn retained_deny_overrides(&self, recorded: Option<&Self>) -> FrontmatterOverrides {
        let deny_tools = recorded
            .map(|recorded| {
                self.access
                    .deny
                    .iter()
                    .filter(|tool| recorded.access.deny.contains(tool))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|denies| !denies.is_empty());
        FrontmatterOverrides {
            deny_tools,
            ..FrontmatterOverrides::default()
        }
    }

    pub(super) fn has_legacy_deny(&self, harness: HarnessId) -> bool {
        let old = match harness {
            HarnessId::Claude => &[LEGACY_CLAUDE_QUESTION_DENY][..],
            HarnessId::Pi => crate::render::agent::pi::LEGACY_IMPLICIT_DENIES,
            HarnessId::Gemini
            | HarnessId::Antigravity
            | HarnessId::Codex
            | HarnessId::Copilot
            | HarnessId::Cursor
            | HarnessId::Opencode => &[],
        };
        self.access.deny.iter().any(|tool| {
            let tool = crate::render::permission::normalize(tool);
            old.iter()
                .any(|name| crate::render::permission::normalize(name) == tool)
        })
    }

    pub(super) fn forget_generated_denies(&mut self, recorded: &Self, generated: &[&str]) {
        for tool in generated {
            if recorded.access.deny.iter().any(|deny| deny == tool)
                && let Some(index) = self.access.deny.iter().position(|deny| deny == tool)
            {
                self.access.deny.remove(index);
            }
        }
    }
}

/// What the file states, or why it could not be read. The one reading
/// that is no failure is a file opening no frontmatter block at all: it
/// states nothing, and a person who replaced the whole rendering with
/// prose took no tools away. A block that opens and never ends is the
/// other answer [`crate::frontmatter::split`] reports the same error for,
/// and it is frontmatter that will not read — whatever it restricts cannot
/// be proven carried, so the caller refuses on it.
pub(super) fn stated(harness: HarnessId, text: &str) -> std::result::Result<Stated, String> {
    let (allow_key, deny_key) = permission_keys(harness);
    let yaml = match crate::frontmatter::split(text) {
        Ok((yaml, _)) => yaml,
        Err(problem) => match crate::frontmatter::opens(text) {
            true => return Err(problem),
            false => return Ok(Stated::default()),
        },
    };
    let parsed = crate::frontmatter::parse_tolerant(yaml)?;
    let scalar = |key: &str| {
        if !carries(harness, key) {
            return None;
        }
        parsed
            .map
            .get(key)
            .and_then(crate::frontmatter::Value::as_str)
            .map(|text| text.trim().to_owned())
    };
    Ok(Stated {
        rendering: is_rendering(harness, &parsed.map),
        frontmatter: true,
        access: Access {
            allow: allow_key.and_then(|key| parsed.map.string_list(key)),
            deny: deny_key
                .and_then(|key| parsed.map.string_list(key))
                .unwrap_or_default(),
        },
        subagents: (harness == HarnessId::Pi)
            .then(|| parsed.map.string_list("allowed-subagents"))
            .flatten(),
        hooks: match parsed.map.get("hooks") {
            Some(block) => gates(block),
            None => Vec::new(),
        },
        color: scalar("color"),
        effort: scalar("effort"),
        model: scalar("model"),
        isolation: scalar("isolation"),
        memory: scalar("memory"),
        background: scalar("background").and_then(|value| value.parse().ok()),
        pane: if harness == HarnessId::Pi {
            Pane::from_pi(&parsed.map)
        } else {
            Pane::Omitted
        },
    })
}

/// One gate a hook block sets: the scope it applies to and the command it
/// runs there. All three parts identify it. A matcher widened from `Bash`
/// to `*`, or an event moved from `PostToolUse` to `PreToolUse`, is a
/// different gate under the same command, and reading only the command
/// calls the two the same and lets the stricter one be discarded.
#[derive(PartialEq)]
struct Gate {
    event: String,
    matcher: String,
    command: String,
}

impl Gate {
    /// How the refusal names it.
    fn shown(&self) -> String {
        format!(
            "{} on {} running {}",
            self.event, self.matcher, self.command
        )
    }
}

/// The gates a hook block sets, read as the block's own shape: an event,
/// the matchers under it, and the commands under each.
fn gates(value: &crate::frontmatter::Value) -> Vec<Gate> {
    use crate::frontmatter::Value;
    let Value::Map(events) = value else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (event, by_matcher) in events.entries() {
        let Value::Map(matchers) = by_matcher else {
            continue;
        };
        for (matcher, entries) in matchers.entries() {
            out.extend(commands(entries).into_iter().map(|command| Gate {
                event: event.to_owned(),
                matcher: matcher.to_owned(),
                command,
            }));
        }
    }
    out
}

/// Every `command:` under one matcher, at whatever depth the entries nest
/// them. Read by key rather than by shape: what matters is which commands
/// would run, not how the harness spells the list.
fn commands(value: &crate::frontmatter::Value) -> Vec<String> {
    use crate::frontmatter::Value;
    match value {
        Value::Map(map) => map
            .entries()
            .flat_map(|(key, value)| match (key, value.as_str()) {
                ("command", Some(command)) => vec![command.trim().to_owned()],
                _ => commands(value),
            })
            .collect(),
        Value::List(items) => items.iter().flat_map(commands).collect(),
        _ => Vec::new(),
    }
}

/// The markers used to recognize renderings whose deletion checks rely
/// on a surviving native field. Pi uses the recorded render instead.
fn is_rendering(harness: HarnessId, map: &crate::frontmatter::Map) -> bool {
    let marks: &[&str] = match harness {
        HarnessId::Claude => &["disallowedTools", "background"],
        HarnessId::Gemini => &["kind"],
        HarnessId::Antigravity => &["subagent"],
        HarnessId::Codex
        | HarnessId::Copilot
        | HarnessId::Cursor
        | HarnessId::Opencode
        | HarnessId::Pi => &[],
    };
    marks.iter().any(|key| map.get(key).is_some())
}

/// Whether this harness writes the setting in the person's own word, so
/// handing the same word back as an `[agent-frontmatter]` override renders
/// the same file again. Gemini writes neither colour nor effort. Pi writes
/// its effort as an `effort` key, so that carries. Its model is not read
/// back because a pinned id carries the effort as a suffix too. An absent
/// `pane` and `pane: false` both leave the agent off the pane.
fn carries(harness: HarnessId, key: &str) -> bool {
    matches!(
        (harness, key),
        (
            HarnessId::Claude,
            "color" | "effort" | "model" | "isolation" | "memory" | "background"
        ) | (HarnessId::Gemini | HarnessId::Antigravity, "model")
            | (HarnessId::Pi, "color" | "effort")
    )
}

/// The person's own edits to those settings, as overrides for this
/// harness. A value the fork already renders is not an edit and gets no
/// entry: an override written on every fork would bury the ones that mean
/// something.
fn carried_edits(
    on_disk: &Stated,
    after: &Stated,
    recorded: Option<&Stated>,
) -> FrontmatterOverrides {
    let baseline = recorded.unwrap_or(after);
    let kept = |stated: &Option<String>, previous: &Option<String>| {
        stated.clone().filter(|_| stated != previous)
    };
    FrontmatterOverrides {
        color: kept(&on_disk.color, &baseline.color),
        // Every renderer reads `none` as an explicit clearing of effort.
        effort: match (&on_disk.effort, &baseline.effort) {
            (None, Some(_)) => Some(NO_EFFORT.to_owned()),
            (stated, rendered) => kept(stated, rendered),
        },
        model: kept(&on_disk.model, &baseline.model),
        isolation: kept(&on_disk.isolation, &baseline.isolation),
        memory: kept(&on_disk.memory, &baseline.memory),
        background: on_disk
            .background
            .filter(|_| on_disk.background != baseline.background),
        // Compare against what the edit actually removed. Comparing to
        // today's empty list could restore the removed target when it returns.
        allowed_subagents: match (&on_disk.subagents, &recorded.unwrap_or(after).subagents) {
            (None, Some(_)) => Some(Vec::new()),
            (Some(stated), rendered) => (Some(stated) != rendered.as_ref()).then(|| stated.clone()),
            (None, None) => None,
        },
        ..FrontmatterOverrides::default()
    }
}

/// The settings the person deleted from the generated file that no
/// override can state as deleted, so the fork would put the publisher's
/// value back. Naming them is a refusal, the same as a tool restriction
/// the fork cannot carry: a deletion is the restrictive direction of the
/// very edit a fork exists to keep.
fn uncleared(
    harness: HarnessId,
    on_disk: &Stated,
    after: &Stated,
    recorded: &Stated,
    clears_color: bool,
) -> Vec<&'static str> {
    // Pi can lose every native marker in a single edit. Without a verified
    // render, the prospective settings bound what the fork could restore.
    if harness != HarnessId::Pi && !on_disk.rendering {
        return Vec::new();
    }
    let deleted =
        |stated: &Option<String>, rendered: &Option<String>, previous: &Option<String>| {
            stated.is_none() && previous.is_some() && rendered.is_some()
        };
    let mut lost = Vec::new();
    for (key, gone) in [
        (
            "color",
            !clears_color && deleted(&on_disk.color, &after.color, &recorded.color),
        ),
        (
            "model",
            deleted(&on_disk.model, &after.model, &recorded.model),
        ),
        (
            "isolation",
            deleted(&on_disk.isolation, &after.isolation, &recorded.isolation),
        ),
        (
            "memory",
            deleted(&on_disk.memory, &after.memory, &recorded.memory),
        ),
        (
            "background",
            on_disk.background.is_none()
                && recorded.background.is_some()
                && after.background.is_some(),
        ),
    ] {
        if gone {
            lost.push(key);
        }
    }
    lost
}

/// The frontmatter keys a harness states tool access in: an allowlist, a
/// deny list, or both. The four that state neither are the four a fork
/// cannot capture from, turned away by `forkable_harness` before this.
fn permission_keys(harness: HarnessId) -> (Option<&'static str>, Option<&'static str>) {
    match harness {
        HarnessId::Claude => (Some("tools"), Some("disallowedTools")),
        HarnessId::Gemini | HarnessId::Antigravity => (Some("tools"), None),
        HarnessId::Pi => (None, Some("deny-tools")),
        HarnessId::Codex | HarnessId::Copilot | HarnessId::Cursor | HarnessId::Opencode => {
            (None, None)
        }
    }
}
