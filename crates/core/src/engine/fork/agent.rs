//! Capture an edited agent as publisher frontmatter plus a source-relative body.
//! Catalog settings outside the file move into the manifest with the fork.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};
use crate::hash::RenderedIdentity;
use crate::lock::{Lock, entry_key};
use crate::manifest::FrontmatterOverrides;
use crate::model::{HarnessId, ItemKind, Scope};

use crate::render::agent::{
    BodyPaths, EffectiveAgent, Role, SourceAgent, hooks_for_agent, merge_overrides,
    merged_instructions, merged_instructions_with, parse_source_agent,
};

use super::ForkOf;
use super::stated::{LEGACY_CLAUDE_QUESTION_DENY, Stated, carry_settings, stated};
use crate::engine::agent_carry::{AgentCarry, agent_carry};

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;

/// The local source bytes and catalog values a captured agent needs.
pub(super) struct CapturedAgent {
    pub bytes: Vec<u8>,
    pub carry: Option<AgentCarry>,
    /// What these captured bytes render back to for this harness. A fork
    /// writes it over the install and is done; an absorb keeps the
    /// install, so it has to know whether the two are the same text.
    pub rendering: String,
    /// The catalog revision those bytes came from.
    pub read_at: Option<String>,
}

/// Capture the edited agent, refusing a fork that would widen its access.
pub(super) fn capture_agent(of: &ForkOf, edited: &Path) -> Result<CapturedAgent> {
    let ForkOf {
        env,
        scope,
        decl,
        name,
        installed_as,
        harness,
        ..
    } = *of;
    // What this scope's last install recorded. An absent record already
    // loads as an empty current one, which is the answer for a scope that
    // has installed nothing yet; a corrupt or too-new one is an error and
    // is raised, because reconstructing an agent from the manifest default
    // would rewrite its skill paths on a guess.
    let installed = crate::lock::load(&crate::lock::lock_path(env, scope))?;
    let published = published(of, &installed)?;
    let around = gather_around(of, &published, &installed)?;
    let refused = |problem: String| CoreError::ForkWidensAccess {
        name: crate::names::shown(name),
        problem,
    };
    let render_refused = |problem: String| {
        refused(format!(
            "the access settings its {} renderer rejected: {problem}",
            harness.display_name()
        ))
    };
    let edited_text = std::fs::read_to_string(edited).map_err(|e| CoreError::io(edited, e))?;
    let record = InstalledAgent {
        of,
        edited,
        published: &published,
        installed: &installed,
    };
    let mut on_disk = stated(harness, &edited_text).map_err(|problem| {
        refused(format!(
            "the tool settings its {} file states: its frontmatter cannot be read ({problem})",
            harness.display_name()
        ))
    })?;
    let recorded = record.recognize(&around, &on_disk);
    let previous_pi = recorded
        .as_ref()
        .filter(|recorded| recorded.version == RenderVersion::PreviousPiDefaults);
    let exact_denies = previous_pi.is_some();
    let retained = on_disk.retained_deny_overrides(previous_pi.map(|recorded| &recorded.stated));
    let wrappers = record
        .capture_wrappers(&around, recorded.as_ref())
        .map_err(&render_refused)?;
    let local_root = crate::source::local_source_root(env, scope);
    let local_path = super::local_item(env, scope, ItemKind::Agent, installed_as);
    let paths = local_body_paths(of, &local_root, &local_path, edited);
    let bytes = source_form(&published.bytes, &edited_text, name, &wrappers, paths)?;
    let captured = parse_source_agent(&String::from_utf8_lossy(&bytes))
        .map_err(|problem| unreadable(name, &decl.source, problem))?;
    let named = SourceAgent {
        name: installed_as.to_owned(),
        ..captured.clone()
    };
    let prospective = retained.deny_tools.as_ref().map(|_| Around {
        overrides: merge_overrides(Some(&around.overrides), Some(&retained)),
        ..around.clone()
    });
    let fork_inputs = prospective.as_ref().unwrap_or(&around);
    let rendering =
        render(scope, &named, harness, fork_inputs, Some(paths)).map_err(render_refused)?;
    let after = stated(harness, &rendering)
        .map_err(|problem| refused(format!("its own rendering reads back as {problem}")))?;
    let unresolved_denies = on_disk.has_legacy_deny(harness)
        && recorded
            .as_ref()
            .is_none_or(|render| render.version != RenderVersion::Current);
    let settings_refused = |problem: String| {
        if unresolved_denies {
            refused(format!(
                "{problem}. Keep a copy of the edits and re-create the agent from its source"
            ))
        } else {
            refused(problem)
        }
    };
    let recorded = if harness == HarnessId::Pi {
        record
            .pi_access(&around, recorded, &mut on_disk, &after)
            .map_err(&settings_refused)?
    } else {
        recorded.map(|render| render.stated)
    };
    let changed = carry_settings(harness, &on_disk, &after, recorded.as_ref(), exact_denies)
        .map_err(settings_refused)?;
    let changed = merge_overrides(Some(&retained), Some(&changed));
    let carry = published
        .carry
        .unwrap_or_default()
        .over(harness.name(), changed);
    Ok(CapturedAgent {
        bytes,
        carry: (!carry.is_empty()).then_some(carry),
        read_at: published.read_at,
        rendering,
    })
}

