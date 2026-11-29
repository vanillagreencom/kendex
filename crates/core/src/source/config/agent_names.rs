//! Agent-name compatibility shared by catalog lookup and consumer planning.
//! Retain the old reads until the next major release; changelog.d/README.md's
//! release standard holds a removal that breaks a consumer to a major.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{CoreError, Result};
use crate::manifest::{HookAgents, LOCAL_SOURCE_NAME, Manifest};
use crate::model::{HarnessId, ItemKind};
use crate::quality::Publisher;
use crate::render::agent::{Selects, selects};
use crate::settings_file::{SettingsEdit, SettingsEditValue};

const ALIASES: [(&str, &str); 2] = [("generalist", "maintainer"), ("engineer", "runtime")];
const LINEAR_AGENT_LABELS: &str = "LINEAR_AGENT_LABELS";

fn replacement(name: &str) -> Option<&'static str> {
    ALIASES
        .iter()
        .find_map(|(old, new)| (*old == name).then_some(*new))
}

pub(crate) fn resolve<'a>(name: &'a str, provenance: &str) -> &'a str {
    replacement(name)
        .filter(|_| Publisher::of(provenance) == Publisher::Kendex)
        .unwrap_or(name)
}

fn official_source(manifest: &Manifest, source: &str) -> bool {
    crate::source::declared_provenance(manifest, source)
        .as_deref()
        .is_some_and(|provenance| Publisher::of(provenance) == Publisher::Kendex)
}

/// A planning pass collects all affected settings before emitting one notice
/// per old name. Repeated harness renders contribute no duplicate notice.
#[derive(Debug, Default)]
pub(crate) struct Uses {
    official: BTreeSet<&'static str>,
    settings: BTreeMap<String, BTreeSet<String>>,
}

impl Uses {
    pub(crate) fn new(manifest: &Manifest) -> Self {
        let official: BTreeSet<_> = manifest
            .sources
            .keys()
            .map(String::as_str)
            .filter(|source| official_source(manifest, source))
            .collect();
        // Bundles and the dependency walk can supply agents. Declarations
        // can also name a reserved source outside the subscription table.
        let official_roots = [
            &manifest.agents,
            &manifest.bundles,
            &manifest.skills,
            &manifest.hooks,
        ]
        .into_iter()
        .flat_map(BTreeMap::values)
        .all(|decl| official.contains(decl.source.as_str()));
        let only_official = !official.is_empty() && official.len() == manifest.sources.len();
        Self {
            official: ALIASES
                .into_iter()
                .filter(|(old, new)| {
                    if let Some(decl) = manifest.agents.get(*old) {
                        return official.contains(decl.source.as_str());
                    }
                    // An unused subscription cannot supply a competing agent.
                    // Require an explicit official target in a mixed scope.
                    official_roots
                        && (only_official
                            || manifest
                                .agents
                                .get(*new)
                                .is_some_and(|decl| official.contains(decl.source.as_str())))
                })
                .map(|(old, _)| old)
                .collect(),
            settings: BTreeMap::new(),
        }
    }

    fn record(&mut self, name: &str, setting: &str) {
        self.settings
            .entry(name.to_owned())
            .or_default()
            .insert(setting.to_owned());
    }

    fn name(&mut self, name: &str, setting: &str) -> String {
        if self.official.contains(name)
            && let Some(new) = replacement(name)
        {
            self.record(name, setting);
            return new.to_owned();
        }
        name.to_owned()
    }

    fn keys<T>(&mut self, values: &mut BTreeMap<String, T>, section: &str) -> Result<()> {
        for (old, new) in ALIASES {
            if !self.official.contains(old) {
                continue;
            }
            if values.contains_key(old) && values.contains_key(new) {
                return Err(CoreError::AgentAliasCollision {
                    old: old.to_owned(),
                    new: new.to_owned(),
                    setting: section.to_owned(),
                });
            }
            if let Some(value) = values.remove(old) {
                self.record(old, &format!("{section}.{old}"));
                values.insert(new.to_owned(), value);
            }
        }
        Ok(())
    }

