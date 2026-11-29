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

/// Evidence from reads that can contribute agents to the expansion. A
/// readable opt-out is evidence of a literal supplier, not a failed read.
#[derive(Debug, Default)]
pub(crate) struct Suppliers {
    held_back: BTreeSet<&'static str>,
    unread: BTreeSet<String>,
}

impl Suppliers {
    pub(crate) fn unread(&mut self, source: &str) {
        self.unread.insert(source.to_owned());
    }

    pub(crate) fn held_back(&mut self, kind: ItemKind, name: &str) {
        if kind == ItemKind::Agent
            && let Some((old, _)) = alias(name)
        {
            self.held_back.insert(old);
        }
    }

    pub(crate) fn decide(
        &self,
        manifest: &Manifest,
        declarations: &Uses,
        agent: impl Fn(&str) -> Option<ItemDecl>,
    ) -> Ownership {
        let mut enabled = manifest
            .sources
            .iter()
            .filter(|(_, decl)| decl.enabled)
            .map(|(name, _)| publisher(manifest, name));
        let only_official = enabled.next() == Some(Publisher::Kendex)
            && enabled.all(|source| source == Publisher::Kendex);
        let mut ownership = declarations.ownership.clone();
        for (old, new) in ALIASES {
            // An explicit legacy declaration chose its catalog. Preserve a
            // competing literal identity, including one held back by removal.
            if ownership.official.contains(old)
                || self.held_back.contains(old)
                || agent(old).is_some()
            {
                continue;
            }
            let current = agent(new).map(|decl| publisher(manifest, &decl.source));
            if current == Some(Publisher::Other) {
                continue;
            }
            if !self.unread.is_empty() {
                ownership.unresolved.insert(old);
            } else if current == Some(Publisher::Kendex) || only_official {
                ownership.official.insert(old);
            }
        }
        ownership
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ownership {
    official: BTreeSet<&'static str>,
    unresolved: BTreeSet<&'static str>,
}

impl Ownership {
    pub(crate) fn defer(&mut self, name: &'static str) {
        self.official.remove(name);
        self.unresolved.insert(name);
    }

    /// An assignment may change the supplier graph. Preview an eligible
    /// rename only when it has one assignment. A collision is judged after
    /// the catalog edits have settled and the alias ownership is established.
    pub(crate) fn assignment_aliases(
        &self,
        manifest: &Manifest,
    ) -> BTreeMap<&'static str, &'static str> {
        ALIASES
            .into_iter()
            .filter(|(old, new)| {
                self.official.contains(old)
                    && manifest.agent_skills.contains_key(*old)
                    && !manifest.agent_skills.contains_key(*new)
            })
            .collect()
    }

    pub(crate) fn affected_agents<'a>(
        &'a self,
        manifest: &'a Manifest,
    ) -> impl Iterator<Item = (&'static str, &'static str)> + 'a {
        ALIASES.into_iter().filter(|(old, new)| {
            self.unresolved.contains(old)
                && (manifest.is_held_back(ItemKind::Agent, old)
                    && !manifest.agents.contains_key(*new)
                    || manifest.agent_skills.contains_key(*old)
                    || manifest.agent_launch_instructions.contains_key(*old)
                    || manifest.agent_additional_instructions.contains_key(*old)
                    || manifest
                        .agent_frontmatter
                        .values()
                        .any(|agents| agents.contains_key(*old))
                    || manifest.custom_hooks.iter().any(|hook| match &hook.agents {
                        HookAgents::One(name) => name == old,
                        HookAgents::Many(names) => names.iter().any(|name| name == old),
                    }))
        })
    }
}

/// Notices are collected independently of the decision that authorizes a
/// consumer rewrite. Each deprecated name is reported once per plan.
#[derive(Debug, Default)]
pub(crate) struct Uses {
    pub(crate) ownership: Ownership,
    settings: BTreeMap<String, BTreeSet<String>>,
}

impl Uses {
    /// Rename explicit declaration keys before the planner selects pins.
    pub(crate) fn declarations(manifest: &mut Manifest) -> Result<Self> {
        let mut uses = Self::default();
        uses.ownership
            .official
            .extend(ALIASES.into_iter().filter_map(|(old, _)| {
                manifest
                    .agents
                    .get(old)
                    .is_some_and(|decl| publisher(manifest, &decl.source) == Publisher::Kendex)
                    .then_some(old)
            }));
        uses.keys(&mut manifest.agents, "kendex.toml: agents")?;
        Ok(uses)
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
        if self.ownership.official.contains(name)
            && let Some(new) = replacement(name)
        {
            self.record(name, setting);
            return new.to_owned();
        }
        name.to_owned()
    }

    fn keys<T>(&mut self, values: &mut BTreeMap<String, T>, section: &str) -> Result<()> {
        for (old, new) in ALIASES {
            if !self.ownership.official.contains(old) {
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

    pub(crate) fn references(
        &mut self,
        manifest: &mut Manifest,
        added: Option<&BTreeSet<crate::engine::Held>>,
    ) -> Result<()> {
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
            names.retain(|name| {
                let restore = self.ownership.official.contains(name.as_str())
                    && replacement(name).is_some_and(|new| {
                        added.is_some_and(|added| {
                            added.contains(&crate::engine::Held::Item {
                                kind: ItemKind::Agent,
                                name: new.to_owned(),
                            })
                        })
                    });
                if restore {
                    self.record(name, "kendex.toml: suppressed.agent");
                }
                !restore
            });
            for name in names.iter_mut() {
                *name = self.name(name, "kendex.toml: suppressed.agent");
            }
            if names.is_empty() {
                manifest.suppressed.remove(&ItemKind::Agent);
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
            let Some(new) = replacement(name)
                .filter(|_| official_catalog || self.ownership.official.contains(name))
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
            .ownership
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