fn gather_around<'a>(
    of: &ForkOf<'a>,
    published: &Published,
    installed: &Lock,
) -> Result<Around<'a>> {
    let ForkOf {
        env,
        scope,
        manifest,
        name,
        harness,
        ..
    } = *of;
    let required = published
        .carry
        .as_ref()
        .map(AgentCarry::skills)
        .unwrap_or_default();
    Ok(Around {
        model_classes: crate::manifest::model_class_overrides(env, scope, manifest)?,
        model_bindings: crate::manifest::model_bindings(env, scope, manifest)?,
        skills: required_skills(of, installed, &required)?,
        overrides: published.overrides.clone(),
        launch: merged_instructions(&manifest.agent_launch_instructions, name),
        additional: merged_instructions(&manifest.agent_additional_instructions, name),
        hooks: hooks_for_agent(env, scope, harness, manifest, &published.agent),
    })
}

fn required_skills(
    of: &ForkOf,
    installed: &Lock,
    required: &[String],
) -> Result<Vec<crate::render::agent::RequiredSkill>> {
    let ForkOf {
        env,
        scope,
        manifest,
        name,
        harness,
        ..
    } = *of;
    // A fork reads back an installation, so the record of what was
    // written is the authority: a set's members are in the lock under
    // their own delivery and in no `[skills.<name>]` table. The delivery
    // is this machine's half of the record, and a skill recorded here
    // without it — a fresh clone, a cleared cache — is refused for the
    // same reason a record this build cannot read is: the manifest's
    // answer is the guess the refusal above exists to avoid. The next
    // apply records the delivery, and the fork goes through after it.
    let delivered = |skill: &str| {
        installed
            .entries
            .get(&crate::lock::entry_key(ItemKind::Skill, skill, harness))
            .map(|entry| entry.machine.as_ref().map(|machine| machine.method))
    };
    if let Some(skill) = required.iter().find(|skill| delivered(skill) == Some(None)) {
        return Err(CoreError::ForkDeliveryUnrecorded {
            name: crate::names::shown(name),
            skill: crate::names::shown(skill),
        });
    }
    Ok(crate::engine::desired_agent::required_skills(
        env,
        scope,
        harness,
        manifest,
        |skill| delivered(skill).flatten(),
        required,
    ))
}

fn local_body_paths<'a>(
    of: &'a ForkOf,
    local_root: &'a Path,
    local_path: &'a Path,
    edited: &'a Path,
) -> BodyPaths<'a> {
    BodyPaths {
        source: local_path,
        source_root: local_root,
        rendered: edited,
        install_root: match of.scope {
            Scope::Project { root } => root,
            Scope::Global => &of.env.home,
        },
    }
}

