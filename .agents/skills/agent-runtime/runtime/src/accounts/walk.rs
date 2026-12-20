//! The preference walk: the entries of the caller's preference (a lane) or
//! `AGENT_RUNTIME_CONTROLLER_PREFERENCE` (an overseer's session) in the setting's
//! order, each entry's model classified through `kendex tier-model` and
//! its account asked of the accounts judge. The first ordinary account
//! wins, with a paced choice held for fallback. Every passed-over entry is in the reply with the
//! judge's word. The walk decides nothing the judge owns: the exclusion,
//! the retirement, the wall and the seat are the judge's words, and the
//! permission posture an entry may cross to is agent-runtime's table.

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use crate::harness::{Harness, PermissionMeaning};
use crate::host::{self, Place};
use crate::launch::Permission;
use serde_json::{Value, json};

use super::{Env, Judged, PACED, Pace, PickAnswer, PickRequest};
use crate::accounts;
use crate::error::{Error, Result};
use crate::settings::LaunchSettings;

const CLASSIFY_BOUND: Duration = Duration::from_secs(60);
const LOCAL: &str = "local";

enum Deferred {
    Paced(Pace, WalkAnswer),
    Unmeasured(WalkAnswer),
}
/// What the walk hands `kendex tier-model` for a class-only read or an
/// implicit Codex or Copilot selection: no account has been picked yet.
const CLASSIFY_CONTEXT: &str = r#"{"protocol":"model-resolution-v1","harness":"HARNESS","account":"unpicked","host":"unpicked","providers":[],"currentProvider":null,"models":{"tag":"unsupported","source":"orch-launch"},"default":{"tag":"native-default"},"capacity":[],"rejected":[]}"#;

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    crate::Error::refused(key, fields)
}

/// Whose preference is walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// A lane: the caller's preference, the launcher's bound, a named lane
    /// judged for every entry, the `:last` hold.
    Lane,
    /// An overseer's session: `AGENT_RUNTIME_CONTROLLER_PREFERENCE`, seats judged as
    /// ordinary accounts, the headroom trigger as the bound, a Codex or
    /// Copilot entry held to its account's binding bucket too (the
    /// overseer's own mark reads that bucket), the caller's entry last.
    Overseer,
}

/// The predecessor's own entry, walked after the setting's entries: its
/// harness swept with no model named, or its own lane kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub harness: Harness,
    pub lane: Option<String>,
    /// The model the successor runs; `None` is the harness's default.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The model the caller's account is judged on.
    pub pick_model: Option<String>,
    /// Keep the caller's own lane without a pick.
    pub keep: bool,
}

/// The session the walk is asked for, whose permission posture an entry
/// of another harness must be able to take: no words means the harness's
/// own row answers (a judgement handed no launch words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub harness: Harness,
    pub flags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkRequest {
    pub scope: Scope,
    /// The preference text in place of the setting's (a context mark walks
    /// none of the setting's entries).
    pub preference: Option<String>,
    /// A named lane every entry is judged on (a directory or a listed
    /// alias).
    pub lane: Option<String>,
    pub exclude: Vec<String>,
    pub max_pct: Option<u32>,
    pub min_headroom_pct: Option<u32>,
    pub source: Option<Source>,
    pub caller: Option<Caller>,
    /// An overseer's walk at a mark: where no entry finds room, the walk
    /// takes one account nothing measured, the caller's own lane where the
    /// request leaves it in and the judge still reads it unmeasured, else
    /// an account an entry's choice kept as its fallback, one whose usage
    /// query was refused with a 429, whose stored login reads held and
    /// whose 5-hour window is not spent. A certain wall is the alternative,
    /// and a failed attempt leaves the predecessor in control.
    pub keep_unmeasured: bool,
}

/// One preference entry as written, its mark stripped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub text: String,
    pub harness: Harness,
    pub host: Option<String>,
    /// The model field: a class, a model the harness's `--model` takes,
    /// empty for its native default, a count for a numeric entry.
    pub model: String,
    pub effort: String,
    pub numeric: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Preference {
    pub entries: Vec<Entry>,
    /// The final entry carried the `:last` mark.
    pub last_choice: bool,
}

fn all(text: &str, ok: impl Fn(char) -> bool) -> bool {
    !text.is_empty() && text.chars().all(ok)
}

fn model_word(text: &str) -> bool {
    text.is_empty()
        || (text.starts_with(|c: char| c.is_ascii_lowercase())
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-'))
}

fn pi_model(text: &str) -> bool {
    let Some((provider, id)) = text.split_once('/') else {
        return false;
    };
    provider.starts_with(|c: char| c.is_ascii_lowercase())
        && provider
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || c == '.'
                || c == '_'
                || c == '/'
                || c == '-'
        })
}

fn count_word(text: &str) -> bool {
    text.starts_with(|c: char| ('1'..='9').contains(&c)) && all(text, |c| c.is_ascii_digit())
}

impl Preference {
    /// The setting's `harness[@host]:model:effort` entries, comma-separated;
    /// in a lane's walk the final entry alone may end in `:last` and an
    /// entry may name its host. The first entry the grammar refuses.
    pub fn parse(text: &str, scope: Scope) -> std::result::Result<Preference, String> {
        let mut preference = Preference::default();
        if text.is_empty() {
            return Ok(preference);
        }
        let written: Vec<&str> = text.split(',').collect();
        for (i, raw) in written.iter().enumerate() {
            let refuse = || Err((*raw).to_owned());
            let mut entry = *raw;
            // Three colons: an entry has two, so `claude:opus:last` stays an
            // effort word and is never read as the mark.
            if scope == Scope::Lane
                && entry.matches(':').count() >= 3
                && let Some(marked) = entry.strip_suffix(":last")
            {
                if i + 1 != written.len() {
                    return refuse();
                }
                entry = marked;
                preference.last_choice = true;
            }
            let fields: Vec<&str> = entry.split(':').collect();
            let [head, model, effort] = fields[..] else {
                return refuse();
            };
            let (harness, host) = match head.split_once('@') {
                Some((harness, host)) => {
                    if scope != Scope::Lane
                        || !all(host, |c| c.is_ascii_alphanumeric() || "_./~-".contains(c))
                    {
                        return refuse();
                    }
                    (harness, Some(host.to_owned()))
                }
                None => (head, None),
            };
            let Some(harness) = Harness::parse(harness) else {
                return refuse();
            };
            let numeric =
                host.is_none() && count_word(model) && all(effort, |c| c.is_ascii_lowercase());
            let named = all(effort, |c| c.is_ascii_lowercase())
                && match harness {
                    Harness::Claude | Harness::Codex | Harness::Copilot => model_word(model),
                    Harness::Pi => pi_model(model),
                };
            if !numeric && !named {
                return refuse();
            }
            preference.entries.push(Entry {
                text: entry.to_owned(),
                harness,
                host,
                model: model.to_owned(),
                effort: effort.to_owned(),
                numeric,
            });
        }
        Ok(preference)
    }
}

