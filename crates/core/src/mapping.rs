use crate::manifest::Manifest;
use crate::render::agent::Role;
use crate::source::SourceConfig;

/// Reviewer agents share their base agent's skill assignment: `agent_skills`
/// lookups fall back to this name when the full one has no entry.
pub(crate) fn skill_match_prefix(agent_name: &str) -> &str {
    agent_name.strip_prefix("reviewer-").unwrap_or(agent_name)
}

/// The `[agent-skills]` entry this agent reads, and the key it is written
/// under. A reviewer agent with no entry of its own reads its base
/// agent's, so the key differs from the name exactly when the entry is
/// inherited.
///
/// Both halves from one answer, and the only place the rule is spelled.
/// Asking for the exact name alone calls a real assignment absent and
/// renders the upstream list over the top of it, which is the removal the
/// person made coming back. Asking for the key alone loses the difference
/// between a row an agent owns and one it only reaches — which is the
/// difference between moving the agent's own assignment and shadowing
/// somebody else's.
pub fn declared_skills<'a>(
    manifest: &'a Manifest,
    agent_name: &str,
) -> Option<(&'a Vec<String>, &'a str)> {
    let base = skill_match_prefix(agent_name);
    manifest
        .agent_skills
        .get_key_value(agent_name)
        .or_else(|| manifest.agent_skills.get_key_value(base))
        .map(|(key, list)| (list, key.as_str()))
}

/// The key alone, for a caller that only has to place a write.
pub fn skills_key<'a>(manifest: &'a Manifest, agent_name: &str) -> Option<&'a str> {
    declared_skills(manifest, agent_name).map(|(_, key)| key)
}