struct Published {
    bytes: Vec<u8>,
    agent: SourceAgent,
    carry: Option<AgentCarry>,
    overrides: FrontmatterOverrides,
    read_at: Option<String>,
    pi_delegation: Option<PiDelegation>,
    legacy_claude_role_deny: bool,
    legacy_pi_reviewer_rule: bool,
    legacy_pi_delegates: Option<Vec<String>>,
    source: PathBuf,
    sealed: crate::source_read::SealedSource,
}

struct PiDelegation {
    declared: Vec<String>,
    changed: Option<String>,
    unavailable: Option<String>,
}

fn published(of: &ForkOf, installed: &Lock) -> Result<Published> {
    let ForkOf {
        env,
        scope,
        manifest,
        decl,
        name,
        harness,
        ..
    } = *of;
    let super::PublishedItem {
        sealed,
        config,
        path,
        commit,
    } = super::published_item(of)?;
    let bytes = sealed.read(&path)?;
    let agent = parse_source_agent(&String::from_utf8_lossy(&bytes))
        .map_err(|problem| unreadable(name, &decl.source, problem))?;
    let in_scope = crate::engine::ScopeSkills::of(env, scope, manifest)?;
    let carry = agent_carry(manifest, &sealed, &config, name, &bytes, &in_scope)?;
    let mut overrides = merge_overrides(
        carry.as_ref().and_then(|carry| carry.overrides(harness)),
        manifest
            .agent_frontmatter
            .get(harness.name())
            .and_then(|by_agent| by_agent.get(name)),
    );
    let legacy_claude_role_deny = harness == HarnessId::Claude
        && config.role_policy.is_none()
        && overrides.role_deny_tools.is_none()
        && agent.role != Some(Role::Planner);
    let legacy_pi_reviewer_rule = harness == HarnessId::Pi
        && config.role_policy.is_none()
        && overrides.role_deny_tools.is_none()
        && agent.role == Some(Role::Reviewer);
    // The old Pi planner filtered only its inferred delegate. Declared
    // names reached the renderer without an installed-name conversion.
    let legacy_pi_delegates = (harness == HarnessId::Pi)
        .then(|| overrides.allowed_subagents.clone())
        .flatten();
    let mut changed_target = None;
    let mut unavailable_target = None;
    let mut declared_targets = Vec::new();
    crate::engine::desired_agent::resolve_delegates(
        harness,
        agent.role,
        config.role_policy.as_ref(),
        &mut overrides,
        |name| {
            declared_targets.push(name.to_owned());
            let entries = installed.entries.values().filter(|entry| {
                entry.enabled
                    && entry.harness == HarnessId::Pi
                    && entry.kind == ItemKind::Agent
                    && crate::harness::rendered_name(HarnessId::Pi, &entry.name) == name
            });
            let mut discoverable = false;
            for entry in entries {
                let mut unchanged = false;
                for path in crate::engine::pi_delegate_files(env, scope, entry) {
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    discoverable |= crate::engine::pi_delegate_text(&text, name);
                    unchanged |= entry.rendered_hash.as_ref().is_some_and(|hash| {
                        RenderedIdentity::observed_files(
                            &path,
                            &[(PathBuf::new(), text.into_bytes())],
                            true,
                        )
                        .matches(hash)
                    });
                }
                if !unchanged && changed_target.is_none() {
                    changed_target = Some(name.to_owned());
                }
            }
            if !discoverable && unavailable_target.is_none() {
                unavailable_target = Some(name.to_owned());
            }
            discoverable
        },
    );
    let pi_delegation = (!declared_targets.is_empty()).then_some(PiDelegation {
        declared: declared_targets,
        changed: changed_target,
        unavailable: unavailable_target,
    });
    Ok(Published {
        read_at: commit,
        agent,
        overrides,
        carry,
        bytes,
        pi_delegation,
        legacy_claude_role_deny,
        legacy_pi_reviewer_rule,
        legacy_pi_delegates,
        source: path,
        sealed,
    })
}

struct InstalledAgent<'a, 'of> {
    of: &'a ForkOf<'of>,
    edited: &'a Path,
    published: &'a Published,
    installed: &'a Lock,
}

struct RecordedRender<'a> {
    around: Around<'a>,
    stated: Stated,
    version: RenderVersion,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RenderVersion {
    Current,
    Previous,
    PreviousPiDefaults,
}