    pub(crate) fn manifest(&mut self, manifest: &mut Manifest) -> Result<()> {
        let explicit: BTreeSet<_> = self
            .official
            .iter()
            .copied()
            .filter(|old| manifest.agents.contains_key(*old))
            .collect();
        self.keys(&mut manifest.agents, "kendex.toml: agents")?;
        self.keys(&mut manifest.agent_skills, "kendex.toml: agent-skills")?;
        self.keys(
            &mut manifest.agent_launch_instructions,
            "kendex.toml: agent-launch-instructions",
        )?;
        self.keys(
            &mut manifest.agent_additional_instructions,
            "kendex.toml: agent-additional-instructions",
        )?;
        self.suppressions(manifest);
        if let Some(forks) = manifest.forks.get_mut(&ItemKind::Agent) {
            self.keys(forks, "kendex.toml: forks.agent")?;
        }

        for (harness, agents) in &mut manifest.agent_frontmatter {
            self.keys(agents, &format!("kendex.toml: agent-frontmatter.{harness}"))?;
            for (agent, overrides) in agents {
                if let Some(names) = &mut overrides.allowed_subagents {
                    for name in names {
                        if harness == HarnessId::Pi.name() && !explicit.contains(name.as_str()) {
                            continue;
                        }
                        *name = self.name(
                            name,
                            &format!(
                                "kendex.toml: agent-frontmatter.{harness}.{agent}.allowed-subagents"
                            ),
                        );
                    }
                }
            }
        }
        for (index, hook) in manifest.custom_hooks.iter_mut().enumerate() {
            let names = match &mut hook.agents {
                HookAgents::One(name) => std::slice::from_mut(name),
                HookAgents::Many(names) => names.as_mut_slice(),
            };
            for name in names {
                if selects(name) == Selects::Named {
                    *name = self.name(name, &format!("kendex.toml: custom-hooks[{index}].agents"));
                }
            }
        }
        for (skill, instructions) in &mut manifest.skill_instructions {
            *instructions = self.labels(
                instructions,
                &format!("kendex.toml: skill-instructions.{skill}"),
            );
        }
        for (name, text) in &mut manifest.shared_text {
            *text = self.labels(text, &format!("kendex.toml: shared-text.{name}"));
        }
        for (command, instructions) in &mut manifest.command_instructions {
            *instructions = self.labels(
                instructions,
                &format!("kendex.toml: command-instructions.{command}"),
            );
        }
        for (section, agents) in [
            (
                "agent-launch-instructions",
                &mut manifest.agent_launch_instructions,
            ),
            (
                "agent-additional-instructions",
                &mut manifest.agent_additional_instructions,
            ),
        ] {
            for (agent, instructions) in agents {
                *instructions =
                    self.labels(instructions, &format!("kendex.toml: {section}.{agent}"));
            }
        }
        Ok(())
    }

    /// Apply the managed supplier decision to Pi's rendering input. The
    /// original manifest retains allowlists whose provenance came from expansion.
    pub(crate) fn pi_render_manifest(
        &mut self,
        manifest: &Manifest,
        legacy_reserved: impl Fn(&str) -> bool,
        canonical_provenance: impl Fn(&str) -> Option<String>,
    ) -> Option<Manifest> {
        let pi = HarnessId::Pi.name();
        let agents = manifest.agent_frontmatter.get(pi)?;
        let aliases: BTreeMap<_, _> = ALIASES
            .into_iter()
            .filter(|(old, new)| {
                agents.values().any(|overrides| {
                    overrides
                        .allowed_subagents
                        .as_ref()
                        .is_some_and(|names| names.iter().any(|name| name == old))
                }) && !legacy_reserved(old)
                    && canonical_provenance(new)
                        .is_some_and(|source| Publisher::of(&source) == Publisher::Kendex)
            })
            .collect();
        if aliases.is_empty() {
            return None;
        }
        let mut rendered = manifest.clone();
        for (agent, overrides) in rendered.agent_frontmatter.get_mut(pi)? {
            if let Some(names) = &mut overrides.allowed_subagents {
                for name in names {
                    if let Some(new) = aliases.get(name.as_str()) {
                        self.record(
                            name,
                            &format!(
                                "kendex.toml: agent-frontmatter.{pi}.{agent}.allowed-subagents"
                            ),
                        );
                        *name = (*new).to_owned();
                    }
                }
            }
        }
        Some(rendered)
    }

    /// Saved opt-outs retain their existing compatibility rule. An explicit
    /// local agent keeps its literal key even when it has a legacy spelling.
    fn suppressions(&mut self, manifest: &mut Manifest) {
        if let Some(names) = manifest.suppressed.get_mut(&ItemKind::Agent) {
            for name in names {
                let local = manifest
                    .agents
                    .get(name.as_str())
                    .is_some_and(|decl| decl.source == LOCAL_SOURCE_NAME);
                if !local && let Some(new) = replacement(name) {
                    self.record(name, "kendex.toml: suppressed.agent");
                    *name = new.to_owned();
                }
            }
        }
    }

