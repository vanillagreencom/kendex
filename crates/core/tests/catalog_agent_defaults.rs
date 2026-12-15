use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

use kendex_core::apply::Op;
use kendex_core::engine::audit;
use kendex_core::env::{Env, FakeOs};
use kendex_core::frontmatter::{Map, Value, parse_tolerant, split};
use kendex_core::manifest::MANIFEST_SCHEMA;
use kendex_core::model::{HarnessId, ItemKind, Scope};

use crate::test_util::{rooted, source_path};

const BODY: &str = "Publisher instructions.";
type Rendered = BTreeMap<(HarnessId, String), String>;

#[allow(clippy::unwrap_used)]
fn render(
    harnesses: &[HarnessId],
    catalog_policy: &str,
    installed_agents: &[(&str, &str)],
) -> (Rendered, bool) {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let catalog = home.join("catalog");
    let project = home.join("project");
    fs::create_dir_all(catalog.join("agents")).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("AGENTS.md"), "Repository instructions.\n").unwrap();
    fs::write(
        catalog.join("kendex.toml"),
        format!("is_source_catalog = true\n{catalog_policy}"),
    )
    .unwrap();
    for name in ["editor-guide", "dev", "github", "worktree"] {
        let dir = catalog.join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Fixture skill\n---\nFixture body.\n"),
        )
        .unwrap();
    }
    let harness_names: Vec<_> = harnesses.iter().map(|id| id.name()).collect();
    let mut manifest = format!(
        "schema = {MANIFEST_SCHEMA}\n[install]\nharnesses = {harness_names:?}\nmethod = 'copy'\n[sources.cat]\n{}\n",
        source_path(&catalog)
    );
    for &(name, role_line) in installed_agents {
        fs::write(
            catalog.join("agents").join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: Fixture agent\neffort: high\n{role_line}---\n\n{BODY}\n"),
        )
        .unwrap();
        writeln!(manifest, "[agents.{name}]\nsource = 'cat'").unwrap();
    }
    fs::write(project.join("kendex.toml"), manifest).unwrap();

    let env = Env::fake(&home, FakeOs::Linux);
    let scope = Scope::Project { root: project };
    let report = audit(&env, &scope).unwrap();
    assert!(report.refused.is_empty(), "agent render refused");
    let gemini_shim = report
        .instruction_shims
        .iter()
        .any(|shim| shim.harness == HarnessId::Gemini);
    let writes: BTreeMap<_, _> = report
        .plan
        .ops
        .into_iter()
        .filter_map(|planned| match planned.op {
            Op::WriteFile { path, bytes, .. } => Some((path, bytes)),
            _ => None,
        })
        .collect();
    let rendered = report
        .installations
        .into_values()
        .filter(|item| item.kind == ItemKind::Agent)
        .map(|item| {
            let [position] = item.positions.as_slice() else {
                panic!("expected one agent output for {}", item.name);
            };
            let Some(bytes) = writes.get(&position.path) else {
                panic!(
                    "missing planned agent write for {}",
                    position.path.display()
                );
            };
            let text = String::from_utf8(bytes.clone()).unwrap();
            ((item.harness, item.name), text)
        })
        .collect();
    (rendered, gemini_shim)
}

#[allow(clippy::unwrap_used)]
fn markdown(text: &str) -> (Map, &str) {
    let (header, body) = split(text).unwrap();
    (parse_tolerant(header).unwrap().map, body)
}