/// `kendex tier-model`'s answer for one word.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Classified {
    /// The model the launch runs: a managed Claude alias, a selector for
    /// an operator's class or family, or the exact word as written.
    /// An implicit Codex or Copilot class has no selected model yet.
    model: String,
    class: Option<String>,
    warning: Option<String>,
    /// Claude's answer named an old exact id.
    old_id: bool,
    class_skip: Option<ClassSkip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClassSkip {
    Unverified,
    IncompatibleOverride,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModelRead {
    OperatorChoice,
    ImplicitChoice,
    ClassOnly,
}

fn model_answer(out: &Output) -> std::result::Result<Value, String> {
    let stdout = host::stdout_text(out);
    let text = format!("{stdout}{}", host::stderr_text(out));
    if !out.status.success() {
        return Err(text.trim().to_owned());
    }
    let answer: Value =
        serde_json::from_str(&stdout).map_err(|e| format!("{}\n{e}", text.trim()))?;
    if answer["protocol"] != "model-resolution-v1" || !answer["request"]["tag"].is_string() {
        return Err(format!("{}\nno model-resolution answer", text.trim()));
    }
    Ok(answer)
}

fn model_diagnostic(answer: &Value, code: &str) -> bool {
    answer["resolution"]["diagnostics"]
        .as_array()
        .is_some_and(|diagnostics| {
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["code"] == code)
        })
}

fn selector_hint(out: &Output) -> std::result::Result<Option<Value>, String> {
    // Released CLIs without the flag reject this otherwise valid argv
    // with the usage exit and no protocol answer.
    if out.status.code() == Some(2) && out.stdout.is_empty() {
        return Ok(None);
    }
    model_answer(out).map(Some)
}

fn native_selector(answer: &Value) -> std::result::Result<&str, String> {
    answer["resolution"]["native_selector"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("model selector is missing: {answer}"))
}

/// Resolve `word` through `kendex tier-model`. An operator's launch
/// preference may use a table selector before an account has been picked.
/// The unsupported-list context keeps implicit native choices subject to
/// the model availability rule.
#[allow(
    clippy::disallowed_methods,
    reason = "the walk reads kendex's model resolution through the accounts runner"
)]
fn classify(
    harness: Harness,
    word: &str,
    purpose: ModelRead,
) -> std::result::Result<Classified, String> {
    if word.is_empty() || (harness == Harness::Pi && purpose != ModelRead::OperatorChoice) {
        return Ok(Classified {
            model: word.to_owned(),
            ..Classified::default()
        });
    }
    let (bare, window) = match word
        .strip_suffix("[1m]")
        .or_else(|| word.strip_suffix("[1M]"))
    {
        Some(bare) => (bare, &word[bare.len()..]),
        None => (word, ""),
    };
    let managed = harness == Harness::Claude && purpose != ModelRead::ClassOnly;
    let context = CLASSIFY_CONTEXT.replace("HARNESS", harness.name());
    let context_args = ["--runtime-context-json", context.as_str()];
    let ordinary_args: &[&str] = if managed { &[] } else { &context_args };
    let run = |model: &str, options: &[&str]| {
        let mut args = vec!["tier-model", harness.name(), "--model", model, "--json"];
        args.extend_from_slice(options);
        host::run_tagged_in(
            accounts::TAG,
            "kendex",
            Path::new("kendex"),
            "tier-model",
            &args,
            Place {
                cwd: None,
                env: &[],
            },
            CLASSIFY_BOUND,
        )
        .map_err(|e| e.to_string())
    };
    let hint = |model| {
        let Some(answer) = selector_hint(&run(model, &["--selector-hint"])?)? else {
            return Ok(None);
        };
        if answer["harness"] != harness.name() {
            return Err(format!("invalid model selector hint: {answer}"));
        }
        Ok(Some(answer))
    };
    if harness == Harness::Pi {
        let model = match hint(word)? {
            Some(answer) if answer["resolution"]["tag"] == "native-alias" => {
                native_selector(&answer)?.to_owned()
            }
            Some(answer) => return Err(format!("invalid model selector hint: {answer}")),
            None => word.to_owned(),
        };
        return Ok(Classified {
            model,
            ..Classified::default()
        });
    }
    let mut answer = model_answer(&run(bare, ordinary_args)?)?;
    if answer["request"]["tag"] != "class" {
        return Ok(Classified {
            model: word.to_owned(),
            old_id: harness == Harness::Claude && model_diagnostic(&answer, "old-id"),
            ..Classified::default()
        });
    }
    let unverified = !managed
        && answer["resolution"]["tag"] == "harness-default"
        && model_diagnostic(&answer, "model-availability-unknown");
    let mut class_skip = unverified.then_some(ClassSkip::Unverified);
    let mut selected = managed;
    if unverified
        && purpose == ModelRead::OperatorChoice
        && matches!(harness, Harness::Codex | Harness::Copilot)
    {
        let hint = if harness == Harness::Copilot {
            // Qualified Claude family hints select a release. Older
            // engines echo that qualified input as an exact pin.
            let qualified = format!("copilot:{bare}");
            match hint(&qualified)? {
                Some(answer)
                    if answer["request"]["tag"] == "exact"
                        && answer["request"]["selector"] == qualified
                        && answer["resolution"]["tag"] == "native-alias" =>
                {
                    let selector = native_selector(&answer)?;
                    if selector != qualified {
                        return Ok(Classified {
                            model: format!("{selector}{window}"),
                            ..Classified::default()
                        });
                    }
                    hint(bare)?
                }
                answer => answer,
            }
        } else {
            hint(bare)?
        };
        if let Some(hint) = hint {
            let resolution = &hint["resolution"];
            let deferred = resolution["tag"] == "deferred-class"
                && resolution["class"] == answer["request"]["class"]
                && resolution
                    .get("native_selector")
                    .is_some_and(Value::is_null)
                && model_diagnostic(&hint, "incompatible-class-override");
            if hint["request"] != answer["request"]
                || (resolution["tag"] != "native-alias" && !deferred)
            {
                return Err(format!("invalid model selector hint: {hint}"));
            }
            answer = hint;
            selected = !deferred;
            class_skip = deferred.then_some(ClassSkip::IncompatibleOverride);
        }
    }
    let model = if selected {
        format!("{}{window}", native_selector(&answer)?)
    } else {
        String::new()
    };
    Ok(Classified {
        model,
        class: answer["request"]["class"].as_str().map(str::to_owned),
        warning: answer["warning"]
            .as_str()
            .filter(|w| !w.is_empty())
            .map(str::to_owned),
        old_id: false,
        class_skip,
    })
}

