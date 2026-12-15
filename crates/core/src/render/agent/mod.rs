use std::borrow::Cow;
use std::path::Path;

use crate::env::Env;
use crate::manifest::{CustomHook, FrontmatterOverrides, HookAgents, Manifest, Method};
use crate::model::{HarnessId, ItemKind, Scope};

use super::permission::PermissionIntent;

pub mod antigravity;
mod body;
pub mod claude;
pub mod codex;
pub mod copilot;
pub mod cursor;
pub mod gemini;
pub mod opencode;
pub mod pi;
mod role_policy;
mod source;

pub use body::BodyPaths;
pub(crate) use body::rebase;
pub(crate) use body::{compare_skill_links, rebase_skill, unrepresentable_link};
// The code check_against tells this warning apart by.
#[cfg(test)]
pub(crate) use body::UNREPRESENTABLE_LINK;
pub(crate) use role_policy::role_rule;
pub use role_policy::{RolePolicy, RoleRule};
pub use source::{Role, SourceAgent, parse_source_agent};

/// One skill an agent requires, with the directory the agent is told to
/// read it from. The place rides with the name because it is not derivable
/// from the harness and scope alone: a declaration sets its own delivery,
/// an agent naming two skills delivered two ways reads them from two
/// directories, and a relocation variable can move either of them.
/// Resolved once by `desired_agent::required_skills`, which is where the
/// `Env` that answers all three lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredSkill {
    pub name: String,
    pub root: String,
}

impl RequiredSkill {
    /// The names alone, for a harness whose own frontmatter field takes a
    /// list of them and resolves the place itself.
    pub fn names(skills: &[Self]) -> Vec<&str> {
        skills.iter().map(|skill| skill.name.as_str()).collect()
    }
}

/// A required skill placed the way the default delivery places it, for a
/// fixture whose subject is not the place. It asks `skill_root` rather
/// than spelling a directory, so a fixture cannot assert against a rule
/// the renderers no longer follow.
#[cfg(test)]
pub(crate) fn linked_skill(name: &str, harness: HarnessId, scope: &Scope) -> RequiredSkill {
    RequiredSkill {
        name: name.to_owned(),
        root: skill_root(
            &Env::fake("/h", crate::env::FakeOs::Linux),
            harness,
            scope,
            Method::Symlink,
        ),
    }
}

/// Everything a per-harness generator needs, already merged. `permissions`
/// is the effective intent — source `tools:` narrowed by manifest overrides;
/// renderers read it, never `overrides.deny_tools` directly.
#[derive(Clone)]
pub struct EffectiveAgent<'a> {
    pub source: &'a SourceAgent,
    pub harness: HarnessId,
    pub scope: &'a Scope,
    pub skills: Vec<RequiredSkill>,
    pub overrides: FrontmatterOverrides,
    /// Effective consumer class policy, never source-catalog defaults.
    pub model_classes: std::collections::BTreeMap<String, String>,
    /// Effective consumer native class bindings, never source-catalog defaults.
    pub model_bindings:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    pub permissions: PermissionIntent,
    pub launch_instructions: Option<String>,
    pub additional_instructions: Option<String>,
    pub custom_hooks: Vec<&'a CustomHook>,
    /// The source catalog's declared `[role-policy]`.
    pub role_policy: Option<&'a RolePolicy>,
}

