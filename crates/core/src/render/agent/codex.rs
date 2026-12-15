use super::{EffectiveAgent, RenderedAgent, hooks_prose, skills_prose};
use crate::harness::models::render_model;
use crate::model::HarnessId;
use crate::render::permission::PermissionIntent;
use crate::render::vocab::rewrite_prose;

/// Codex agent: TOML whose `developer_instructions` carries the whole prompt.
/// No native skills field and no hook wiring, so both render as prose.
/// Tags are left out: Codex denies unknown fields, and one costs the whole file.
pub fn generate(agent: &EffectiveAgent) -> RenderedAgent {
    let source = agent.source;
    let o = &agent.overrides;
    let mut warnings = Vec::new();
    let mut out = String::new();
    out.push_str(&format!("name = \"{}\"\n", escape(&source.name)));
    if let Some(nicknames) = &o.nickname_candidates {
        let nicknames = nicknames
            .iter()
            .map(|nickname| nickname.trim())
            .filter(|nickname| !nickname.is_empty())
            .map(|nickname| format!("\"{}\"", escape(nickname)))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("nickname_candidates = [{nicknames}]\n"));
    }
    out.push_str(&format!(
        "description = \"{}\"\n",
        escape(&source.description)
    ));
    let model = agent.model_request();
    let resolved = render_model(
        HarnessId::Codex,
        model,
        &agent.model_classes,
        &agent.model_bindings,
    );
    warnings.extend(resolved.warning);
    // No model key means Codex's own default — its dialect for inherit.
    if let Some(id) = &resolved.id {
        out.push_str(&format!("model = \"{}\"\n", escape(id)));
    }
    let effort = o
        .model_reasoning_effort
        .as_deref()
        .or(o.effort.as_deref())
        .or(source.effort.as_deref())
        .filter(|effort| !is_none_value(effort));
    if let Some(effort) = effort {
        out.push_str(&format!("model_reasoning_effort = \"{effort}\"\n"));
    }
    if let Some(sandbox) = sandbox_mode(agent, &mut warnings) {
        out.push_str(&format!("sandbox_mode = \"{}\"\n", escape(sandbox)));
    }
    if matches!(agent.permissions, PermissionIntent::AllowOnly { .. }) {
        warnings.push(crate::render::RenderWarning::with_fix(
            "Codex has no tool allowlist; the sandbox is the closest enforceable restriction — the tool list itself is not enforced",
            "tighten sandbox-mode further with an override, or exclude Codex from this agent's harnesses",
        ));
    }
    out.push_str("developer_instructions = '''\n");
    out.push_str(&fence_safe(&instructions(agent, &mut warnings)));
    out.push_str("'''\n");
    RenderedAgent {
        text: out,
        warnings,
    }
}

/// An allowlist can constrain the catalog default. A deliberate sandbox
/// override retains its scope even when it exceeds that cap.
fn sandbox_mode<'a>(
    agent: &'a EffectiveAgent<'_>,
    warnings: &mut Vec<crate::render::RenderWarning>,
) -> Option<&'a str> {
    if let Some(mode) = &agent.overrides.sandbox_mode {
        if agent.permissions.is_read_only() && mode != "read-only" {
            warnings.push(crate::render::RenderWarning::with_fix(
                format!(
                    "sandbox-mode override '{mode}' widens beyond the read-only tool allowlist"
                ),
                "drop the sandbox-mode override or set it to read-only",
            ));
        }
        return Some(mode);
    }
    let default = agent.overrides.sandbox_default.as_deref();
    if !matches!(agent.permissions, PermissionIntent::AllowOnly { .. })
        || default == Some("read-only")
    {
        return default;
    }
    let capped = if agent.permissions.is_read_only() {
        "read-only"
    } else {
        "workspace-write"
    };
    if default == Some("danger-full-access") {
        warnings.push(crate::render::RenderWarning::new(format!(
            "sandbox-default full access narrowed to {capped} by the tool allowlist"
        )));
    }
    Some(capped)
}

fn instructions(
    agent: &EffectiveAgent,
    warnings: &mut Vec<crate::render::RenderWarning>,
) -> String {
    let mut out = String::new();
    agent.write_prompt_prefix(&mut out);
    if let Some(launch) = &agent.launch_instructions {
        out.push_str(&format!("## Launch Instructions\n\n{launch}\n\n"));
    }
    let (prose, reworded) = rewrite_prose(agent.source.body.trim_end(), HarnessId::Codex);
    warnings.extend(reworded);
    out.push_str(&prose);
    out.push('\n');
    if let Some(skills) = skills_prose(agent) {
        out.push_str(&format!("\n{skills}"));
    }
    if let Some(hooks) = hooks_prose(agent) {
        out.push_str(&format!("\n{hooks}\n"));
    }
    if let Some(additional) = &agent.additional_instructions {
        out.push_str(&format!("\n## Additional Instructions\n\n{additional}\n"));
    }
    out
}

/// TOML literal strings have no escape mechanism, so an apostrophe run in the
/// prompt would close the block early. Break every run down to two.
fn fence_safe(text: &str) -> String {
    if text.contains("'''") {
        return text.replace("''", "' '");
    }
    text.to_owned()
}

/// TOML basic-string escaping. Newlines and control characters must become
/// escapes — a literal newline in a basic string is invalid TOML, and raw
/// foreign text must never mint TOML lines of its own.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn is_none_value(value: &str) -> bool {
    matches!(
        value.trim().to_lowercase().as_str(),
        "" | "none" | "false" | "off" | "no"
    )
}