/// One entry resolved for its walk: the model its launch runs and the
/// model its pick is judged on, the class, kendex's warning, and the
/// deprecation it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
struct Resolved {
    model: String,
    class: Option<String>,
    warning: Option<String>,
    deprecated: Option<Value>,
    /// A numeric entry running the caller's own model, spelled for the
    /// caller's harness.
    callers_model: bool,
    class_skip: Option<ClassSkip>,
}

/// The legacy class for a numeric entry with no caller model. Codex still
/// needs availability evidence for this implicit choice.
fn default_class(harness: Harness) -> Option<&'static str> {
    match harness {
        Harness::Claude | Harness::Codex => Some("standard"),
        Harness::Copilot | Harness::Pi => None,
    }
}

fn resolve(entry: &Entry, caller_model: &str) -> std::result::Result<Resolved, String> {
    if !entry.numeric {
        let read = classify(entry.harness, &entry.model, ModelRead::OperatorChoice)?;
        return Ok(Resolved {
            model: read.model,
            class: read.class,
            warning: read.warning,
            deprecated: read
                .old_id
                .then(|| json!({"entry": entry.text, "form": "model-class"})),
            callers_model: false,
            class_skip: read.class_skip,
        });
    }
    let form = "harness:model:effort";
    if caller_model.is_empty()
        && let Some(class) = default_class(entry.harness)
    {
        let read = classify(entry.harness, class, ModelRead::ImplicitChoice)?;
        return Ok(Resolved {
            model: read.model,
            class: read.class,
            warning: read.warning,
            deprecated: Some(json!({
                "entry": entry.text, "form": form,
                "replacement": format!("{}:{class}:{}", entry.harness, entry.effort),
            })),
            callers_model: false,
            class_skip: read.class_skip,
        });
    }
    let read = classify(entry.harness, caller_model, ModelRead::ClassOnly)?;
    let replacement = if caller_model.is_empty() || read.old_id {
        Value::Null
    } else {
        Value::from(format!(
            "{}:{}:{}",
            entry.harness,
            read.class.as_deref().unwrap_or(caller_model),
            entry.effort
        ))
    };
    Ok(Resolved {
        model: caller_model.to_owned(),
        class: if read.old_id { None } else { read.class },
        warning: None,
        deprecated: Some(json!({
            "entry": entry.text, "form": form, "replacement": replacement,
            "model": if caller_model.is_empty() { "harness-default" } else { caller_model },
        })),
        callers_model: !caller_model.is_empty(),
        class_skip: None,
    })
}

/// Whether `words` carry exactly one permission posture of `source` and it
/// is a full bypass: the one posture another harness's launch can take as
/// its own. A second posture word, or a permission flag with a value the
/// table does not name, is a posture nobody translates. The spelling match
/// is `Harness::permission_word_in`'s, asked one word at a time (a window
/// of two for the `FLAG VALUE` form, which its answer spells with a space).
fn transferable(source: Harness, words: &[String]) -> bool {
    let (mut postures, mut bypass) = (0, 0);
    let mut i = 0;
    while i < words.len() {
        let one = source.permission_word_in(&words[i..=i]);
        let two = one.is_none().then(|| {
            source
                .permission_word_in(&words[i..(i + 2).min(words.len())])
                .filter(|(spelling, _)| spelling.contains(' '))
        });
        match one.or(two.flatten()) {
            Some((spelling, meaning)) => {
                postures += 1;
                if meaning == PermissionMeaning::FullBypass {
                    bypass += 1;
                }
                i += spelling.split(' ').count();
            }
            None => {
                let word = words[i].as_str();
                if source.permission_spellings().iter().any(|(spelling, _)| {
                    spelling.split_once('=').is_some_and(|(flag, _)| {
                        word == flag || word.starts_with(&format!("{flag}="))
                    })
                }) {
                    postures += 1;
                }
                i += 1;
            }
        }
    }
    postures == 1 && bypass == 1
}

/// Why an entry was passed over without a pick.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Skip {
    PermissionUnwritable,
    PermissionUntransferable,
}

/// A first launch needs a bypass spelling. A numeric entry stays on its
/// source harness because its model is spelled for that CLI. For a
/// controller succession, the fleet's cross-harness posture takes
/// precedence. Without that policy, the source's recorded posture decides.
fn permitted(
    scope: Scope,
    target: Harness,
    callers_model: bool,
    source: Option<&Source>,
    policy: Option<Permission>,
) -> std::result::Result<Option<Permission>, Skip> {
    let target_word = !target.bypass_words().is_empty();
    let Some(source) = source else {
        return if target_word {
            Ok(None)
        } else {
            Err(Skip::PermissionUnwritable)
        };
    };
    if source.harness == target {
        return Ok(None);
    }
    if callers_model {
        return Err(Skip::PermissionUntransferable);
    }
    if let Some(permission) = policy {
        return if permission == Permission::Bypass && target_word {
            Ok(Some(permission))
        } else {
            Err(Skip::PermissionUntransferable)
        };
    }
    let transfers = source
        .flags
        .as_ref()
        .is_some_and(|words| transferable(source.harness, words));
    if scope == Scope::Lane && !target_word && transfers {
        return Ok(None);
    }
    let allowed = target_word
        && match &source.flags {
            None => !source.harness.bypass_words().is_empty(),
            Some(_) => transfers,
        };
    if allowed {
        Ok((scope == Scope::Overseer).then_some(Permission::Bypass))
    } else {
        Err(Skip::PermissionUntransferable)
    }
}