impl EffectiveAgent<'_> {
    /// What this agent's `role:` implies in this harness.
    pub fn role_rule(&self) -> RoleRule {
        let mut rule = role_policy::role_rule(self.role_policy, self.harness, self.source.role);
        if let Some(denies) = &self.overrides.role_deny_tools
            && role_deny_override_applies(self.harness, &self.overrides)
        {
            rule.deny_tools.clone_from(denies);
        }
        rule
    }

    fn write_prompt_prefix(&self, out: &mut String) {
        if let Some(prefix) = self
            .overrides
            .prompt_prefix
            .as_deref()
            .filter(|text| !text.is_empty())
        {
            out.push_str(prefix);
            out.push_str("\n\n");
        }
    }

    /// Source and manifest model precedence, shared with native intent lookup.
    pub fn model_request(&self) -> &str {
        Self::requested_model(self.source, &self.overrides)
    }

    /// Read the same precedence without constructing rendering-only resources.
    pub fn requested_model<'a>(
        source: &'a SourceAgent,
        overrides: &'a FrontmatterOverrides,
    ) -> &'a str {
        overrides.model.as_deref().unwrap_or(&source.model)
    }
    /// The intent a rendering runs on: the source's own, narrowed by the
    /// overrides that reached it. Every caller composes the two here — a
    /// second composition is a second answer to what the agent may use.
    pub fn intent(source: &SourceAgent, overrides: &FrontmatterOverrides) -> PermissionIntent {
        PermissionIntent::effective(
            &source.permissions,
            overrides.allow_tools.as_deref(),
            overrides.deny_tools.as_deref(),
        )
    }
}

pub(crate) fn role_deny_override_applies(
    harness: HarnessId,
    overrides: &FrontmatterOverrides,
) -> bool {
    // OpenCode's per-agent role denies preserve the restriction of the child agent.
    harness != HarnessId::Opencode || overrides.mode.as_deref().map(str::trim) != Some("primary")
}

pub const SHARED_START: &str = "<!-- kendex:shared-instructions:start -->";
pub const SHARED_END: &str = "<!-- kendex:shared-instructions:end -->";

/// The keys an instructions table reads as everyone's rather than one
/// agent's, in the order the shared entry is looked for.
const SHARED_INSTRUCTIONS: [&str; 2] = [EVERY_AGENT, "*"];

/// Whether an instructions-table key names the entry every agent reads
/// rather than one agent's own. An agent may legally be called `all`, so
/// the key is a population before it is that agent's: moving it because
/// the agent moved would rewrite what every other agent renders.
pub fn shared_instructions_key(key: &str) -> bool {
    SHARED_INSTRUCTIONS.contains(&key)
}

/// Shared (`all`/`*`) text renders first inside strippable markers, then the
/// agent-specific text.
pub fn merged_instructions(
    table: &std::collections::BTreeMap<String, String>,
    agent_name: &str,
) -> Option<String> {
    merged_instructions_with(table, agent_name, |value| Cow::Borrowed(value.trim_end()))
}

/// The same merge with the caller's reading of each value. Capture reads
/// the verbatim values written by earlier renderings; a skill reads its
/// values with their shared texts placed.
pub(crate) fn merged_instructions_with<'a>(
    table: &'a std::collections::BTreeMap<String, String>,
    agent_name: &str,
    text: impl Fn(&'a str) -> Cow<'a, str>,
) -> Option<String> {
    let shared = SHARED_INSTRUCTIONS
        .iter()
        .find_map(|key| table.get(*key))
        .map(|value| text(value));
    // A package named `all` reads that key as everyone's, which it already
    // got as the shared entry; read twice it would render twice.
    let specific = table
        .get(agent_name)
        .filter(|_| !shared_instructions_key(agent_name))
        .map(|value| text(value));
    match (shared, specific) {
        (None, None) => None,
        (None, Some(text)) => Some(text.into_owned()),
        (Some(shared), specific) => {
            let mut out = format!("{SHARED_START}\n{shared}\n{SHARED_END}");
            if let Some(text) = specific {
                out.push_str("\n\n");
                out.push_str(&text);
            }
            Some(out)
        }
    }
}