    /// Only complete agent-label tokens change. A longer custom label such
    /// as agent:engineer-extra is not an alias.
    fn labels(&mut self, text: &str, setting: &str) -> String {
        self.rewrite_labels(text, setting, false)
    }

    pub(crate) fn catalog_labels(&mut self, text: &str, setting: &str, provenance: &str) -> String {
        if Publisher::of(provenance) != Publisher::Kendex {
            return text.to_owned();
        }
        self.rewrite_labels(text, setting, true)
    }

    fn rewrite_labels(&mut self, text: &str, setting: &str, official_catalog: bool) -> String {
        let mut output = String::with_capacity(text.len());
        let mut end = 0;
        for (start, _) in text.match_indices("agent:") {
            if start > 0 && label_char(text[..start].chars().next_back().unwrap_or(' ')) {
                continue;
            }
            let name_start = start + "agent:".len();
            let name_end = text[name_start..]
                .find(|c: char| !label_char(c))
                .map_or(text.len(), |offset| name_start + offset);
            let name = text[name_start..name_end].trim_end_matches('.');
            let name_end = name_start + name.len();
            let Some(new) =
                replacement(name).filter(|_| official_catalog || self.official.contains(name))
            else {
                continue;
            };
            output.push_str(&text[end..name_start]);
            output.push_str(new);
            self.record(name, setting);
            end = name_end;
        }
        output.push_str(&text[end..]);
        output
    }

    /// Use the original manifest's provenance for values this plan will write.
    pub(crate) fn settings_edits(&mut self, edits: &mut [SettingsEdit], path: &std::path::Path) {
        for edit in edits {
            if let SettingsEditValue::Set { value } = &mut edit.value
                && let Some(updated) = self.setting_value(&edit.key, value, path)
            {
                *value = updated;
            }
        }
    }

    fn setting_value(&mut self, key: &str, value: &str, path: &std::path::Path) -> Option<String> {
        if key != LINEAR_AGENT_LABELS {
            return None;
        }
        let updated = self.labels(value, &format!("{}: env.{key}", path.display()));
        (updated != value).then_some(updated)
    }

    /// The consumer taxonomy belongs to the consumer's settings file.
    /// Edit its value in place so comments and unrelated settings survive.
    pub(crate) fn settings(&mut self, text: &str, path: &std::path::Path) -> Result<String> {
        if !self
            .official
            .iter()
            .any(|old| text.contains(&format!("agent:{old}")))
        {
            return Ok(text.to_owned());
        }
        let mut doc: toml_edit::DocumentMut =
            text.parse()
                .map_err(|error: toml_edit::TomlError| CoreError::TomlParse {
                    path: path.to_path_buf(),
                    message: error.to_string(),
                })?;
        let Some(item) = doc
            .get_mut("env")
            .and_then(|env| env.get_mut(LINEAR_AGENT_LABELS))
        else {
            return Ok(text.to_owned());
        };
        let Some(value) = item.as_value_mut() else {
            return Ok(text.to_owned());
        };
        let Some(original) = value.as_str() else {
            return Ok(text.to_owned());
        };
        let Some(updated) = self.setting_value(LINEAR_AGENT_LABELS, original, path) else {
            return Ok(text.to_owned());
        };
        let decor = value.decor().clone();
        *value = toml_edit::Value::from(updated);
        *value.decor_mut() = decor;
        Ok(doc.to_string())
    }

    pub(crate) fn extend(&mut self, other: Self) {
        for (name, settings) in other.settings {
            self.settings.entry(name).or_default().extend(settings);
        }
    }

    pub(crate) fn warnings(&self) -> Vec<crate::engine::ItemWarning> {
        ALIASES.into_iter().filter_map(|(old, new)| {
            let settings = self.settings.get(old)?;
            Some(crate::engine::ItemWarning {
            kind: ItemKind::Agent,
            name: old.to_owned(),
            harness: None,
            message: format!("agent name '{old}' is deprecated; use '{new}'; legacy settings: {}", settings.iter().cloned().collect::<Vec<_>>().join(", ")),
            remedy: None,
            remediation: Some(format!("Rename '{old}' to '{new}' in the listed settings. Compatibility remains until the next major release.")),
            detail: None,
            })
        }).collect()
    }
}

fn label_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '/' | '.')
}