#[test]
#[allow(clippy::unwrap_used, clippy::too_many_lines)]
fn undeclared_agent_policies_are_neutral() {
    let agents = [
        ("editor", "role: engineer\n"),
        ("inspector", "role: reviewer\n"),
        ("helper", ""),
        ("scout", "role: analyst\n"),
    ];
    let harnesses: Vec<_> = HarnessId::ALL
        .into_iter()
        .filter(|&harness| harness != HarnessId::Antigravity)
        .collect();
    let (rendered, gemini_shim) = render(&harnesses, "", &agents);
    assert_eq!(rendered.len(), agents.len() * harnesses.len());
    let mut changes = Vec::new();
    if gemini_shim {
        changes.push("gemini added the repository instruction shim".to_owned());
    }
    for (agent, _) in agents {
        for &harness in &harnesses {
            let text = &rendered[&(harness, agent.to_owned())];
            let mut unexpected = Vec::new();
            if harness == HarnessId::Codex {
                let native: toml::Table = text.parse().unwrap();
                for field in ["model", "nickname_candidates", "sandbox_mode"] {
                    if native.contains_key(field) {
                        unexpected.push(field);
                    }
                }
                if native["developer_instructions"].as_str().unwrap().trim() != BODY {
                    unexpected.push("extra prompt content");
                }
            } else {
                let (native, body) = markdown(text);
                if body.trim() != BODY {
                    unexpected.push("extra prompt content");
                }
                if native.get("skills").is_some() {
                    unexpected.push("skills");
                }
                let model = native.get("model").and_then(Value::as_str);
                if model != (harness == HarnessId::Claude).then_some("inherit") {
                    unexpected.push("model");
                }
                match harness {
                    HarnessId::Claude => {
                        if native.get("background").is_some() {
                            unexpected.push("background");
                        }
                        if native.string_list("disallowedTools").unwrap_or_default() != ["Agent"] {
                            unexpected.push("disallowedTools beyond Agent");
                        }
                    }
                    HarnessId::Pi => {
                        for field in ["pane", "allowed-subagents"] {
                            if native.get(field).is_some() {
                                unexpected.push(field);
                            }
                        }
                        let denies = native.string_list("deny-tools").unwrap_or_default();
                        if denies != ["delegate_subagent"] {
                            unexpected.push("deny-tools beyond the missing-delegate restriction");
                        }
                    }
                    HarnessId::Opencode => {
                        for field in ["mode", "permission"] {
                            if native.get(field).is_some() {
                                unexpected.push(field);
                            }
                        }
                        let Some(Value::Map(options)) = native.get("options") else {
                            panic!("OpenCode dropped the declared effort");
                        };
                        assert_eq!(
                            options.get("reasoningEffort").and_then(Value::as_str),
                            Some("high")
                        );
                        for field in ["reasoningSummary", "textVerbosity"] {
                            if options.get(field).is_some() {
                                unexpected.push(field);
                            }
                        }
                    }
                    HarnessId::Copilot if native.get("include-custom-instructions").is_some() => {
                        unexpected.push("include-custom-instructions");
                    }
                    _ => {}
                }
            }
            if !unexpected.is_empty() {
                changes.push(format!(
                    "{agent} on {}: {}",
                    harness.name(),
                    unexpected.join(", ")
                ));
            }
        }
    }
    assert!(changes.is_empty(), "{}", changes.join("\n"));
}