/// Project overrides win per field over source-side defaults, except
/// deny-tools, which merge (v1 semantics).
pub fn merge_overrides(
    source_defaults: Option<&FrontmatterOverrides>,
    project: Option<&FrontmatterOverrides>,
) -> FrontmatterOverrides {
    let mut merged = source_defaults.cloned().unwrap_or_default();
    let Some(project) = project else {
        return merged;
    };
    macro_rules! take {
        ($field:ident) => {
            if project.$field.is_some() {
                merged.$field = project.$field.clone();
            }
        };
    }
    take!(color);
    take!(model);
    take!(allow_tools);
    take!(role_deny_tools);
    take!(allowed_subagents);
    take!(pane);
    take!(background);
    take!(effort);
    take!(isolation);
    take!(memory);
    take!(mode);
    take!(sandbox_mode);
    take!(model_reasoning_effort);
    take!(nickname_candidates);
    take!(sandbox_default);
    take!(reasoning_summary);
    take!(text_verbosity);
    take!(include_custom_instructions);
    take!(prompt_prefix);
    match (&mut merged.deny_tools, &project.deny_tools) {
        (Some(base), Some(extra)) => {
            for tool in extra {
                if !base.contains(tool) {
                    base.push(tool.clone());
                }
            }
        }
        (None, Some(extra)) => merged.deny_tools = Some(extra.clone()),
        _ => {}
    }
    merged
}

/// The selector naming every agent there is.
pub const EVERY_AGENT: &str = "all";

/// What one custom-hook agent selector names. A hook reaches an agent by
/// any of these, but only the last belongs to one agent: the other two
/// describe a population, so they must not travel when one agent's name
/// travels.
#[derive(Debug, PartialEq, Eq)]
pub enum Selects {
    Everyone,
    Role(Role),
    Named,
}

/// The one place a selector's kind is decided. A role name is a role
/// before it is anything else, so an agent named for a role never owns a
/// selector spelling that role — reading it the other way would let one
/// agent's rename take a restriction off every agent sharing the role.
pub fn selects(selector: &str) -> Selects {
    if selector == EVERY_AGENT {
        return Selects::Everyone;
    }
    match Role::parse(selector) {
        Some(role) => Selects::Role(role),
        None => Selects::Named,
    }
}

/// Whether this hook's selector reaches this agent. `all` names every
/// agent and is only honoured as the whole selector, never as one entry
/// in a list.
///
/// Reaching is decided generously and ownership strictly, and the two
/// answers differ on purpose. A selector spelling a role reaches every
/// agent holding that role AND an agent that goes by that name, because a
/// gate that might apply should apply. Only [`selects`] decides which
/// selector one agent owns, and there a role never counts: a gate over a
/// population must not travel when one member is renamed.
fn reaches(agents: &HookAgents, agent: &SourceAgent) -> bool {
    let picks = |selector: &String| match selects(selector) {
        Selects::Role(role) => agent.role == Some(role) || selector == &agent.name,
        Selects::Everyone | Selects::Named => selector == &agent.name,
    };
    match agents {
        HookAgents::One(selector) => selects(selector) == Selects::Everyone || picks(selector),
        HookAgents::Many(list) => list.iter().any(picks),
    }
}

/// The custom hooks one agent file carries on one harness: the ones whose
/// selector matches this agent, minus every hook `delivery()` sends through
/// a real registration instead — writing those here too would keep a second,
/// weaker copy of the same rule.
pub fn hooks_for_agent<'a>(
    env: &crate::env::Env,
    scope: &Scope,
    harness: HarnessId,
    manifest: &'a Manifest,
    agent: &SourceAgent,
) -> Vec<&'a CustomHook> {
    use crate::hook::{Delivery, HookSpec, delivery};
    let names = crate::hook::custom_hook_names(manifest);
    manifest
        .custom_hooks
        .iter()
        .zip(names)
        .filter(|(hook, _)| hook.enabled && reaches(&hook.agents, agent))
        .filter(|(hook, name)| {
            let spec = HookSpec::custom(hook, name.clone());
            spec.applies_to(harness)
                && matches!(
                    delivery(env, scope, harness, &spec),
                    Delivery::InAgentFile | Delivery::Advisory
                )
        })
        .map(|(hook, _)| hook)
        .collect()
}

/// One harness's rendering plus everything the user should hear about it.
#[derive(Debug)]
pub struct RenderedAgent {
    pub text: String,
    pub warnings: Vec<crate::render::RenderWarning>,
}