/// Required skills the publisher assigned through its agent and role rows.
pub fn upstream_skills(
    agent_name: &str,
    role: Option<Role>,
    source: &SourceConfig,
    available: &[String],
) -> Vec<String> {
    let explicit = source
        .agent_skills
        .get(agent_name)
        .or_else(|| source.agent_skills.get(skill_match_prefix(agent_name)));
    let role = role.and_then(|role| source.role_skills.get(role.name()));
    let mut skills: Vec<_> = explicit
        .into_iter()
        .chain(role)
        .flatten()
        .filter(|skill| available.contains(skill))
        .cloned()
        .collect();
    skills.sort();
    skills.dedup();
    skills
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveSkills {
    pub effective: Vec<String>,
    /// The full upstream assignment right now — recorded into the lock so
    /// the next sync can tell upstream additions from user removals.
    pub upstream_now: Vec<String>,
    /// Upstream additions that must be merged into the manifest entry.
    pub manifest_additions: Vec<String>,
    /// Declared skills no source in reach offers: neither the item's own
    /// catalog nor any other source this scope has. Reported rather than
    /// dropped silently — what to do about one is the caller's, and the
    /// answer differs by how the agent came to declare it.
    pub unresolved: Vec<String>,
}

impl EffectiveSkills {
    /// The refusal this outcome earns when `in_scope` cannot answer it:
    /// one fault, decided once, at whichever moment it is found. Rendering
    /// an agent short a `## Required Skills` section it was given, and
    /// writing a local copy carrying an assignment the scope will not
    /// answer, are the same thing said at two moments.
    ///
    /// `in_scope` is the scope that will hold this agent — as it stands
    /// for a rendering, as an operation will leave it for a capture. Both
    /// halves are judged against it. The declared half already failed
    /// against the scope, which is what `unresolved` is; the upstream half
    /// resolved against the item's own catalog, which a capture may be
    /// taking away, so it has to be asked again.
    pub fn refusal(
        &self,
        agent_name: &str,
        in_scope: &[String],
    ) -> Option<crate::error::CoreError> {
        self.unresolved
            .iter()
            .chain(&self.effective)
            .find(|skill| !in_scope.iter().any(|held| held == *skill))
            .map(|skill| crate::error::CoreError::AgentSkillUnavailable {
                name: crate::names::shown(agent_name),
                skill: crate::names::shown(skill),
            })
    }
}

/// v2's durable-removal semantics: a project `[agent-skills]` entry is
/// authoritative; skills the source *newly* lists (vs. the recorded
/// upstream set) merge in; anything the user removed stays removed. With no
/// recorded set (cache loss, pre-v2 lock) nothing auto-merges — the
/// conservative reading that can never resurrect a removal.
///
/// `available` is what this item's own source offers and governs what the
/// source can assign. The declaration resolves wider, against `in_scope`
/// as well: an assignment is made across every source the scope has, and
/// a fork rebound to the local source keeps rendering the skills it was
/// rendered with instead of losing them to a catalog it stopped reading.
pub fn effective_skills(
    agent_name: &str,
    role: Option<Role>,
    manifest: &Manifest,
    source: &SourceConfig,
    available: &[String],
    in_scope: &[String],
    recorded_upstream: Option<&[String]>,
) -> EffectiveSkills {
    let upstream_now = upstream_skills(agent_name, role, source, available);
    let Some((declared, _)) = declared_skills(manifest, agent_name) else {
        return EffectiveSkills {
            effective: upstream_now.clone(),
            upstream_now,
            manifest_additions: Vec::new(),
            unresolved: Vec::new(),
        };
    };
    let additions: Vec<String> = match recorded_upstream {
        Some(recorded) => upstream_now
            .iter()
            .filter(|skill| !recorded.contains(skill) && !declared.contains(skill))
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    let reachable = |skill: &String| {
        available.iter().any(|s| s == skill) || in_scope.iter().any(|s| s == skill)
    };
    let (mut effective, unresolved): (Vec<String>, Vec<String>) =
        declared.iter().cloned().partition(reachable);
    effective.extend(additions.iter().cloned());
    EffectiveSkills {
        effective,
        upstream_now,
        manifest_additions: additions,
        unresolved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::MANIFEST_SCHEMA;

    fn available() -> Vec<String> {
        ["dev", "github", "worktree", "rust-perf", "rust", "linear"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn upstream_combines_the_declared_agent_and_role_assignments() {
        let mut source = SourceConfig::default();
        source
            .agent_skills
            .insert("rust".into(), vec!["github".into(), "rust-perf".into()]);
        source.role_skills.insert(
            "engineer".into(),
            vec!["github".into(), "dev".into(), "unavailable".into()],
        );
        let skills = upstream_skills("rust", Some(Role::Engineer), &source, &available());
        assert_eq!(skills, ["dev", "github", "rust-perf"]);

        let reviewer =
            upstream_skills("reviewer-rust", Some(Role::Reviewer), &source, &available());
        assert_eq!(reviewer, ["github", "rust-perf"]);
    }

    fn declaring(rows: &[(&str, &[&str])]) -> Manifest {
        let mut manifest = Manifest {
            schema: MANIFEST_SCHEMA,
            ..Manifest::default()
        };
        for (agent, skills) in rows {
            manifest.agent_skills.insert(
                (*agent).to_owned(),
                skills.iter().map(|s| (*s).to_owned()).collect(),
            );
        }
        manifest
    }

    // One answer carries both halves. A caller that had only the list
    // could not tell a row an agent owns from one it reaches, and a
    // caller that had only the key would look the list up again. Returning
    // both keeps ownership and reachability tied to the same entry.
    #[test]
    fn one_lookup_answers_with_the_entry_and_the_key_it_is_under() {
        let manifest = declaring(&[("rust", &["dev"]), ("orch", &["github"])]);

        let (skills, key) = declared_skills(&manifest, "reviewer-rust").unwrap();
        assert_eq!(skills, &["dev".to_owned()]);
        assert_eq!(key, "rust");

        let (_, own) = declared_skills(&manifest, "orch").unwrap();
        assert_eq!(own, "orch");

        // Only `reviewer-` reaches a base agent, and a name nothing
        // declares for reaches nothing.
        assert!(declared_skills(&manifest, "planner-rust").is_none());
        assert!(declared_skills(&manifest, "scout").is_none());
    }

    // The key alone drops a half off the same answer rather than asking
    // the question a second way.
    #[test]
    fn the_key_is_the_same_answer_without_its_list() {
        let manifest = declaring(&[("rust", &["dev"])]);
        for name in ["rust", "reviewer-rust", "scout"] {
            assert_eq!(
                skills_key(&manifest, name),
                declared_skills(&manifest, name).map(|(_, key)| key),
            );
        }
    }

    /// One row per way a declaration and the upstream assignment meet,
    /// pinning the whole answer. An agent that reaches its base agent's
    /// row renders from that row: the exact-name question would call it
    /// undeclared and put the upstream list back over the person's
    /// removals. A skill the person removed from the upstream assignment
    /// stays removed while an addition upstream made since the recorded
    /// set merges in; with no recorded set (a lost cache) nothing is
    /// resurrected and nothing is added. A fork rebinds the agent to the
    /// local source, which holds the agent and none of the catalog skills
    /// it was assigned: the declaration resolves against the scope, so
    /// what the agent rendered with before the fork is what it renders
    /// with after. A skill nothing in reach offers comes back unresolved
    /// beside the ones that resolved, so a caller can tell the two apart
    /// instead of reading a short list as the whole answer.
    #[test]
    fn a_declaration_renders_what_it_reaches_and_reports_the_rest() {
        let engineer = ["dev", "github", "rust", "rust-perf", "worktree"];
        let list = |skills: &[&str]| skills.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let mut catalog = SourceConfig::default();
        catalog
            .agent_skills
            .insert("rust".into(), list(&["rust", "rust-perf"]));
        catalog
            .role_skills
            .insert("engineer".into(), list(&["dev", "github", "worktree"]));
        catalog
            .role_skills
            .insert("reviewer".into(), list(&["dev"]));
        type Row<'a> = (
            &'a str,
            Option<Role>,
            &'a [(&'a str, &'a [&'a str])],
            bool,
            Option<&'a [&'a str]>,
            EffectiveSkills,
        );
        let rows: [Row<'_>; 5] = [
            (
                "reviewer-rust",
                Some(Role::Reviewer),
                &[("rust", &["dev"])],
                true,
                None,
                EffectiveSkills {
                    effective: list(&["dev"]),
                    upstream_now: list(&["dev", "rust", "rust-perf"]),
                    manifest_additions: Vec::new(),
                    unresolved: Vec::new(),
                },
            ),
            // The user removed "worktree"; upstream later gained "rust-perf",
            // which the recorded set predates.
            (
                "rust",
                Some(Role::Engineer),
                &[("rust", &["dev", "github"])],
                true,
                Some(&["dev", "github", "rust", "worktree"]),
                EffectiveSkills {
                    effective: list(&["dev", "github", "rust-perf"]),
                    upstream_now: list(&engineer),
                    manifest_additions: list(&["rust-perf"]),
                    unresolved: Vec::new(),
                },
            ),
            (
                "rust",
                Some(Role::Engineer),
                &[("rust", &["dev"])],
                true,
                None,
                EffectiveSkills {
                    effective: list(&["dev"]),
                    upstream_now: list(&engineer),
                    manifest_additions: Vec::new(),
                    unresolved: Vec::new(),
                },
            ),
            (
                "rust",
                Some(Role::Engineer),
                &[("rust", &["dev", "github"])],
                false,
                None,
                EffectiveSkills {
                    effective: list(&["dev", "github"]),
                    upstream_now: Vec::new(),
                    manifest_additions: Vec::new(),
                    unresolved: Vec::new(),
                },
            ),
            (
                "rust",
                Some(Role::Engineer),
                &[("rust", &["dev", "gone"])],
                false,
                None,
                EffectiveSkills {
                    effective: list(&["dev"]),
                    upstream_now: Vec::new(),
                    manifest_additions: Vec::new(),
                    unresolved: list(&["gone"]),
                },
            ),
        ];
        for (agent, role, declared, own_source_offers, recorded, answer) in rows {
            // The agent's own source either offers the catalog skills or,
            // after a fork to the local source, none of them, with the
            // scope holding them instead.
            let (available, in_scope) = match own_source_offers {
                true => (available(), Vec::new()),
                false => (Vec::new(), available()),
            };
            let recorded = recorded.map(&list);
            let result = effective_skills(
                agent,
                role,
                &declaring(declared),
                &catalog,
                &available,
                &in_scope,
                recorded.as_deref(),
            );
            assert_eq!(result, answer, "{agent} declaring {declared:?}");
        }
    }
}