impl InstalledAgent<'_, '_> {
    fn entry(&self) -> Option<&crate::lock::LockEntry> {
        self.installed
            .entries
            .get(&entry_key(ItemKind::Agent, self.of.name, self.of.harness))
    }

    fn matches(&self, around: &Around, legacy: bool) -> Option<Stated> {
        let of = self.of;
        let hash = self.entry()?.rendered_hash.as_ref()?;
        let published = self.published;
        let rendered_name = crate::harness::rendered_name(of.harness, of.name);
        let namespaced = crate::engine::desired_agent::installed_under(
            &published.agent,
            of.name,
            &rendered_name,
        );
        let paths = self.paths();
        let source = namespaced.as_ref().unwrap_or(&published.agent);
        let effective = effective(of.scope, source, of.harness, around);
        let rendered = if legacy && of.harness == HarnessId::Pi {
            crate::render::agent::generate_previous_pi(&effective, paths)
        } else {
            crate::render::agent::generate(&effective, Some(paths))
        }
        .ok()?;
        let recorded = stated(of.harness, &rendered.text).ok()?;
        RenderedIdentity::rendered(self.edited, &[(PathBuf::new(), rendered.text.into_bytes())])
            .matches(hash)
            .then_some(recorded)
    }

    fn paths(&self) -> BodyPaths<'_> {
        BodyPaths {
            source: &self.published.source,
            source_root: self.published.sealed.root(),
            rendered: self.edited,
            install_root: match self.of.scope {
                Scope::Project { root } => root,
                Scope::Global => &self.of.env.home,
            },
        }
    }

    fn capture_wrappers(
        &self,
        around: &Around,
        recorded: Option<&RecordedRender<'_>>,
    ) -> std::result::Result<Wrappers, String> {
        let of = self.of;
        let source = &self.published.agent;
        let edges = |around: &Around| wrapper(of.scope, source, of.harness, around);
        let current = edges(around)?;
        let original = render(of.scope, source, of.harness, around, Some(self.paths()))?;
        let authored = current
            .as_ref()
            .and_then(|(before, after)| {
                crate::frontmatter::split(&original)
                    .ok()?
                    .1
                    .strip_prefix(before)?
                    .strip_suffix(after)
            })
            .unwrap_or_default()
            .replace("\r\n", "\n");
        let edges = match recorded.filter(|recorded| recorded.version != RenderVersion::Current) {
            Some(recorded) => [edges(&recorded.around)?, None],
            None => [edges(&verbatim_instructions(of, around))?, current],
        };
        Ok(Wrappers { edges, authored })
    }

    fn recognize<'a>(&self, around: &Around<'a>, on_disk: &Stated) -> Option<RecordedRender<'a>> {
        if let Some(stated) = self.matches(around, false) {
            return Some(RecordedRender {
                around: around.clone(),
                stated,
                version: RenderVersion::Current,
            });
        }
        let mut current = verbatim_instructions(self.of, around);
        if let Some(stated) = self.matches(&current, false) {
            return Some(RecordedRender {
                around: current,
                stated,
                version: RenderVersion::Current,
            });
        }
        self.restore_legacy_inputs(&mut current)?;
        for version in [RenderVersion::Previous, RenderVersion::PreviousPiDefaults] {
            if version == RenderVersion::PreviousPiDefaults {
                self.restore_legacy_pi_defaults(&mut current)?;
            }
            if current.launch != around.launch || current.additional != around.additional {
                let trimmed = Around {
                    launch: around.launch.clone(),
                    additional: around.additional.clone(),
                    ..current.clone()
                };
                if let Some(recorded) = self.recognize_legacy(&trimmed, on_disk, version) {
                    return Some(recorded);
                }
            }
            if let Some(recorded) = self.recognize_legacy(&current, on_disk, version) {
                return Some(recorded);
            }
        }
        None
    }

    fn recognize_legacy<'a>(
        &self,
        current: &Around<'a>,
        on_disk: &Stated,
        version: RenderVersion,
    ) -> Option<RecordedRender<'a>> {
        if let Some(stated) = self.matches(current, true) {
            return Some(RecordedRender {
                around: current.clone(),
                stated,
                version,
            });
        }
        if self.of.harness != HarnessId::Pi {
            return None;
        }
        let mut current = current.clone();
        current.overrides.allowed_subagents = Some(on_disk.subagents.clone().unwrap_or_default());
        let stated = self.matches(&current, true)?;
        Some(RecordedRender {
            around: current,
            stated,
            version,
        })
    }

    fn restore_legacy_inputs(&self, around: &mut Around<'_>) -> Option<()> {
        let of = self.of;
        around.overrides.prompt_prefix = Some(crate::render::command::GENERATED_BANNER.to_owned());
        if crate::mapping::declared_skills(of.manifest, of.name).is_none()
            && let Some(skills) = self.entry()?.upstream_skills.as_deref()
        {
            around.skills = required_skills(of, self.installed, skills).ok()?;
        }
        if of.harness == HarnessId::Claude {
            self.restore_legacy_model(around)?;
            around.overrides.pane.get_or_insert(matches!(
                self.published.agent.role,
                Some(Role::Engineer | Role::Planner)
            ));
            if self.published.legacy_claude_role_deny {
                around.overrides.role_deny_tools =
                    Some(vec![LEGACY_CLAUDE_QUESTION_DENY.to_owned()]);
            }
        }
        if let Some(delegates) = &self.published.legacy_pi_delegates {
            around.overrides.allowed_subagents = Some(delegates.clone());
        }
        Some(())
    }

    fn restore_legacy_pi_defaults(&self, around: &mut Around<'_>) -> Option<()> {
        if self.of.harness != HarnessId::Pi {
            return None;
        }
        if self.published.legacy_pi_reviewer_rule {
            around.overrides.role_deny_tools =
                Some(vec!["question".to_owned(), "tasks_write".to_owned()]);
            self.restore_legacy_model(around)?;
            return Some(());
        }
        if self.published.agent.role == Some(Role::Planner) && self.restore_legacy_model(around)? {
            return Some(());
        }
        None
    }

    fn restore_legacy_model(&self, around: &mut Around<'_>) -> Option<bool> {
        if around.overrides.model.is_some() || self.published.agent.model != "inherit" {
            return Some(false);
        }
        let text = std::str::from_utf8(&self.published.bytes).ok()?;
        let (yaml, _) = crate::frontmatter::split(text).ok()?;
        let header = crate::frontmatter::parse_tolerant(yaml).ok()?;
        let model = header
            .map
            .get("model")
            .and_then(crate::frontmatter::Value::as_str);
        let defaulted = model.is_none_or(|model| model.trim().is_empty());
        if defaulted {
            around.overrides.model = Some("sonnet".to_owned());
        }
        Some(defaulted)
    }

    fn matches_with_delegates(&self, around: &Around, delegates: &[String]) -> Option<Stated> {
        let mut historical = around.clone();
        historical.overrides.allowed_subagents = Some(delegates.to_vec());
        self.matches(&historical, false)
    }

    fn pi_access(
        &self,
        around: &Around,
        recorded: Option<RecordedRender<'_>>,
        on_disk: &mut Stated,
        after: &Stated,
    ) -> std::result::Result<Option<Stated>, String> {
        let list_differs = on_disk.subagents != after.subagents;
        let target = self.published.pi_delegation.as_ref();
        let unavailable = target.filter(|target| target.unavailable.is_some());
        let historical = if let Some(recorded) = recorded {
            if recorded.version == RenderVersion::Current {
                return Ok(Some(recorded.stated));
            }
            Some((recorded.stated, true))
        } else {
            let held = if list_differs {
                self.matches_with_delegates(
                    around,
                    on_disk.subagents.as_deref().unwrap_or_default(),
                )
            } else {
                None
            };
            // The caller may have been held from when all declared targets
            // were live. Only its recorded hash can establish that list.
            held.or_else(|| self.matches_with_delegates(around, &unavailable?.declared))
                .map(|stated| (stated, false))
        };
        if let Some((recorded, legacy)) = historical {
            let held_delegates = list_differs && on_disk.subagents == recorded.subagents;
            let removed_delegates = on_disk.subagents.as_ref().is_none_or(Vec::is_empty)
                && recorded.subagents.is_some();
            // The current renderer's empty delegate list accounts for this
            // deny while the caller is held. Older denies can match a
            // publisher's deny byte for byte, and a transfer can change
            // the commit in the lock without changing the installed file.
            if !legacy && held_delegates && recorded.subagents.is_none() {
                on_disk
                    .forget_generated_denies(&recorded, &[crate::render::agent::pi::DELEGATE_TOOL]);
            }
            if !list_differs || held_delegates || removed_delegates {
                return Ok(Some(recorded));
            }
        }
        if !target.is_some_and(|target| {
            list_differs || target.changed.is_some() || target.unavailable.is_some()
        }) {
            return Ok(None);
        }
        let problem = match target.and_then(|target| target.changed.as_ref().or(target.unavailable.as_ref())) {
            Some(target) => format!(
                "the recorded Pi delegation while '{}' is changed or unavailable. Restore the previous Pi delegate settings or files",
                crate::names::shown(target)
            ),
            None => "the recorded Pi delegation after its effective list changed. Restore the previous Pi delegate settings or files".to_owned(),
        };
        Err(format!(
            "{problem}, run `kendex apply` without discarding this agent's edits, and then try again"
        ))
    }
}