/// `Err` is a refusal: the harness cannot express the agent's permission
/// intent and rendering anyway would widen access. The caller surfaces the
/// reason and produces no artifact for that harness.
pub fn generate(
    agent: &EffectiveAgent,
    paths: Option<BodyPaths<'_>>,
) -> Result<RenderedAgent, String> {
    generate_with(agent, paths, generate_native)
}

pub(crate) fn generate_previous_pi(
    agent: &EffectiveAgent,
    paths: BodyPaths<'_>,
) -> Result<RenderedAgent, String> {
    generate_with(agent, Some(paths), pi::generate_previous)
}

fn generate_with(
    agent: &EffectiveAgent,
    paths: Option<BodyPaths<'_>>,
    native: impl FnOnce(&EffectiveAgent) -> Result<RenderedAgent, String>,
) -> Result<RenderedAgent, String> {
    let (body, warnings) = paths.map_or_else(
        || (agent.source.body.clone(), Vec::new()),
        |paths| rebase(&agent.source.body, paths),
    );
    let source = SourceAgent {
        body,
        ..agent.source.clone()
    };
    let agent = EffectiveAgent {
        source: &source,
        ..agent.clone()
    };
    let mut rendered = native(&agent)?;
    rendered.warnings.extend(warnings);
    Ok(rendered)
}

fn generate_native(agent: &EffectiveAgent) -> Result<RenderedAgent, String> {
    match agent.harness {
        HarnessId::Claude => Ok(claude::generate(agent)),
        HarnessId::Codex => Ok(codex::generate(agent)),
        HarnessId::Opencode => Ok(opencode::generate(agent)),
        HarnessId::Cursor => Ok(cursor::generate(agent)),
        HarnessId::Pi => pi::generate(agent),
        HarnessId::Gemini => Ok(gemini::generate(agent)),
        HarnessId::Copilot => Ok(copilot::generate(agent)),
        HarnessId::Antigravity => Ok(antigravity::generate(agent)),
    }
}

/// The filename a generated agent gets in the harness's native dir, under
/// the spelling that harness lists the agent by — an agent from a
/// plugin-registry catalog carries its plugin into the name.
pub fn file_name(harness: HarnessId, agent_name: &str) -> String {
    let agent_name = &crate::harness::rendered_name(harness, agent_name);
    match harness {
        HarnessId::Codex => format!("{agent_name}.toml"),
        HarnessId::Cursor => format!("{agent_name}.mdc"),
        // Copilot loads `<name>.agent.md`; the double extension is part of
        // what its loader looks for, not decoration (matrix §2).
        HarnessId::Copilot => format!("{agent_name}.agent.md"),
        _ => format!("{agent_name}.md"),
    }
}

/// The shared tree a project's default delivery writes, which every tool
/// but Claude Code and Antigravity reads directly and those two are linked
/// into. No relocation variable moves it.
pub const PROJECT_SHARED_SKILLS: &str = ".agents/skills";

/// Where an agent is told to read a required skill: the directory this
/// skill's own delivery wrote, in the short spelling an agent reads.
///
/// One owner, because five renderers each spelling it is five chances to
/// name a place the install stopped writing. A symlink delivery writes the
/// shared tree, which every tool but Claude Code and Antigravity reads;
/// those two read only their own directory and are linked into it, and no
/// relocation variable moves any of the three. A copy is a tree only one
/// tool reads, written in that tool's own directory — which four adapters
/// let a variable relocate (`Env::HARNESS_VARS`), so it is asked of
/// `own_dir` rather than spelled here. Naming a literal would send an
/// agent to the unrelocated path on any machine that sets one.
pub fn skill_root(env: &Env, harness: HarnessId, scope: &Scope, method: Method) -> String {
    match method {
        Method::Copy => match crate::engine::desired::own_dir(env, scope, harness, ItemKind::Skill)
        {
            Some(dir) => shown(&dir, env, scope),
            // Cursor holds no global skills, so a copy writes nothing and
            // the shared tree is the only honest thing to name.
            None => format!("~/{}", PROJECT_SHARED_SKILLS),
        },
        Method::Symlink => match scope {
            Scope::Project { .. } => PROJECT_SHARED_SKILLS.to_owned(),
            Scope::Global => match harness {
                HarnessId::Claude => "~/.claude/skills".to_owned(),
                HarnessId::Antigravity => "~/.gemini/config/skills".to_owned(),
                _ => format!("~/{}", PROJECT_SHARED_SKILLS),
            },
        },
    }
}

