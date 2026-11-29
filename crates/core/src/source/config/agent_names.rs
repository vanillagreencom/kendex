//! Agent-name compatibility shared by catalog lookup and consumer planning.
//! Retain the old reads until the next major release; changelog.d/README.md's
//! release standard holds a removal that breaks a consumer to a major.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{CoreError, Result};
use crate::manifest::{HookAgents, LOCAL_SOURCE_NAME, Manifest};
use crate::model::{HarnessId, ItemKind};
use crate::quality::Publisher;
use crate::render::agent::{Selects, selects};

const ALIASES: [(&str, &str); 2] = [("generalist", "maintainer"), ("engineer", "runtime")];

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

/// A planning pass collects all affected settings before emitting one notice
/// per old name. Repeated harness renders contribute no duplicate notice.
#[derive(Debug, Default)]
pub(crate) struct Uses {
    consumer: BTreeMap<&'static str, &'static str>,
    pi_delegates: BTreeMap<&'static str, &'static str>,
    settings: BTreeMap<String, BTreeSet<String>>,
}

impl Uses {
    pub(crate) fn new(manifest: &Manifest) -> Self {
        let official: BTreeSet<_> = manifest
            .sources
            .keys()
            .filter(|source| {
                crate::source::declared_provenance(manifest, source)
                    .is_some_and(|provenance| Publisher::of(&provenance) == Publisher::Kendex)
            })
            .collect();
        // An undeclared agent can come from a bundle or dependency, including
        // from a reserved source outside the subscription table.
        let only_official = !official.is_empty()
            && official.len() == manifest.sources.len()
            && [
                &manifest.agents,
                &manifest.bundles,
                &manifest.skills,
                &manifest.hooks,
            ]
            .into_iter()
            .flat_map(BTreeMap::values)
            .all(|decl| official.contains(&decl.source));
        let mut uses = Self::default();
        for (old, new) in ALIASES {
            if manifest
                .agents
                .get(old)
                .map_or(only_official, |decl| official.contains(&decl.source))
            {
                uses.consumer.insert(old, new);
                uses.pi_delegates.insert(old, new);
            } else if !manifest.agents.contains_key(old)
                && manifest
                    .agents
                    .get(new)
                    .is_some_and(|decl| official.contains(&decl.source))
            {
                // Pi can fall back to an explicitly selected official agent
                // after refresh removes a legacy dependency. The retention
                // pass can keep the legacy spelling while that copy remains.
                uses.pi_delegates.insert(old, new);
            }
        }
        uses
    }

    fn record(&mut self, name: &str, setting: &str) {
        self.settings
            .entry(name.to_owned())
            .or_default()
            .insert(setting.to_owned());
    }

    fn name(&mut self, name: &str, setting: &str) -> String {
        if let Some(&new) = self.consumer.get(name) {
            self.record(name, setting);
            return new.to_owned();
        }
        name.to_owned()
    }

    fn keys<T>(&mut self, values: &mut BTreeMap<String, T>, section: &str) -> Result<()> {
        for (old, _) in ALIASES {
            let Some(&new) = self.consumer.get(old) else {
                continue;
            };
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

    pub(crate) fn manifest(
        &mut self,
        manifest: &mut Manifest,
        retained_pi_aliases: &BTreeSet<String>,
    ) -> Result<()> {
        self.suppressions(manifest);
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
        if let Some(forks) = manifest.forks.get_mut(&ItemKind::Agent) {
            self.keys(forks, "kendex.toml: forks.agent")?;
        }

        for (harness, agents) in &mut manifest.agent_frontmatter {
            self.keys(agents, &format!("kendex.toml: agent-frontmatter.{harness}"))?;
            for (agent, overrides) in agents {
                if let Some(names) = &mut overrides.allowed_subagents {
                    for name in names {
                        let aliases = if harness == HarnessId::Pi.name() {
                            if retained_pi_aliases.contains(name) {
                                continue;
                            }
                            &self.pi_delegates
                        } else {
                            &self.consumer
                        };
                        if let Some(&new) = aliases.get(name.as_str()) {
                            self.record(
                                name,
                                &format!("kendex.toml: agent-frontmatter.{harness}.{agent}.allowed-subagents"),
                            );
                            *name = new.to_owned();
                        }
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

    // Saved removals carry a bare name. Keep their existing migration and
    // its exception for explicitly captured local agents.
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

    fn labels(&mut self, text: &str, setting: &str) -> String {
        self.rewrite_labels(text, setting, false)
    }

    pub(crate) fn catalog_labels(
        &mut self,
        text: &str,
        setting: &str,
        publisher: Publisher,
    ) -> String {
        match publisher {
            Publisher::Kendex => self.rewrite_labels(text, setting, true),
            Publisher::Other => text.to_owned(),
        }
    }

    /// Only complete agent-label tokens change. A longer custom label such
    /// as agent:engineer-extra is not an alias.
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
            let new = if official_catalog {
                replacement(name)
            } else {
                self.consumer.get(name).copied()
            };
            let Some(new) = new else {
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
            .consumer
            .keys()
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
        for (name, settings) in other.settings {
            self.settings.entry(name).or_default().extend(settings);
        }
    }

    pub(crate) fn warnings(&self) -> Vec<crate::engine::ItemWarning> {
        self.settings.iter().filter_map(|(old, settings)| {
            let new = replacement(old)?;
            Some(crate::engine::ItemWarning {
            kind: ItemKind::Agent,
            name: old.clone(),
            harness: None,
            message: format!("agent name '{old}' is deprecated; use '{new}'; legacy settings: {}", settings.iter().cloned().collect::<Vec<_>>().join(", ")),
            remedy: None,
            remediation: Some(format!("Rename '{old}' to '{new}' in the listed settings. Compatibility remains until the next major release.")),
            detail: None,
            })
        }).collect()
    }

    /// Legacy names the normal manifest pass would rewrite in a Pi allowlist.
    pub(crate) fn pi_allowlist_aliases<'a>(
        &self,
        manifest: &'a Manifest,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        manifest
            .agent_frontmatter
            .get(HarnessId::Pi.name())
            .into_iter()
            .flatten()
            .flat_map(move |(caller, overrides)| {
                let caller = self
                    .consumer
                    .get(caller.as_str())
                    .copied()
                    .unwrap_or(caller);
                overrides
                    .allowed_subagents
                    .iter()
                    .flatten()
                    .filter_map(move |name| {
                        self.pi_delegates
                            .contains_key(name.as_str())
                            .then_some((caller, name.as_str()))
                    })
            })
    }
}

fn label_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '/' | '.')
}