fn unreadable(name: &str, source_name: &str, problem: String) -> CoreError {
    CoreError::ItemNotInSource {
        name: name.to_owned(),
        source_name: format!("{source_name} has no readable agent file for it — {problem}"),
    }
}

fn source_form(
    published: &[u8],
    edited: &str,
    name: &str,
    wrappers: &Wrappers,
    paths: BodyPaths<'_>,
) -> Result<Vec<u8>> {
    let refused = |problem: String| CoreError::ForkNameUnusable {
        name: crate::names::shown(name),
        problem,
    };
    let published = std::str::from_utf8(published)
        .map_err(|_| refused("the catalog's file for it is not text".to_owned()))?;
    let (frontmatter, _) = crate::frontmatter::split(published).map_err(refused)?;
    let body = crate::frontmatter::split(edited)
        .map(|(_, body)| body)
        .unwrap_or(edited);
    let prose = prose(body, wrappers);
    let (prose, _) = crate::render::agent::rebase(
        &prose,
        BodyPaths {
            source: paths.rendered,
            source_root: paths.install_root,
            rendered: paths.source,
            install_root: paths.source_root,
        },
    );
    Ok(format!("---\n{frontmatter}---\n\n{prose}").into_bytes())
}

/// The edited body with the generated wrapper removed. A wrapper only
/// comes off when it still stands whole at that edge, and the generated
/// banner comes off inside it, being the first thing the rendered prefix
/// holds. Everything else is the person's text and stays byte-for-byte as
/// the rendered harness said it, including that harness's vocabulary and
/// any line of theirs that reads like a banner.
fn prose(body: &str, wrappers: &Wrappers) -> String {
    // The renderer writes LF; compare each edge in the saved convention
    // while retaining slices of the original text for the person's body.
    let as_saved = |edge: &str| match crlf(body) {
        true => edge.replace('\n', "\r\n"),
        false => edge.to_owned(),
    };
    // Each edge can still have the verbatim instruction whitespace an
    // earlier rendering wrote. Match either complete wrapper, never a
    // whitespace-normalized version of the person's edited section.
    let kept = wrappers
        .edges
        .iter()
        .flatten()
        .find_map(|(before, _)| {
            let rest = body.strip_prefix(as_saved(before).as_str())?;
            let authored_edge = before.trim_start_matches('\n');
            let edge = Boundary::Start;
            let authored = edge.copies(&wrappers.authored, &authored_edge.replace("\r\n", "\n"));
            Some(
                if authored > 0 && authored > edge.copies(rest, &as_saved(authored_edge)) {
                    body
                } else {
                    rest
                },
            )
        })
        .unwrap_or(body);
    let kept = wrappers
        .edges
        .iter()
        .flatten()
        .find_map(|(_, after)| {
            let rest = kept.strip_suffix(as_saved(after).as_str())?;
            let authored_edge = after.trim_end_matches('\n');
            let edge = Boundary::End;
            let authored = edge.copies(&wrappers.authored, &authored_edge.replace("\r\n", "\n"));
            Some(
                if authored > 0 && authored > edge.copies(rest, &as_saved(authored_edge)) {
                    kept
                } else {
                    rest
                },
            )
        })
        .unwrap_or(kept);
    format!("{}\n", kept.trim_start_matches('\n').trim_end())
}