/// The entry the walk chose.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    pub entry: String,
    pub harness: Harness,
    pub host: Option<String>,
    pub model: String,
    pub class: Option<String>,
    pub effort: String,
    pub pick_model: String,
    pub account: Option<String>,
    pub record: Option<Value>,
    pub warning: Option<String>,
    /// The launch kind the entry's host declares (`window`, `ssh`,
    /// `cloud-session`), where a lane's host was read.
    pub launch: Option<&'static str>,
    /// The fleet-authorized posture for a controller changing harness.
    pub cross_permission: Option<Permission>,
    /// The caller's own lane, kept without a pick.
    pub kept: bool,
    /// An account nothing measured, taken where no entry found room
    /// ([`WalkRequest::keep_unmeasured`]); its record carries
    /// `scope: unmeasured`.
    pub kept_unmeasured: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WalkAnswer {
    Lane(Box<Chosen>),
    /// Every entry passed over.
    None,
    /// The marked final entry held while an earlier entry has room at the
    /// full bound or was unread.
    Held {
        last_choice: String,
        room: Option<String>,
    },
}

/// The walk's answer with everything the caller prints: each skipped entry
/// with the judge's word, the counts, the unread entries, the deprecations.
#[derive(Debug, Clone, PartialEq)]
pub struct Walked {
    pub answer: WalkAnswer,
    pub walk: String,
    pub entries: usize,
    pub skipped: Vec<Value>,
    pub walled: u32,
    pub unmeasured: u32,
    pub unread: Vec<String>,
    pub deprecated: Vec<Value>,
}

impl Walked {
    pub fn reply(&self) -> Value {
        let (answer, chosen, last_choice, room) = match &self.answer {
            WalkAnswer::Lane(c) => {
                let env = c
                    .account
                    .as_ref()
                    .map(|dir| format!("{}={dir}", c.harness.account_var(Some(c.model.as_str()))));
                let launch = c.launch;
                let chosen = json!({
                    "entry": c.entry, "harness": c.harness, "host": c.host, "model": c.model,
                    "class": c.class, "effort": c.effort, "pick_model": c.pick_model,
                    "account": c.account, "env": env, "record": c.record, "warning": c.warning,
                    "launch": launch, "kept": c.kept, "kept_unmeasured": c.kept_unmeasured,
                });
                ("lane", chosen, Value::Null, Value::Null)
            }
            WalkAnswer::None => ("none", Value::Null, Value::Null, Value::Null),
            WalkAnswer::Held { last_choice, room } => (
                "held",
                Value::Null,
                Value::from(last_choice.as_str()),
                room.as_deref().map_or(Value::Null, Value::from),
            ),
        };
        json!({
            "answer": answer, "walk": self.walk, "entries": self.entries, "chosen": chosen,
            "skipped": self.skipped, "walled": self.walled, "unmeasured": self.unmeasured,
            "unread": self.unread, "last_choice": last_choice, "room": room,
            "deprecated": self.deprecated,
        })
    }
}

fn skip(entry: &str, reason: &str, lane: Option<&str>) -> Value {
    json!({"entry": entry, "reason": reason, "lane": lane})
}

/// `--lane` as the judge takes it: a path is a directory that must exist;
/// a bare word is a listed alias, else a directory of that name.
#[allow(
    clippy::disallowed_methods,
    reason = "the walk's read of a named lane's directory, three-valued through `metadata`; the alias through the judge's own roster read"
)]
fn named_lane(settings: &Env, lane: &str, now: u64) -> Result<String> {
    let unknown = |cause: &str| refused("lane-unknown", &[("lane", lane), ("cause", cause)]);
    let directory = |path: &str| match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(unknown("not-a-directory")),
        Err(e) => Err(unknown(&e.to_string())),
    };
    if lane.contains('/') {
        directory(lane)?;
        return Ok(lane.to_owned());
    }
    let roster = accounts::roster(settings, None, now).map_err(|cause| {
        refused(
            "account-unjudged",
            &[("cause", &format!("listing-unread {cause}"))],
        )
    })?;
    if let Some(row) = roster.rows.iter().find(|r| r.alias == lane) {
        return Ok(row.config_dir.clone());
    }
    directory(lane)?;
    Ok(lane.to_owned())
}

fn unjudged(entry: &str, step: &str, cause: &str) -> Error {
    refused(
        "account-unjudged",
        &[("entry", entry), ("step", step), ("cause", cause)],
    )
}

/// Where an entry is judged: under `host` (`None` this machine), with the
/// launch kind that host declares where a lane's host was read; or the
/// entry passed over, its host's launch kind taking no lane of it, or its
/// provider unread with the cause, since an entry a provider bills is never
/// judged from this machine's listing alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hosted {
    Judge {
        host: Option<String>,
        launch: Option<&'static str>,
    },
    Skip {
        host: String,
        launch: &'static str,
    },
    Unread {
        host: String,
        cause: String,
    },
}

/// What the walk asks of its caller per entry: where the entry is judged,
/// from the walk's scope, the entry's own host and its harness; and the
/// judge's answer for a request under that host. The caller's own command
/// reads this machine alone; orch's reads the fleet's provider and lanes.
pub struct Ground<'a> {
    pub host: &'a mut HostOf<'a>,
    pub pick: &'a mut PickUnder<'a>,
    /// A controller opener supplies its loaded launch policy.
    pub controller_launch: Option<&'a LaunchSettings>,
}

/// Where an entry is judged, from the walk's scope, the entry's own host
/// and its harness.
pub type HostOf<'a> = dyn FnMut(Scope, Option<&str>, Harness) -> Result<Hosted> + 'a;

/// The judge's answer for a request under a host.
pub type PickUnder<'a> = dyn FnMut(&PickRequest, Option<&str>) -> PickAnswer + 'a;

/// The walk over the preference, the caller's entry last where one is
/// named. Each entry's account is the judge's answer under the entry's
/// host; an answer the judge could not give ends the walk as a refusal, and
/// so does a walk that judged no entry because the entries it reached had
/// no evidence (a provider unread, a class no listed model verifies, an
/// account the judge could not judge): that is no answer of room, and
/// `none` would read as one.
pub fn walk(settings: &Env, ground: Ground, req: &WalkRequest, now: u64) -> Result<Walked> {
    walk_with_resolution(settings, ground, req, now, resolve)
}