#[test]
fn declared_pi_delegates_require_an_installed_target() {
    let policy = "[role-policy.pi.engineer]\nallowed-subagents = ['absent', 'scout']\n";
    for installed in [false, true] {
        let mut agents = vec![("editor", "role: engineer\n")];
        if installed {
            agents.push(("scout", "role: analyst\n"));
        }
        let (rendered, _) = render(&[HarnessId::Pi], policy, &agents);
        let (native, _) = markdown(&rendered[&(HarnessId::Pi, "editor".to_owned())]);
        assert_eq!(
            native.string_list("allowed-subagents"),
            installed.then(|| vec!["scout".to_owned()]),
            "a declared Pi delegate must be installed"
        );
        let denied = native.string_list("deny-tools").unwrap_or_default();
        assert_eq!(
            denied.iter().any(|tool| tool == "delegate_subagent"),
            !installed,
        );
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_delegate_targets_use_the_installed_spelling_and_survive_fork() {
    for target in ["pack/worker", "pack__worker"] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp);
        let registry = home.join("registry");
        let agents = registry.join("pack/agents");
        fs::create_dir_all(registry.join(".claude-plugin")).unwrap();
        fs::create_dir_all(&agents).unwrap();
        fs::write(
            registry.join(".claude-plugin/marketplace.json"),
            r#"{"name":"registry","owner":{"name":"author"},"plugins":[{"name":"pack","source":"./pack"}]}"#,
        )
        .unwrap();
        for (name, tools) in [("worker", ""), ("refused", "tools: Read\n"), ("pane", "")] {
            fs::write(
                agents.join(format!("{name}.md")),
                format!("---\nname: {name}\ndescription: Delegate target\n{tools}---\n{BODY}\n"),
            )
            .unwrap();
        }
        let catalog = home.join("catalog");
        fs::create_dir_all(catalog.join("agents")).unwrap();
        fs::write(catalog.join("kendex.toml"), "is_source_catalog = true\n").unwrap();
        fs::write(
            catalog.join("agents/caller.md"),
            format!("---\nname: caller\ndescription: Delegate caller\n---\n{BODY}\n"),
        )
        .unwrap();
        let project = home.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("kendex.toml"),
            format!(
                "schema = {MANIFEST_SCHEMA}\n[install]\nharnesses = ['pi']\n[sources.cat]\n{}\n[sources.market]\n{}\n[agents.caller]\nsource = 'cat'\n[agents.'pack/worker']\nsource = 'market'\n[agents.'pack/refused']\nsource = 'market'\n[agents.'pack/pane']\nsource = 'market'\n[agent-frontmatter.pi.'pack/pane']\npane = true\n[agent-frontmatter.pi.caller]\nallowed-subagents = ['{target}', 'pack/refused', 'pack/pane']\n",
                source_path(&catalog),
                source_path(&registry),
            ),
        )
        .unwrap();
        let env = Env::fake(&home, FakeOs::Linux);
        let scope = Scope::Project {
            root: project.clone(),
        };
        let report = audit(&env, &scope).unwrap();
        assert!(
            report
                .refused
                .iter()
                .any(|row| row.harness == HarnessId::Pi && row.name == "pack/refused")
        );
        kendex_core::apply::execute(&env, &report.plan).unwrap();
        let root =
            kendex_core::engine::desired::native_dir(&env, &scope, HarnessId::Pi, ItemKind::Agent)
                .unwrap();
        assert!(root.join("pack__worker.md").is_file());
        assert!(root.join("pack__pane.md").is_file());
        assert!(!root.join("pack__refused.md").exists());
        let caller = root.join("caller.md");
        let original = fs::read_to_string(&caller).unwrap();
        assert_eq!(
            markdown(&original).0.string_list("allowed-subagents"),
            Some(vec!["pack__worker".to_owned()]),
            "declared target {target}"
        );
        let edited = original.replace(BODY, "Edited caller.");
        fs::write(&caller, &edited).unwrap();
        let plan =
            kendex_core::engine::fork::fork(&env, &scope, ItemKind::Agent, "caller", HarnessId::Pi)
                .unwrap();
        kendex_core::apply::execute(&env, &plan).unwrap();
        let document = kendex_core::manifest::load_for_mutation(&project.join("kendex.toml"))
            .unwrap()
            .unwrap();
        assert_eq!(
            document.agent_frontmatter["pi"]["caller"]
                .allowed_subagents
                .as_deref(),
            Some(
                [
                    target.to_owned(),
                    "pack/refused".to_owned(),
                    "pack/pane".to_owned()
                ]
                .as_slice()
            )
        );
        let report = audit(&env, &scope).unwrap();
        kendex_core::apply::execute(&env, &report.plan).unwrap();
        assert_eq!(fs::read_to_string(&caller).unwrap(), edited);
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_retained_edited_pi_target_still_reaches_its_caller() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let catalog = home.join("catalog");
    let project = home.join("project");
    fs::create_dir_all(catalog.join("agents")).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(
        catalog.join("kendex.toml"),
        "[role-policy.pi.engineer]\nallowed-subagents = ['scout']\n",
    )
    .unwrap();
    fs::write(
        catalog.join("agents/caller.md"),
        "---\nname: caller\ndescription: Delegate caller\nrole: engineer\n---\nBody.\n",
    )
    .unwrap();
    fs::write(
        catalog.join("agents/scout.md"),
        "---\nname: scout\ndescription: Delegate target\n---\nBody.\n",
    )
    .unwrap();
    let declare = |scout: bool| {
        let scout = if scout {
            "[agents.scout]\nsource = 'cat'\n"
        } else {
            ""
        };
        fs::write(project.join("kendex.toml"), format!("schema = {MANIFEST_SCHEMA}\n[install]\nharnesses = ['pi']\n[sources.cat]\n{}\n[agents.caller]\nsource = 'cat'\n{scout}", source_path(&catalog))).unwrap();
    };
    declare(true);
    let env = Env::fake(&home, FakeOs::Linux);
    let scope = Scope::Project {
        root: project.clone(),
    };
    let installed = audit(&env, &scope).unwrap();
    kendex_core::apply::execute(&env, &installed.plan).unwrap();
    let root =
        kendex_core::engine::desired::native_dir(&env, &scope, HarnessId::Pi, ItemKind::Agent)
            .unwrap();
    let file = root.join("scout.md");
    let edited = fs::read_to_string(&file)
        .unwrap()
        .replace("Body.", "Edited scout.");
    fs::write(&file, &edited).unwrap();
    declare(false);
    let report = kendex_core::engine::plan_apply(
        &env,
        &scope,
        &kendex_core::engine::PlanOptions {
            remove_orphans: true,
            ..kendex_core::engine::PlanOptions::current()
        },
    )
    .unwrap();
    kendex_core::apply::execute(&env, &report.plan).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    let caller = root.join("caller.md");
    let caller_text = fs::read_to_string(&caller).unwrap();
    assert_eq!(
        markdown(&caller_text).0.string_list("allowed-subagents"),
        Some(vec!["scout".to_owned()])
    );
    let edited_caller = caller_text.replace("Body.", "Edited caller.");
    fs::write(&caller, &edited_caller).unwrap();
    let fork =
        kendex_core::engine::fork::fork(&env, &scope, ItemKind::Agent, "caller", HarnessId::Pi)
            .unwrap();
    kendex_core::apply::execute(&env, &fork.plan).unwrap();
    let report = audit(&env, &scope).unwrap();
    kendex_core::apply::execute(&env, &report.plan).unwrap();
    assert_eq!(fs::read_to_string(caller).unwrap(), edited_caller);
}