enum Boundary {
    Start,
    End,
}

impl Boundary {
    fn copies(&self, mut body: &str, edge: &str) -> usize {
        if edge.is_empty() {
            return 0;
        }
        let mut copies = 0;
        while let Some(rest) = match self {
            Self::Start => body.strip_prefix(edge),
            Self::End => body.strip_suffix(edge),
        } {
            body = rest;
            copies += 1;
        }
        copies
    }
}

/// Whether this document ends its lines CRLF, read off the first line
/// terminator in it. A file an editor rewrote ends every line the one
/// way; one that mixes them matches no edge and nothing comes off, which
/// is the same answer a document nobody can read whole gets.
fn crlf(body: &str) -> bool {
    body.find('\n')
        .is_some_and(|at| body.as_bytes()[..at].last() == Some(&b'\r'))
}

#[derive(Clone)]
struct Around<'a> {
    model_classes: std::collections::BTreeMap<String, String>,
    model_bindings: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    skills: Vec<crate::render::agent::RequiredSkill>,
    overrides: FrontmatterOverrides,
    launch: Option<String>,
    additional: Option<String>,
    hooks: Vec<&'a crate::manifest::CustomHook>,
}

struct Wrappers {
    edges: [Option<(String, String)>; 2],
    authored: String,
}