#[cfg(test)]
mod tests {
    use super::super::{SourceAgent, parse_source_agent};
    use super::*;
    use crate::manifest::FrontmatterOverrides;
    use crate::model::{HarnessId, Scope};

    fn source(name: &str, role: &str) -> SourceAgent {
        parse_source_agent(&format!(
            "---\nname: {name}\ndescription: Codex agent\nmodel: sonnet\nrole: {role}\ntags: performance\n---\nBody text.\n"
        ))
        .unwrap()
    }

    fn effective<'a>(source: &'a SourceAgent, scope: &'a Scope) -> EffectiveAgent<'a> {
        EffectiveAgent {
            model_classes: Default::default(),
            model_bindings: Default::default(),
            source,
            harness: HarnessId::Codex,
            scope,
            skills: vec![crate::render::agent::linked_skill(
                "dev",
                HarnessId::Codex,
                scope,
            )],
            overrides: FrontmatterOverrides::default(),
            permissions: PermissionIntent::Unspecified,
            launch_instructions: None,
            additional_instructions: None,
            custom_hooks: vec![],
            role_policy: None,
        }
    }

    /// One unknown field costs Codex the whole agent file.
    #[test]
    fn a_tagged_source_renders_no_tags_key() {
        let source = source("rust", "engineer");
        assert_eq!(source.tags, vec!["performance"]);
        let text = generate(&effective(&source, &Scope::Global)).text;
        let (keys, _) = text.split_once("developer_instructions").unwrap();
        assert!(!keys.contains("tags"), "{keys}");
    }

    #[test]
    fn a_missing_role_never_escalates_the_sandbox() {
        let reviewer = parse_source_agent(
            "---\nname: sec-reviewer\ndescription: reads only\ntools: Read, Grep\n---\nBody.\n",
        )
        .unwrap();
        let scope = Scope::Global;
        let mut agent = effective(&reviewer, &scope);
        agent.permissions = reviewer.permissions.clone();
        let rendered = generate(&agent);
        assert!(rendered.text.contains("sandbox_mode = \"read-only\""));
        assert!(!rendered.text.contains("danger-full-access"));
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.message.contains("allowlist"))
        );
    }

    #[test]
    fn tool_allowlists_cap_the_sandbox_default_and_explicit_overrides_still_win() {
        let src = parse_source_agent(
            "---\nname: rust\ndescription: reads only\nrole: engineer\ntools: Read, Grep\n---\nBody.\n",
        )
        .unwrap();
        let scope = Scope::Global;
        let mut agent = effective(&src, &scope);
        agent.permissions = src.permissions.clone();
        agent.overrides.sandbox_default = Some("danger-full-access".into());
        let rendered = generate(&agent);
        assert!(rendered.text.contains("sandbox_mode = \"read-only\""));
        assert!(!rendered.text.contains("danger-full-access"));
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.message.contains("narrowed"))
        );

        agent.permissions = PermissionIntent::allow_only(vec!["Read".into(), "Bash".into()]);
        let rendered = generate(&agent);
        assert!(rendered.text.contains("sandbox_mode = \"workspace-write\""));

        agent.overrides.sandbox_default = Some("read-only".into());
        let rendered: toml::Table = generate(&agent).text.parse().unwrap();
        assert_eq!(rendered["sandbox_mode"].as_str(), Some("read-only"));

        agent.overrides.sandbox_mode = Some("danger-full-access".into());
        agent.permissions = src.permissions.clone();
        let rendered = generate(&agent);
        assert!(
            rendered
                .text
                .contains("sandbox_mode = \"danger-full-access\"")
        );
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.message.contains("widens"))
        );
    }

    #[test]
    fn overrides_replace_sandbox_model_effort_and_nicknames() {
        let source = source("rust", "engineer");
        let scope = Scope::Global;
        let mut agent = effective(&source, &scope);
        agent.overrides = FrontmatterOverrides {
            sandbox_mode: Some("read-only".into()),
            model: Some("o9-preview".into()),
            effort: Some("xhigh".into()),
            nickname_candidates: Some(vec!["Rust-One".into(), " ".into()]),
            ..FrontmatterOverrides::default()
        };
        let text = generate(&agent).text;
        assert!(text.contains("sandbox_mode = \"read-only\""));
        assert!(text.contains("model = \"o9-preview\""));
        assert!(text.contains("model_reasoning_effort = \"xhigh\""));
        assert!(text.contains("nickname_candidates = [\"Rust-One\"]"));
    }

    #[test]
    fn the_body_speaks_codex_vocabulary_and_project_instructions_do_not() {
        let mut source = source("rust", "engineer");
        source.body = "Use the Read tool.".into();
        let scope = Scope::Global;
        let mut agent = effective(&source, &scope);
        agent.additional_instructions = Some("Use the Read tool.".into());
        let rendered = generate(&agent);
        assert!(rendered.text.contains("Open the file.\n"));
        assert!(
            rendered
                .text
                .contains("## Additional Instructions\n\nUse the Read tool.\n")
        );
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.message == "tool references reworded for Codex: Read")
        );
    }

    #[test]
    fn apostrophe_runs_never_close_the_instruction_block() {
        let mut source = source("rust", "engineer");
        source.body = "Use ''' fences sparingly.".into();
        let scope = Scope::Global;
        let text = generate(&effective(&source, &scope)).text;
        assert_eq!(text.matches("'''").count(), 2);
        assert!(text.ends_with("'''\n"));
    }
}