/// An absolute install path as an agent reads it: relative to the project
/// it is in, or under `~` for anything below the home directory. A path
/// under neither is left absolute, which is what a relocation variable
/// pointing outside both produces.
fn shown(path: &Path, env: &Env, scope: &Scope) -> String {
    if let Scope::Project { root } = scope
        && let Ok(rest) = path.strip_prefix(root)
    {
        return rest.display().to_string();
    }
    match path.strip_prefix(&env.home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn skills_prose(agent: &EffectiveAgent) -> Option<String> {
    if agent.skills.is_empty() {
        return None;
    }
    let mut out = String::from("## Required Skills\n\nRead each before acting:\n\n");
    for skill in &agent.skills {
        let RequiredSkill { name, root } = skill;
        out.push_str(&format!("- {name}: {root}/{name}/SKILL.md\n"));
    }
    Some(out)
}

/// Custom hooks rendered as prose, for every harness that does not run
/// hooks out of an agent's own file — which is all of them but Claude Code.
/// The matcher is said in this harness's own tool names: a hook written
/// against `Bash` means the same thing here, and printing Claude's word for
/// it in another harness's file asks the model to match on a name it has
/// never seen.
pub fn hooks_prose(agent: &EffectiveAgent) -> Option<String> {
    if agent.custom_hooks.is_empty() {
        return None;
    }
    let mut out = String::new();
    for hook in &agent.custom_hooks {
        let matcher = hook
            .matcher
            .as_deref()
            .map(|matcher| crate::render::vocab::hook_matcher(matcher, agent.harness).0)
            .unwrap_or_else(|| "every match".to_owned());
        out.push_str(&format!(
            "## Safety: {} on {}\n\n{}Run: `{}`\n\n",
            hook.event,
            matcher,
            hook.description
                .as_ref()
                .map(|d| format!("{d}\n\n"))
                .unwrap_or_default(),
            hook.command
        ));
    }
    Some(out.trim_end().to_owned())
}

pub fn kind() -> ItemKind {
    ItemKind::Agent
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn required_skill_references_use_installed_names() {
        let env = Env::fake("/h", crate::env::FakeOs::Linux);
        let scope = Scope::Project { root: "/p".into() };
        let source = parse_source_agent(
            "---\nname: rust\ndescription: Rust engineer\nrole: engineer\n---\nBody.\n",
        )
        .unwrap();
        let mut actual = Vec::new();
        let mut expected = Vec::new();
        for (harness, copy_root, copy_name) in [
            (HarnessId::Claude, ".claude/skills", "pub__item"),
            (HarnessId::Codex, ".agents/skills", "pub__item"),
            (HarnessId::Copilot, ".github/skills", "pub-item"),
            (HarnessId::Pi, ".agents/skills", "pub__item"),
        ] {
            for (method, root, installed) in [
                (Method::default(), ".agents/skills", "pub__item"),
                (Method::Copy, copy_root, copy_name),
            ] {
                let mut manifest = Manifest::default();
                manifest.install.method = method;
                let agent = EffectiveAgent {
                    source: &source,
                    harness,
                    scope: &scope,
                    skills: crate::engine::desired_agent::required_skills(
                        &env,
                        &scope,
                        harness,
                        &manifest,
                        |_| None,
                        &["pub/item".into(), "plain".into()],
                    ),
                    overrides: FrontmatterOverrides::default(),
                    model_classes: Default::default(),
                    model_bindings: Default::default(),
                    permissions: PermissionIntent::Unspecified,
                    launch_instructions: None,
                    additional_instructions: None,
                    custom_hooks: vec![],
                    role_policy: None,
                };
                let rendered = generate(&agent, None).unwrap().text;
                if harness == HarnessId::Claude {
                    actual.push((
                        method,
                        harness,
                        rendered
                            .lines()
                            .find(|line| line.starts_with("skills:"))
                            .unwrap()
                            .to_owned(),
                    ));
                    expected.push((method, harness, format!("skills: {installed}, plain")));
                }
                let prose = if harness == HarnessId::Claude {
                    skills_prose(&agent).unwrap()
                } else {
                    rendered
                };
                for line in prose.lines().filter(|line| line.starts_with("- ")) {
                    actual.push((
                        method,
                        harness,
                        line.replace(std::path::MAIN_SEPARATOR, "/"),
                    ));
                }
                expected.push((
                    method,
                    harness,
                    format!("- {installed}: {root}/{installed}/SKILL.md"),
                ));
                expected.push((method, harness, format!("- plain: {root}/plain/SKILL.md")));
            }
        }
        assert_eq!(actual, expected);
    }

    #[test]
    fn shared_instructions_render_first_inside_markers() {
        let mut table = BTreeMap::new();
        table.insert("all".to_owned(), "fleet rule".to_owned());
        table.insert("rust".to_owned(), "rust rule".to_owned());
        let merged = merged_instructions(&table, "rust").unwrap();
        assert!(merged.starts_with(SHARED_START));
        assert!(merged.contains("fleet rule"));
        assert!(merged.ends_with("rust rule"));
        let solo = merged_instructions(&table, "other").unwrap();
        assert!(solo.contains(SHARED_START) && !solo.contains("rust rule"));
    }

    #[test]
    fn merged_instructions_trim_trailing_whitespace_and_keep_leading_whitespace() {
        // TOML multiline literals closed on their own line include a final newline.
        let cases = [
            (None, Some("  rust rule\n"), "  rust rule".to_owned()),
            (
                Some("  fleet rule\n"),
                Some("  rust rule\n"),
                format!("{SHARED_START}\n  fleet rule\n{SHARED_END}\n\n  rust rule"),
            ),
            (
                Some("  fleet rule\n"),
                None,
                format!("{SHARED_START}\n  fleet rule\n{SHARED_END}"),
            ),
            (
                Some("\n  fleet rule \t\r\n"),
                Some("\n  rust rule \t\r\n"),
                format!("{SHARED_START}\n\n  fleet rule\n{SHARED_END}\n\n\n  rust rule"),
            ),
        ];
        for (shared, specific, expected) in cases {
            let mut table = BTreeMap::new();
            if let Some(text) = shared {
                table.insert("all".to_owned(), text.to_owned());
            }
            if let Some(text) = specific {
                table.insert("rust".to_owned(), text.to_owned());
            }
            assert_eq!(merged_instructions(&table, "rust"), Some(expected));
        }
    }

    #[test]
    fn copilot_additional_instructions_end_with_one_newline() {
        let source = parse_source_agent(
            "---\nname: rust\ndescription: Rust engineer\nmodel: inherit\nrole: engineer\n---\nBody.\n",
        )
        .unwrap();
        let scope = Scope::Global;
        let table = BTreeMap::from([("rust".to_owned(), "  rust rule\n".to_owned())]);
        let agent = EffectiveAgent {
            source: &source,
            harness: HarnessId::Copilot,
            scope: &scope,
            skills: vec![],
            overrides: FrontmatterOverrides::default(),
            model_classes: Default::default(),
            model_bindings: Default::default(),
            permissions: PermissionIntent::Unspecified,
            launch_instructions: None,
            additional_instructions: merged_instructions(&table, "rust"),
            custom_hooks: vec![],
            role_policy: None,
        };
        let text = generate(&agent, None).unwrap().text;
        assert!(text.ends_with("\n\n  rust rule\n"), "{text:?}");
        assert!(!text.ends_with("\n\n"), "{text:?}");
    }

    #[test]
    fn a_package_named_all_takes_the_shared_entry_once() {
        let mut table = BTreeMap::new();
        table.insert("all".to_owned(), "fleet rule".to_owned());
        let merged = merged_instructions(&table, "all").unwrap();
        assert_eq!(merged.matches("fleet rule").count(), 1, "{merged}");
    }

    #[test]
    fn inherit_spellings_keep_each_harness_native_form() {
        use crate::model::{HarnessId, Scope};
        let scope = Scope::Global;
        for selector in ["inherit", "current", "parent"] {
            let source = parse_source_agent(&format!(
                "---\nname: rust\ndescription: Rust engineer\nmodel: {selector}\nrole: engineer\n---\nBody.\n"
            ))
            .unwrap();
            for harness in HarnessId::ALL {
                let agent = EffectiveAgent {
                    model_classes: Default::default(),
                    model_bindings: Default::default(),
                    source: &source,
                    harness,
                    scope: &scope,
                    skills: vec![],
                    permissions: PermissionIntent::Unspecified,
                    overrides: FrontmatterOverrides::default(),
                    launch_instructions: None,
                    additional_instructions: None,
                    custom_hooks: vec![],
                    role_policy: None,
                };
                let text = generate(&agent, None).unwrap().text;
                let model_lines: Vec<_> = text
                    .lines()
                    .filter(|line| line.starts_with("model:") || line.starts_with("model ="))
                    .collect();
                let expected = if harness == HarnessId::Claude {
                    vec!["model: inherit"]
                } else {
                    vec![]
                };
                assert_eq!(model_lines, expected, "{}: {selector}", harness.name());
            }
        }
    }

    /// One control per harness: a custom effort reaches the rendered file
    /// under that harness's own key, and a harness with no per-agent effort
    /// carries nothing rather than a key its loader will not read.
    #[test]
    fn a_custom_effort_round_trips_under_each_harness_key() {
        use crate::model::{HarnessId, Scope};
        let source = parse_source_agent(
            "---\nname: rust\ndescription: Rust engineer\nmodel: inherit\nrole: engineer\neffort: high\n---\nBody.\n",
        )
        .unwrap();
        let scope = Scope::Global;
        let overrides = FrontmatterOverrides {
            effort: Some("low".into()),
            ..FrontmatterOverrides::default()
        };
        let spelled = |harness: HarnessId| -> String {
            let agent = EffectiveAgent {
                model_classes: Default::default(),
                model_bindings: Default::default(),
                source: &source,
                harness,
                scope: &scope,
                skills: vec![],
                permissions: EffectiveAgent::intent(&source, &overrides),
                overrides: overrides.clone(),
                launch_instructions: None,
                additional_instructions: None,
                custom_hooks: vec![],
                role_policy: None,
            };
            generate(&agent, None).unwrap().text
        };
        let keyed = [
            (HarnessId::Claude, "effort: low\n"),
            (HarnessId::Codex, "model_reasoning_effort = \"low\"\n"),
            (HarnessId::Opencode, "reasoningEffort: low\n"),
            (HarnessId::Pi, "effort: low\n"),
        ];
        for (harness, line) in keyed {
            let text = spelled(harness);
            assert!(text.contains(line), "{}: {text}", harness.name());
            let source_line = line.replace("low", "high");
            assert!(!text.contains(&source_line), "{}: {text}", harness.name());
        }
        for harness in [HarnessId::Cursor, HarnessId::Gemini, HarnessId::Copilot] {
            let text = spelled(harness);
            assert!(
                !text.to_lowercase().contains("effort"),
                "{}: {text}",
                harness.name()
            );
        }
    }

    /// One control per harness: a provider-qualified model override reaches
    /// the file where the harness loads models by provider, and is refused
    /// at validation where the harness reaches one vendor.
    #[test]
    fn a_provider_qualified_model_lands_only_where_a_provider_is_named() {
        use crate::model::{HarnessId, Scope};
        use crate::render::validate::validate_agent;
        let source = parse_source_agent(
            "---\nname: rust\ndescription: Rust engineer\nmodel: inherit\nrole: engineer\n---\nBody.\n",
        )
        .unwrap();
        let scope = Scope::Global;
        let overrides = FrontmatterOverrides {
            model: Some("anthropic/claude-opus-5".into()),
            ..FrontmatterOverrides::default()
        };
        let rendered = |harness: HarnessId| -> String {
            let agent = EffectiveAgent {
                model_classes: Default::default(),
                model_bindings: Default::default(),
                source: &source,
                harness,
                scope: &scope,
                skills: vec![],
                permissions: EffectiveAgent::intent(&source, &overrides),
                overrides: overrides.clone(),
                launch_instructions: None,
                additional_instructions: None,
                custom_hooks: vec![],
                role_policy: None,
            };
            generate(&agent, None).unwrap().text
        };
        for harness in [HarnessId::Pi, HarnessId::Opencode] {
            let text = rendered(harness);
            assert!(
                text.contains("model: anthropic/claude-opus-5\n"),
                "{}: {text}",
                harness.name()
            );
            let findings = validate_agent(harness, "rust", &text);
            assert!(
                findings.iter().all(|f| !f.is_breakage()),
                "{}: {findings:?}",
                harness.name()
            );
        }
        for harness in [
            HarnessId::Claude,
            HarnessId::Codex,
            HarnessId::Gemini,
            HarnessId::Copilot,
        ] {
            let text = rendered(harness);
            assert!(
                text.contains("anthropic/claude-opus-5"),
                "{}: {text}",
                harness.name()
            );
            let findings = validate_agent(harness, "rust", &text);
            assert!(
                findings.iter().any(|f| f.is_breakage()),
                "{}: {text}",
                harness.name()
            );
        }
    }

    #[test]
    fn deny_tools_merge_while_other_fields_prefer_project() {
        let source = FrontmatterOverrides {
            model: Some("sonnet".into()),
            deny_tools: Some(vec!["WebSearch".into()]),
            ..FrontmatterOverrides::default()
        };
        let project = FrontmatterOverrides {
            model: Some("opus".into()),
            deny_tools: Some(vec!["WebFetch".into(), "WebSearch".into()]),
            ..FrontmatterOverrides::default()
        };
        let merged = merge_overrides(Some(&source), Some(&project));
        assert_eq!(merged.model.as_deref(), Some("opus"));
        assert_eq!(
            merged.deny_tools,
            Some(vec!["WebSearch".into(), "WebFetch".into()])
        );
    }

    /// The linked delivery's places, which no relocation variable moves:
    /// the shared tree for every tool that reads it, and its own directory
    /// for the two that do not. The copy delivery is `own_dir`'s answer,
    /// proved end to end against what an install actually wrote in
    /// `tests/agent_skill_roots.rs`.
    #[test]
    fn an_agent_reads_a_linked_skill_from_the_shared_tree() {
        let env = crate::env::Env::fake("/h", crate::env::FakeOs::Linux);
        let project = Scope::Project {
            root: std::path::PathBuf::from("/p"),
        };
        for harness in HarnessId::ALL {
            assert_eq!(
                skill_root(&env, harness, &project, Method::Symlink),
                ".agents/skills",
                "{harness:?} in a project"
            );
        }
        for harness in [
            HarnessId::Codex,
            HarnessId::Pi,
            HarnessId::Opencode,
            HarnessId::Gemini,
            HarnessId::Copilot,
        ] {
            assert_eq!(
                skill_root(&env, harness, &Scope::Global, Method::Symlink),
                "~/.agents/skills",
                "{harness:?} reads the shared global tree"
            );
        }
        assert_eq!(
            skill_root(&env, HarnessId::Claude, &Scope::Global, Method::Symlink),
            "~/.claude/skills"
        );
        assert_eq!(
            skill_root(
                &env,
                HarnessId::Antigravity,
                &Scope::Global,
                Method::Symlink
            ),
            "~/.gemini/config/skills"
        );
    }
}
