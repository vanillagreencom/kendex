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

/// A catalog's `[role-policy.<harness>.<role>]` tables.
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
            if !matches!(
                harness,
                HarnessId::Claude | HarnessId::Opencode | HarnessId::Pi
            ) {
                return Err(format!(
                    "`[role-policy.{harness_key}]`: kendex renders role policy for claude, opencode and pi only"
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
                if harness != HarnessId::Pi && !rule.allowed_subagents.is_empty() {
                    return Err(format!("{at} `allowed-subagents` is supported only for Pi"));
                }
                rules.insert((harness, role), rule);
            }
        }
        Ok(RolePolicy { rules })
    }
}

pub fn role_rule(
    declared: Option<&RolePolicy>,
    harness: HarnessId,
    role: Option<Role>,
) -> RoleRule {
    declared
        .zip(role)
        .and_then(|(policy, role)| policy.rules.get(&(harness, role)))
        .cloned()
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
    fn a_policy_applies_only_to_its_declared_roles_and_harnesses() {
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

    /// One row per refusal: each declaration the renderer could not honour
    /// as written fails to read rather than rendering something else.
    #[test]
    fn a_policy_the_renderer_cannot_honour_does_not_read() {
        let refused = [
            "[role-policy.claude.engineer]\nallowed-subagents = [\"scout\"]\n",
            "[role-policy.opencode.engineer]\nallowed-subagents = [\"scout\"]\n",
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
