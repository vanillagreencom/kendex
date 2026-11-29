//! Agent-name compatibility shared by catalog lookup and consumer planning.
//! Retain the old reads until the next major release; changelog.d/README.md's
//! release standard holds a removal that breaks a consumer to a major.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{CoreError, Result};
use crate::manifest::{HookAgents, ItemDecl, Manifest};
use crate::model::ItemKind;
use crate::quality::Publisher;
use crate::render::agent::{Selects, selects};

const ALIASES: [(&str, &str); 2] = [("generalist", "maintainer"), ("engineer", "runtime")];

fn replacement(name: &str) -> Option<&'static str> {
    alias(name).map(|(_, new)| new)
}

fn alias(name: &str) -> Option<(&'static str, &'static str)> {
    ALIASES.into_iter().find(|(old, _)| *old == name)
}

pub(crate) fn resolve<'a>(name: &'a str, provenance: &str) -> &'a str {
    replacement(name)
        .filter(|_| Publisher::of(provenance) == Publisher::Kendex)
        .unwrap_or(name)
}

pub(crate) fn legacy_name(name: &str, provenance: &str) -> Option<&'static str> {
    ALIASES
        .into_iter()
        .find_map(|(old, new)| (name == new && resolve(old, provenance) == new).then_some(old))
}

fn publisher(manifest: &Manifest, source: &str) -> Publisher {
    crate::source::declared_provenance(manifest, source)
        .as_deref()
        .map_or(Publisher::Other, Publisher::of)
}

/// A planning pass collects all affected settings before emitting one notice
/// per old name. Repeated harness renders contribute no duplicate notice.
#[derive(Debug, Default)]
pub(crate) struct Uses {
    official: BTreeSet<&'static str>,
    held_back: BTreeMap<&'static str, String>,
    settings: BTreeMap<String, BTreeSet<String>>,
}

impl Uses {
    /// Rename explicit declaration keys before the planner selects pins.
    pub(crate) fn declarations(manifest: &mut Manifest) -> Result<Self> {
        let mut uses = Self {
            official: ALIASES
                .into_iter()
                .filter(|(old, _)| {
                    manifest
                        .agents
                        .get(*old)
                        .is_some_and(|decl| publisher(manifest, &decl.source) == Publisher::Kendex)
                })
                .map(|(old, _)| old)
                .collect(),
            ..Self::default()
        };
        uses.keys(&mut manifest.agents, "kendex.toml: agents")?;
        Ok(uses)
    }

    /// A suppressed agent is absent from the graph. One known supplier
    /// is enough to protect the spelling that keeps it out.
    pub(crate) fn held_back(&mut self, kind: ItemKind, name: &str, provenance: &str) {
        if kind == ItemKind::Agent
            && let Some((old, _)) = alias(name)
        {
            self.held_back
                .entry(old)
                .or_insert_with(|| provenance.to_owned());
        }
    }

    pub(crate) fn use_expansion(
        &mut self,
        manifest: &Manifest,
        declarations: &Self,
        complete: bool,
        agent: impl Fn(&str) -> Option<ItemDecl>,
    ) {
        let mut enabled = manifest
            .sources
            .iter()
            .filter(|(_, decl)| decl.enabled)
            .map(|(name, _)| publisher(manifest, name));
        let only_official = enabled.next() == Some(Publisher::Kendex)
            && enabled.all(|source| source == Publisher::Kendex);
        self.official = ALIASES
            .into_iter()
            .filter(|(old, new)| {
                // An explicit old key chose its catalog. A derived old
                // name keeps its spelling even when it is held back. A
                // short read cannot establish that a legacy owner is absent.
                declarations.official.contains(old)
                    || complete
                        && !self.held_back.contains_key(old)
                        && agent(old).is_none()
                        && agent(new).map_or(only_official, |decl| {
                            publisher(manifest, &decl.source) == Publisher::Kendex
                        })
            })
            .map(|(old, _)| old)
            .collect();
    }

    fn record(&mut self, name: &str, setting: &str) {
        self.settings
            .entry(name.to_owned())
            .or_default()
            .insert(setting.to_owned());
    }

    pub(crate) fn add_request<'a>(&mut self, name: &'a str, provenance: &str) -> &'a str {
        let current = resolve(name, provenance);
        if current != name {
            self.record(name, "add: requested agent");
        }
        current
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

    pub(crate) fn references(&mut self, manifest: &mut Manifest) -> Result<()> {
        self.keys(&mut manifest.agent_skills, "kendex.toml: agent-skills")?;
        self.keys(
            &mut manifest.agent_launch_instructions,
            "kendex.toml: agent-launch-instructions",
        )?;
        self.keys(
            &mut manifest.agent_additional_instructions,
            "kendex.toml: agent-additional-instructions",
        )?;
        if let Some(names) = manifest.suppressed.get_mut(&ItemKind::Agent) {
            for name in names {
                *name = self.name(name, "kendex.toml: suppressed.agent");
            }
        }
        if let Some(forks) = manifest.forks.get_mut(&ItemKind::Agent) {
            self.keys(forks, "kendex.toml: forks.agent")?;
        }

        for (harness, agents) in &mut manifest.agent_frontmatter {
            self.keys(agents, &format!("kendex.toml: agent-frontmatter.{harness}"))?;
            for (agent, overrides) in agents {
                if let Some(names) = &mut overrides.allowed_subagents {
                    for name in names {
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

    /// The consumer taxonomy is an existing setting, not a template default.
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
            .and_then(|env| env.get_mut("LINEAR_AGENT_LABELS"))
        else {
            return Ok(text.to_owned());
        };
        let Some(value) = item.as_value_mut() else {
            return Ok(text.to_owned());
        };
        let Some(original) = value.as_str() else {
            return Ok(text.to_owned());
        };
        let updated = self.labels(
            original,
            &format!("{}: env.LINEAR_AGENT_LABELS", path.display()),
        );
        if original == updated {
            return Ok(text.to_owned());
        }
        let decor = value.decor().clone();
        *value = toml_edit::Value::from(updated);
        *value.decor_mut() = decor;
        Ok(doc.to_string())
    }

    pub(crate) fn extend(&mut self, other: Self) {
        // A manifest update can remove the item that proved its own alias,
        // but the saved settings still need the decision from that pass.
        self.official.extend(other.official);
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
