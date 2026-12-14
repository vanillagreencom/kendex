use std::collections::BTreeMap;

use crate::model::HarnessId;

use super::Role;

/// What an agent's `role:` implies in one harness's rendering: the tools it
/// loses and the agents it may delegate to when nothing overrides them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleRule {
    pub deny_tools: Vec<String>,
    pub allowed_subagents: Vec<String>,
}

/// A catalog's `[role-policy.<harness>.<role>]` tables. A role it does not
/// name, and an agent with no role, imply nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RolePolicy {
    rules: BTreeMap<(HarnessId, Role), RoleRule>,
}

impl RolePolicy {
    /// Read `[role-policy]`. `Err` is the problem in the author's terms; the
    /// caller decides what an unreadable policy costs the catalog.
    pub fn parse(value: &toml::Value) -> Result<RolePolicy, String> {
        let harnesses = value
            .as_table()
            .ok_or("`role-policy` is not a table of harnesses")?;
        let mut rules = BTreeMap::new();
        for (harness_key, roles) in harnesses {
            let harness = HarnessId::parse(harness_key)
                .ok_or_else(|| format!("`[role-policy.{harness_key}]` names no harness"))?;
            if !matches!(harness, HarnessId::Claude | HarnessId::Pi) {
                return Err(format!(
                    "`[role-policy.{harness_key}]`: kendex renders role policy for claude and pi only"
                ));
            }
            let roles = roles
                .as_table()
                .ok_or_else(|| format!("`[role-policy.{harness_key}]` is not a table of roles"))?;
            for (role_key, fields) in roles {
                let at = format!("`[role-policy.{harness_key}.{role_key}]`");
                let role = Role::parse(role_key).ok_or_else(|| format!("{at} names no role"))?;
                let fields = fields
                    .as_table()
                    .ok_or_else(|| format!("{at} is not a table"))?;
                let mut rule = RoleRule::default();
                for (key, list) in fields {
                    let list = crate::source::string_list(Some(list))
                        .ok_or_else(|| format!("{at} `{key}` is not a list of strings"))?;
                    match key.as_str() {
                        "deny-tools" => rule.deny_tools = list,
                        "allowed-subagents" => rule.allowed_subagents = list,
                        _ => return Err(format!("{at} has no field `{key}`")),
                    }
                }
                // Claude Code subagents cannot start subagents of their own,
                // so a delegate list there is a permission it cannot express.
                if harness == HarnessId::Claude && !rule.allowed_subagents.is_empty() {
                    return Err(format!(
                        "{at} `allowed-subagents`: Claude Code subagents cannot delegate"
                    ));
                }
                rules.insert((harness, role), rule);
            }
        }
        Ok(RolePolicy { rules })
    }
}

/// The rule one agent renders under: the catalog's declaration where it made
/// one. A catalog that declares none implies nothing for any role, so an
/// author never inherits another catalog's choices about who may ask the
/// user or delegate. Denies a harness imposes on every agent belong to that
/// harness's renderer, not here.
pub fn role_rule(
    declared: Option<&RolePolicy>,
    harness: HarnessId,
    role: Option<Role>,
) -> RoleRule {
    declared
        .zip(role)
        .and_then(|(policy, role)| policy.rules.get(&(harness, role)).cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<RolePolicy, String> {
        let table: toml::Table = text.parse().unwrap();
        RolePolicy::parse(&table["role-policy"])
    }

    #[test]
    fn a_declared_policy_implies_only_the_roles_it_names() {
        let policy = parse(
            "[role-policy.pi.reviewer]\ndeny-tools = [\"bash\"]\nallowed-subagents = [\"probe\"]\n",
        )
        .unwrap();
        let reviewer = role_rule(Some(&policy), HarnessId::Pi, Some(Role::Reviewer));
        assert_eq!(reviewer.deny_tools, ["bash"]);
        assert_eq!(reviewer.allowed_subagents, ["probe"]);
        for role in [Some(Role::Engineer), Some(Role::Planner), None] {
            for harness in [HarnessId::Pi, HarnessId::Claude] {
                assert_eq!(role_rule(Some(&policy), harness, role), RoleRule::default());
            }
        }
    }

    #[test]
    fn no_declaration_implies_nothing_for_any_role() {
        let roles = [
            None,
            Some(Role::Engineer),
            Some(Role::Reviewer),
            Some(Role::Planner),
            Some(Role::Analyst),
            Some(Role::Manager),
        ];
        for harness in [HarnessId::Claude, HarnessId::Pi, HarnessId::Codex] {
            for role in roles {
                assert_eq!(role_rule(None, harness, role), RoleRule::default());
            }
        }
    }

    /// One row per refusal: each declaration the renderer could not honour
    /// as written fails to read rather than rendering something else.
    #[test]
    fn a_policy_the_renderer_cannot_honour_does_not_read() {
        let refused = [
            "[role-policy.claude.engineer]\nallowed-subagents = [\"scout\"]\n",
            "[role-policy.codex.engineer]\ndeny-tools = [\"bash\"]\n",
            "[role-policy.nowhere.engineer]\ndeny-tools = []\n",
            "[role-policy.pi.wizard]\ndeny-tools = []\n",
            "[role-policy.pi.engineer]\ndeny-tool = [\"bash\"]\n",
            "[role-policy.pi.engineer]\ndeny-tools = [\"bash\", 1]\n",
            "[role-policy]\npi = 1\n",
        ];
        for text in refused {
            assert!(parse(text).is_err(), "{text}");
        }
        assert!(parse("[role-policy.claude.engineer]\ndeny-tools = [\"question\"]\n").is_ok());
    }
}