fn verbatim_instructions<'a>(of: &ForkOf, around: &Around<'a>) -> Around<'a> {
    Around {
        launch: merged_instructions_with(
            &of.manifest.agent_launch_instructions,
            of.name,
            std::borrow::Cow::Borrowed,
        ),
        additional: merged_instructions_with(
            &of.manifest.agent_additional_instructions,
            of.name,
            std::borrow::Cow::Borrowed,
        ),
        ..around.clone()
    }
}

/// What this rendering puts before and after an agent's own body. Asking
/// the renderer with a stand-in keeps section spelling in the renderer.
fn wrapper(
    scope: &Scope,
    publisher: &SourceAgent,
    harness: HarnessId,
    around: &Around,
) -> std::result::Result<Option<(String, String)>, String> {
    const STAND_IN: &str = "kendexstandsinfortheagentsownprose";
    let source = SourceAgent {
        body: STAND_IN.to_owned(),
        ..publisher.clone()
    };
    let text = render(scope, &source, harness, around, None)?;
    let Some((_, body)) = crate::frontmatter::split(&text).ok() else {
        return Ok(None);
    };
    let Some((before, after)) = body.split_once(STAND_IN) else {
        return Ok(None);
    };
    Ok(Some((before.to_owned(), after.to_owned())))
}

fn render(
    scope: &Scope,
    source: &SourceAgent,
    harness: HarnessId,
    around: &Around,
    paths: Option<BodyPaths<'_>>,
) -> std::result::Result<String, String> {
    crate::render::agent::generate(&effective(scope, source, harness, around), paths)
        .map(|rendered| rendered.text)
}

fn effective<'a>(
    scope: &'a Scope,
    source: &'a SourceAgent,
    harness: HarnessId,
    around: &Around<'a>,
) -> EffectiveAgent<'a> {
    let permissions = EffectiveAgent::intent(source, &around.overrides);
    EffectiveAgent {
        model_classes: around.model_classes.clone(),
        model_bindings: around.model_bindings.clone(),
        source,
        harness,
        scope,
        skills: around.skills.clone(),
        overrides: around.overrides.clone(),
        permissions,
        launch_instructions: around.launch.clone(),
        additional_instructions: around.additional.clone(),
        custom_hooks: around.hooks.clone(),
        role_policy: None,
    }
}