fn walk_with_resolution(
    settings: &Env,
    ground: Ground,
    req: &WalkRequest,
    now: u64,
    resolve: impl Fn(&Entry, &str) -> std::result::Result<Resolved, String>,
) -> Result<Walked> {
    let accounts = settings.accounts.get()?;
    let text = req.preference.clone().unwrap_or_else(|| match req.scope {
        Scope::Lane => String::new(),
        Scope::Overseer => settings.controller_preference.to_owned(),
    });
    // An entry whose harness is none of the four names that harness and the
    // four beside the entry, so the reader is not left guessing which of its
    // fields the grammar refused.
    let preference = Preference::parse(&text, req.scope).map_err(|entry| {
        let head = entry.split([':', '@']).next().unwrap_or_default();
        let mut fields = vec![("entry".to_owned(), entry.clone())];
        if let Err(crate::Error::Refused { fields: named, .. }) = Harness::named(head) {
            fields.extend(named);
        }
        let fields: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        refused("preference-invalid", &fields)
    })?;
    let named = req
        .lane
        .as_deref()
        .map(|lane| named_lane(settings, lane, now))
        .transpose()?;
    let Ground {
        host: hosted,
        pick: judge,
        controller_launch,
    } = ground;
    let trigger = req
        .min_headroom_pct
        .unwrap_or(accounts.controller_headroom_pct);
    let caller_model = req
        .caller
        .as_ref()
        .and_then(|c| c.model.clone())
        .unwrap_or_default();
    let mut walked = Walked {
        answer: WalkAnswer::None,
        walk: text,
        entries: preference.entries.len(),
        skipped: Vec::new(),
        walled: 0,
        unmeasured: 0,
        unread: Vec::new(),
        deprecated: Vec::new(),
    };
    let mut room: Option<String> = None;
    let mut judged = false;
    let mut unread_hosts: Vec<(String, String)> = Vec::new();
    let mut unverified_classes: Vec<(String, String, &'static str)> = Vec::new();
    let mut unpicked = Vec::new();
    // A measured paced fallback takes precedence over an unmeasured account.
    // Among unmeasured accounts the caller's own still has first choice.
    let keep_unmeasured = req.scope == Scope::Overseer && req.keep_unmeasured;
    let mut own: Option<WalkAnswer> = None;
    let mut deferred = None;
    let last = preference.entries.len().saturating_sub(1);
    let caller = req.caller.iter().map(|c| Step::Caller(c.clone()));
    let steps = preference
        .entries
        .iter()
        .cloned()
        .map(Step::Entry)
        .chain(caller);
    for (i, step) in steps.enumerate() {
        if req.scope == Scope::Lane
            && preference.last_choice
            && i == last
            && (room.is_some() || !walked.unread.is_empty())
        {
            walked.answer = WalkAnswer::Held {
                last_choice: preference.entries[last].text.clone(),
                room,
            };
            return Ok(walked);
        }
        let mut class_skip = None;
        let (text, harness, host, model, pick_model, class, effort, warning, callers_model) =
            match &step {
                Step::Caller(c) => {
                    let pick_model = c.pick_model.clone().unwrap_or_default();
                    if c.harness.billed(&pick_model).is_none()
                        && !c.harness.names_unbilled_provider(&pick_model)
                    {
                        return Err(refused(
                            "caller-account-unknown",
                            &[(
                                "model",
                                if pick_model.is_empty() {
                                    "none"
                                } else {
                                    &pick_model
                                },
                            )],
                        ));
                    }
                    if c.keep {
                        walked.answer = WalkAnswer::Lane(Box::new(Chosen {
                            entry: "caller".to_owned(),
                            harness: c.harness,
                            host: None,
                            model: c.model.clone().unwrap_or_default(),
                            class: None,
                            effort: c.effort.clone().unwrap_or_default(),
                            pick_model,
                            account: c.lane.clone(),
                            record: None,
                            warning: None,
                            launch: None,
                            cross_permission: None,
                            kept: true,
                            kept_unmeasured: false,
                        }));
                        return Ok(walked);
                    }
                    (
                        "caller".to_owned(),
                        c.harness,
                        None,
                        c.model.clone().unwrap_or_default(),
                        pick_model,
                        None,
                        c.effort.clone().unwrap_or_default(),
                        None,
                        false,
                    )
                }
                Step::Entry(entry) => {
                    let resolved = resolve(entry, &caller_model).map_err(|cause| {
                        refused(
                            "preference-class-unread",
                            &[("entry", &entry.text), ("cause", &cause)],
                        )
                    })?;
                    walked.deprecated.extend(resolved.deprecated.clone());
                    class_skip = resolved.class_skip;
                    (
                        entry.text.clone(),
                        entry.harness,
                        entry.host.clone(),
                        resolved.model.clone(),
                        resolved.model,
                        resolved.class,
                        entry.effort.clone(),
                        resolved.warning,
                        resolved.callers_model,
                    )
                }
            };
        let source = req.source.as_ref();
        let policy = match (req.scope, controller_launch, source) {
            (Scope::Overseer, Some(launch), Some(source))
                if source.harness != harness && !callers_model =>
            {
                launch.succession_permission()?
            }
            _ => None,
        };
        let cross_permission = match permitted(req.scope, harness, callers_model, source, policy) {
            Ok(permission) => permission,
            Err(why) => {
                let word = harness.bypass_words().first().copied().unwrap_or("none");
                let mut row = match why {
                    Skip::PermissionUnwritable => skip(&text, "entry-permission-unwritable", None),
                    Skip::PermissionUntransferable => {
                        skip(&text, "entry-permission-untransferable", None)
                    }
                };
                row["harness"] = json!(harness);
                row["source"] = json!(source.map(|s| s.harness));
                row["word"] = json!(word);
                if callers_model {
                    row["model"] = json!(model);
                }
                walked.skipped.push(row);
                continue;
            }
        };
        // No model this entry would run is known, so no judgement of its
        // account answers for it. It is no reading to repair either, so it
        // holds no `:last` entry back.
        if let Some(class_skip) = class_skip {
            let class = class.clone().unwrap_or_default();
            let reason = match class_skip {
                ClassSkip::Unverified => "class-unverified",
                ClassSkip::IncompatibleOverride => "incompatible-class-override",
            };
            let mut row = skip(&text, reason, None);
            row["class"] = json!(class);
            row["harness"] = json!(harness);
            walked.skipped.push(row);
            if class_skip == ClassSkip::Unverified {
                unverified_classes.push((text, class, harness.name()));
            }
            continue;
        }
        let billed = harness.billed(&pick_model);
        let chosen = |launch: Option<&'static str>,
                      account: Option<String>,
                      record: Option<Value>,
                      kept_unmeasured: bool| {
            WalkAnswer::Lane(Box::new(Chosen {
                entry: text.clone(),
                harness,
                host: host.clone(),
                model: model.clone(),
                class: class.clone(),
                effort: effort.clone(),
                pick_model: pick_model.clone(),
                account,
                record,
                warning: warning.clone(),
                launch,
                cross_permission,
                kept: false,
                kept_unmeasured,
            }))
        };
        if req.scope == Scope::Overseer && billed.is_none() {
            // An entry spending no account the judge measures: nothing to
            // pick or refuse and no provider to read for it, its first turn
            // the one reading of its room.
            walked.answer = chosen(None, None, None, false);
            return Ok(walked);
        }
        // The host the entry is judged under, as the caller reads it.
        let (judge_host, launch) = match hosted(req.scope, host.as_deref(), harness)? {
            Hosted::Judge { host, launch } => (host, launch),
            Hosted::Skip { host, launch } => {
                let mut row = skip(&text, "host-launch", None);
                row["host"] = json!(host);
                row["launch"] = json!(launch);
                walked.skipped.push(row);
                continue;
            }
            Hosted::Unread { host, cause } => {
                let mut row = skip(&text, "host-unread", None);
                row["host"] = json!(host);
                row["cause"] = json!(cause);
                walked.skipped.push(row);
                walked.unread.push(text.clone());
                if !unread_hosts.iter().any(|(h, _)| *h == host) {
                    unread_hosts.push((host, cause));
                }
                continue;
            }
        };
        let request = |max_pct: Option<u32>, lane: Option<String>, exclude: Vec<String>| {
            let overseer = req.scope == Scope::Overseer;
            PickRequest {
                harness,
                model: Some(pick_model.clone()).filter(|m| !m.is_empty()),
                exclude,
                for_overseer: overseer,
                projected: !overseer && lane.is_some(),
                lane,
                max_pct: if overseer {
                    None
                } else {
                    max_pct.or(req.max_pct)
                },
                min_headroom_pct: if overseer {
                    Some(trigger)
                } else {
                    max_pct.map_or(req.min_headroom_pct, |_| None)
                },
                // A Codex or Copilot overseer's own mark reads its account's
                // binding bucket, never a model's window.
                binding_floor: overseer && !matches!(harness, Harness::Claude | Harness::Pi),
                provider_key: None,
                // An overseer runs here; a lane does where its host opens
                // it in a window of this machine.
                opens_here: overseer || launch == Some("window"),
            }
        };
        let judge_host = judge_host.unwrap_or_else(|| LOCAL.to_owned());
        let mut pick = |pr: &PickRequest| judge(pr, Some(&judge_host));
        let answer = pick(&request(None, named.clone(), req.exclude.clone()));
        let skipped = |reason: &str, lane: Option<&str>| {
            let mut row = skip(&text, reason, lane);
            if let Some(diagnostic) = answer.provider_diagnostic() {
                diagnostic.record(&mut row);
            }
            row
        };
        // The caller's own account, asked by name where its entry's choice
        // found no room: none of room, or a grant pool nothing measured (a
        // Pi caller's `github-copilot/` or `anthropic/` pool). The running
        // session is the proof it serves, so a reading nothing took keeps
        // it, unless the request leaves it out.
        if keep_unmeasured
            && let Step::Caller(c) = &step
            && let Some(lane) = &c.lane
            && matches!(
                answer,
                PickAnswer::None { .. } | PickAnswer::ProviderUnmeasured { .. }
            )
        {
            match pick(&request(None, Some(lane.clone()), req.exclude.clone())) {
                PickAnswer::Unmeasured(j) => {
                    own = Some(chosen(
                        launch,
                        Some(j.row.config_dir.clone()),
                        Some(unmeasured_record(&j)),
                        true,
                    ));
                    judged = true;
                }
                PickAnswer::Unjudged { cause } => {
                    return Err(unjudged(&text, "kept-lane", &cause));
                }
                PickAnswer::Lane(_)
                | PickAnswer::None { .. }
                | PickAnswer::Walled(_)
                | PickAnswer::Reserved(_)
                | PickAnswer::Retired { .. }
                | PickAnswer::Excluded(_)
                | PickAnswer::ProviderUnmeasured { .. }
                | PickAnswer::Unbilled { .. }
                | PickAnswer::NoRecord
                | PickAnswer::CloudRepoUnset(_) => {}
            }
        }
        let picked = match &answer {
            PickAnswer::Lane(j) => {
                if let Some(pace) = j.pace() {
                    walked.skipped.push(skipped(PACED, Some(&j.row.config_dir)));
                    if !matches!(&deferred, Some(Deferred::Paced(earlier, _)) if !pace.outranks(*earlier))
                    {
                        deferred = Some(Deferred::Paced(
                            pace,
                            chosen(
                                launch,
                                Some(j.row.config_dir.clone()),
                                Some(j.record()),
                                false,
                            ),
                        ));
                    }
                    None
                } else {
                    Some((j.row.config_dir.clone(), j.record(), false))
                }
            }
            PickAnswer::Unjudged { cause } => return Err(unjudged(&text, "pick", cause)),
            // An entry the judge could not judge (no record, unmeasured, a
            // lane's provider nothing bills, no repository access) is no
            // answer of room in either walk: carried as unread, and the walk
            // moves on.
            PickAnswer::NoRecord
            | PickAnswer::Unmeasured(_)
            | PickAnswer::ProviderUnmeasured { .. }
            | PickAnswer::Unbilled { .. }
            | PickAnswer::CloudRepoUnset(_) => {
                walked
                    .skipped
                    .push(skipped(word(&answer), named.as_deref()));
                walked.unread.push(text.clone());
                let occupancy_unread = matches!(
                    answer.provider_diagnostic(),
                    Some(super::ProviderDiagnostic::Occupancy(_))
                );
                unpicked.push((text.clone(), word(&answer), occupancy_unread));
                continue;
            }
            PickAnswer::None {
                walled,
                unmeasured,
                exclusions,
                diagnostics,
                fallback,
                ..
            } => {
                walked.walled += walled;
                walked.unmeasured += unmeasured;
                if exclusions.iter().all(|(_, reason)| {
                    matches!(reason.as_str(), super::EXCLUDED | super::NOT_SIGNED_IN)
                }) {
                    walked
                        .skipped
                        .push(skipped("no-candidate", named.as_deref()));
                }
                for (lane, reason) in exclusions {
                    let mut skipped = skipped(reason, Some(lane));
                    if let Some(detail) = diagnostics.get(lane) {
                        skipped["detail"] = json!(detail);
                    }
                    walked.skipped.push(skipped);
                }
                if keep_unmeasured
                    && deferred.is_none()
                    && let Some(j) = fallback
                {
                    deferred = Some(Deferred::Unmeasured(chosen(
                        launch,
                        Some(j.row.config_dir.clone()),
                        Some(unmeasured_record(j)),
                        true,
                    )));
                }
                None
            }
            PickAnswer::Walled(_)
            | PickAnswer::Reserved(_)
            | PickAnswer::Retired { .. }
            | PickAnswer::Excluded(_) => {
                walked
                    .skipped
                    .push(skipped(word(&answer), named.as_deref()));
                None
            }
        };
        judged = true;
        let Some((account, record, kept_unmeasured)) = picked else {
            // A refused entry before the marked one: whether it has room at
            // the full bound, the one question the hold asks. Only this hold
            // reads a no-room answer with unmeasured accounts as unread; a
            // `none` walk's `unread` names entries no reset answers.
            if req.scope == Scope::Lane && preference.last_choice && room.is_none() && i < last {
                let full = pick(&request(Some(100), named.clone(), req.exclude.clone()));
                match &full {
                    PickAnswer::Lane(j) if j.pace().is_none() => room = Some(text.clone()),
                    PickAnswer::Unjudged { cause } => {
                        return Err(unjudged(&text, "last-choice", cause));
                    }
                    PickAnswer::Lane(_)
                    | PickAnswer::None { .. }
                    | PickAnswer::Walled(_)
                    | PickAnswer::Reserved(_)
                    | PickAnswer::Retired { .. }
                    | PickAnswer::Excluded(_)
                    | PickAnswer::NoRecord
                    | PickAnswer::Unmeasured(_)
                    | PickAnswer::ProviderUnmeasured { .. }
                    | PickAnswer::Unbilled { .. }
                    | PickAnswer::CloudRepoUnset(_) => {
                        if left_unread(&answer) || left_unread(&full) {
                            walked.unread.push(text.clone());
                        }
                    }
                }
            }
            continue;
        };
        walked.answer = chosen(launch, Some(account), Some(record), kept_unmeasured);
        return Ok(walked);
    }
    if !judged
        && (!unread_hosts.is_empty() || !unverified_classes.is_empty() || !unpicked.is_empty())
    {
        let mut fields = Vec::new();
        if !unread_hosts.is_empty() {
            fields.push(("step", "host"));
        }
        for (host, cause) in &unread_hosts {
            fields.extend([("host", host.as_str()), ("cause", cause.as_str())]);
        }
        if !unverified_classes.is_empty() {
            fields.push(("step", "class"));
        }
        for (entry, class, harness) in &unverified_classes {
            fields.extend([
                ("entry", entry.as_str()),
                ("class", class.as_str()),
                ("harness", *harness),
            ]);
        }
        if !unpicked.is_empty() {
            fields.push(("step", "pick"));
        }
        for (entry, cause, occupancy_unread) in &unpicked {
            fields.extend([("entry", entry.as_str()), ("cause", *cause)]);
            if *occupancy_unread {
                fields.push(("cross_repo_lanes", "unread"));
            }
        }
        return Err(refused("account-unjudged", &fields));
    }
    let fallback = match deferred {
        Some(Deferred::Paced(_, answer)) => Some(answer),
        Some(Deferred::Unmeasured(answer)) => own.or(Some(answer)),
        None => own,
    };
    if let Some(answer) = fallback {
        walked.answer = answer;
    }
    Ok(walked)
}

/// The record of an account the walk took with nothing measuring it, which
/// the successor carries to its launch and its controller record.
fn unmeasured_record(judged: &Judged) -> Value {
    let mut record = judged.record();
    record["scope"] = json!("unmeasured");
    record
}

enum Step {
    Entry(Entry),
    Caller(Caller),
}

/// Whether an answer leaves its entry unread, the reading the `:last` hold
/// takes at either bound: the judge gave no judgement of room, or answered
/// none of room while an account it could not measure may hold some.
fn left_unread(answer: &PickAnswer) -> bool {
    match answer {
        PickAnswer::NoRecord
        | PickAnswer::Unmeasured(_)
        | PickAnswer::ProviderUnmeasured { .. }
        | PickAnswer::Unbilled { .. }
        | PickAnswer::CloudRepoUnset(_) => true,
        PickAnswer::None { unmeasured, .. } => *unmeasured > 0,
        PickAnswer::Lane(_)
        | PickAnswer::Walled(_)
        | PickAnswer::Reserved(_)
        | PickAnswer::Retired { .. }
        | PickAnswer::Excluded(_)
        | PickAnswer::Unjudged { .. } => false,
    }
}

fn word(answer: &PickAnswer) -> &'static str {
    match answer {
        PickAnswer::Lane(_) => "lane",
        PickAnswer::None { .. } => "none",
        PickAnswer::Walled(_) => "walled",
        PickAnswer::Reserved(_) => "reserved",
        PickAnswer::Retired { .. } => "retired",
        PickAnswer::Excluded(_) => "excluded",
        PickAnswer::Unmeasured(_)
        | PickAnswer::ProviderUnmeasured { .. }
        | PickAnswer::Unbilled { .. } => "unmeasured",
        PickAnswer::NoRecord => "no-record",
        PickAnswer::CloudRepoUnset(_) => "cloud-repo-unset",
        PickAnswer::Unjudged { .. } => "unjudged",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Judged;

    #[test]
    fn an_overseer_walk_leaves_opening_room_on_the_selected_model() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let accounts = Judged::of("accounts", Ok(accounts::tests::settings()));
        let settings = &accounts.get().unwrap();
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &Judged::of("state", Ok(dir.path().to_owned())),
            home: None,
            copilot_home: None,
            controller_preference: "claude:top:medium,claude:standard:high",
            account_tokens: &tokens,
        };
        let credential = r#"{"claudeAiOauth":{"accessToken":"fixture"}}"#;
        let account = |alias: &str, fable, session, stale: bool| {
            let path = dir.path().join(alias);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(".credentials.json"), credential).unwrap();
            let raw = json!({
                "alias": alias, "harness": "claude", "config_dir": path, "verdict": "room",
                "measured_through": "local", "status": if stale { "rate_limited" } else { "ok" },
                "headroom_pct": 22, "binding_bucket": "weekly", "weekly_pct": 78,
                "session_5h_pct": session,
                "model_buckets": [{"label": "Fable", "pct": fable, "resets_at": "1970-01-03T00:00:00Z"}],
                "resets": {"session": "1970-01-01T05:00:00Z", "weekly": "1970-01-03T00:00:00Z"},
                "refused_endpoint": stale.then_some("usage"), "usage_age_s": stale.then_some(7200)
            });
            accounts::AccountRow::parse(&raw, settings).unwrap()
        };
        let mut req = WalkRequest {
            scope: Scope::Overseer,
            preference: None,
            lane: None,
            exclude: Vec::new(),
            max_pct: None,
            min_headroom_pct: None,
            source: None,
            caller: None,
            keep_unmeasured: true,
        };
        let hosted = Hosted::Judge {
            host: None,
            launch: None,
        };
        // Selectors returned by `kendex tier-model claude --model top|standard --json`.
        let selectors = std::collections::BTreeMap::from([("top", "fable"), ("standard", "opus")]);
        for (a, b, session, chosen_entry, alias, qualifying) in [
            (94, Some(40), 20.0, "claude:top:medium", "b", Some(1)),
            (94, Some(94), 89.5, "claude:standard:high", "a", Some(2)),
            (60, None, 20.0, "claude:top:medium", "a", Some(1)),
            (94, None, 89.0, "claude:top:medium", "a", None),
        ] {
            let stale = qualifying.is_none();
            req.preference = stale.then(|| "claude:top:medium".to_owned());
            let mut rows = vec![account("a", a, session, stale)];
            rows.extend(b.map(|pct| account("b", pct, session, false)));
            let walked = walk_with_resolution(
                &env,
                Ground {
                    host: &mut |_, _, _| Ok(hosted.clone()),
                    pick: &mut |req, _| {
                        accounts::pick(
                            &rows,
                            req,
                            accounts::Naming::Judge,
                            &accounts::FleetFacts::default(),
                            settings,
                            &tokens,
                            7200,
                        )
                    },
                    controller_launch: None,
                },
                &req,
                7200,
                |entry, _| {
                    Ok(Resolved {
                        model: selectors[entry.model.as_str()].to_owned(),
                        ..Resolved::default()
                    })
                },
            )
            .unwrap()
            .reply();
            let chosen = &walked["chosen"];
            assert_eq!(chosen["entry"], chosen_entry);
            assert_eq!(chosen["account"], json!(dir.path().join(alias)));
            assert_eq!(chosen["record"]["qualifying_count"], json!(qualifying));
            assert_eq!(chosen["kept_unmeasured"], stale);
            if chosen_entry == "claude:standard:high" {
                // The shared 5-hour window projects to 94.5 and still passes.
                assert_eq!(walked["skipped"], json!(["a", "b"].map(|alias| json!({
                    "entry": "claude:top:medium", "reason": "walled", "lane": dir.path().join(alias),
                    "detail": "model-window label=Fable pct=94"
                }))));
            }
        }
    }

    #[test]
    fn the_preference_grammar_admits_the_settings_forms_and_refuses_the_rest() {
        let lane = |text: &str| Preference::parse(text, Scope::Lane);
        let overseer = |text: &str| Preference::parse(text, Scope::Overseer);
        let p = lane("claude:opus:high,pi:github-copilot/gpt-6.1-sol:high:last").unwrap();
        assert!(p.last_choice);
        assert_eq!(
            p.entries
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            ["claude:opus:high", "pi:github-copilot/gpt-6.1-sol:high"]
        );
        let p =
            lane("codex:gpt-6.1-sol:high,pi@local:github-copilot/gpt-6.1-sol:high:last").unwrap();
        assert!(p.last_choice);
        assert_eq!(p.entries[1].host.as_deref(), Some("local"));
        assert!(
            !lane("claude:opus:high,codex:gpt-6.1-sol:high")
                .unwrap()
                .last_choice
        );
        let p = lane("claude:opus:last").unwrap();
        assert!(!p.last_choice);
        assert_eq!(p.entries[0].effort, "last");
        assert!(lane("").unwrap().entries.is_empty());
        let p = overseer("claude:1:high,codex::low").unwrap();
        assert!(p.entries[0].numeric);
        assert_eq!(p.entries[1].model, "");
        assert!(!p.entries[1].numeric);
        for (text, scope, refused) in [
            (
                "claude:opus:high:last,codex:gpt-6.1-sol:high",
                Scope::Lane,
                "claude:opus:high:last",
            ),
            (
                "claude:opus:high,codex:gpt-6.1-sol:high:last",
                Scope::Overseer,
                "codex:gpt-6.1-sol:high:last",
            ),
            (
                "claude:opus:high:first",
                Scope::Lane,
                "claude:opus:high:first",
            ),
            (
                "claude@claude-cloud:opus:high",
                Scope::Overseer,
                "claude@claude-cloud:opus:high",
            ),
            ("claude@:opus:high", Scope::Lane, "claude@:opus:high"),
            (
                "claude@cloud;exec:opus:high",
                Scope::Lane,
                "claude@cloud;exec:opus:high",
            ),
            ("claude:0:high", Scope::Overseer, "claude:0:high"),
            ("claude:1:HIGH", Scope::Overseer, "claude:1:HIGH"),
            ("codex:high", Scope::Overseer, "codex:high"),
            ("pi:fable:high", Scope::Overseer, "pi:fable:high"),
            ("bad,claude:1:high", Scope::Overseer, "bad"),
        ] {
            assert_eq!(
                Preference::parse(text, scope).unwrap_err(),
                refused,
                "{text}"
            );
        }
    }

    #[test]
    fn a_posture_transfers_only_as_one_full_bypass_word() {
        let words = |text: &str| {
            text.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        for (text, ok) in [
            ("--dangerously-skip-permissions", true),
            ("--permission-mode bypassPermissions", true),
            ("--permission-mode=bypassPermissions", true),
            ("--permission-mode dontAsk", false),
            (
                "--dangerously-skip-permissions --permission-mode dontAsk",
                false,
            ),
            ("--permission-mode plan", false),
            ("--model opus", false),
            ("", false),
        ] {
            assert_eq!(transferable(Harness::Claude, &words(text)), ok, "{text:?}");
        }
        assert!(transferable(Harness::Copilot, &words("--yolo")));
        assert!(!transferable(Harness::Pi, &words("--thinking high")));
    }
}
