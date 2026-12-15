//! Pi delegate declarations use the consumer's expanded agent installations.

use std::fs;

use crate::test_util::{rooted, source_path};
use kendex_core::apply;
use kendex_core::engine::{audit, fork};
use kendex_core::env::{Env, FakeOs};
use kendex_core::model::{HarnessId, ItemKind, Scope};

#[test]
#[allow(clippy::unwrap_used, clippy::too_many_lines)]
fn pi_delegation_resolves_only_enabled_installs_on_its_harness() {
    let policy = "[role-policy.pi.engineer]\nallowed-subagents = ['scout']\n";
    let installed = "[agents.scout]\nsource = 'cat'\n";
    for (declaration, catalog_policy, override_value, expected) in [
        (installed, "", "", None),
        (installed, policy, "", Some("scout")),
        (
            "[bundles.team]\nsource = 'cat'\n",
            policy,
            "",
            Some("scout"),
        ),
        (
            "[agents.scout]\nsource = 'cat'\nenabled = false\n",
            policy,
            "",
            None,
        ),
        (
            "[agents.scout]\nsource = 'cat'\nharnesses = ['claude']\n",
            policy,
            "",
            None,
        ),
        (
            installed,
            policy,
            "allowed-subagents = ['probe', 'scout']",
            Some("scout"),
        ),
        (installed, policy, "allowed-subagents = []", None),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp);
        let catalog = home.join("catalog");
        let project = home.join("consumer");
        fs::create_dir_all(catalog.join("agents")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(
            catalog.join("kendex.toml"),
            format!(
                "is_source_catalog = true\n[bundles.team]\nagents = ['scout']\n{catalog_policy}"
            ),
        )
        .unwrap();
        for name in ["iced", "maintainer", "rust", "runtime", "scout"] {
            fs::write(
                catalog.join(format!("agents/{name}.md")),
                format!("---\nname: {name}\ndescription: Test agent\nrole: engineer\n---\nBody.\n"),
            )
            .unwrap();
        }
        let mut manifest = format!(
            "schema = 8\n[install]\nharnesses = ['pi']\n[sources.cat]\n{}\n{declaration}",
            source_path(&catalog)
        );
        for name in ["iced", "maintainer", "rust", "runtime"] {
            manifest.push_str(&format!("[agents.{name}]\nsource = 'cat'\n"));
            if !override_value.is_empty() {
                manifest.push_str(&format!(
                    "[agent-frontmatter.pi.{name}]\n{override_value}\n"
                ));
            }
        }
        fs::write(project.join("kendex.toml"), manifest).unwrap();
        let env = Env::fake(&home, FakeOs::Linux);
        let scope = Scope::Project {
            root: project.clone(),
        };
        let report = audit(&env, &scope).unwrap();
        assert!(report.refused.is_empty());
        apply::execute(&env, &report.plan).unwrap();
        let check = |rendered: &str| {
            let (frontmatter, _) = kendex_core::frontmatter::split(rendered).unwrap();
            let frontmatter = kendex_core::frontmatter::parse_tolerant(frontmatter)
                .unwrap()
                .map;
            assert_eq!(
                frontmatter
                    .get("allowed-subagents")
                    .and_then(|value| value.as_str()),
                expected
            );
            let denies = frontmatter
                .get("deny-tools")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            assert_eq!(
                denies.split(", ").any(|tool| tool == "delegate_subagent"),
                expected.is_none()
            );
        };
        for (name, beside) in [
            ("iced", false),
            ("maintainer", true),
            ("rust", false),
            ("runtime", true),
        ] {
            let file = project.join(format!(".pi/agents/{name}.md"));
            let rendered = fs::read_to_string(&file).unwrap();
            check(&rendered);
            assert!(rendered.contains("Body."));
            fs::write(&file, rendered.replace("Body.", "My body.")).unwrap();
            let fork_name = if beside {
                format!("{name}-mine")
            } else {
                name.to_owned()
            };
            let plan = if beside {
                fork::fork_beside(
                    &env,
                    &scope,
                    ItemKind::Agent,
                    name,
                    HarnessId::Pi,
                    &fork_name,
                    None,
                )
            } else {
                fork::fork(&env, &scope, ItemKind::Agent, name, HarnessId::Pi)
            }
            .unwrap();
            apply::execute(&env, &plan).unwrap();
            let report = audit(&env, &scope).unwrap();
            assert!(report.refused.is_empty());
            apply::execute(&env, &report.plan).unwrap();
            let settled =
                fs::read_to_string(project.join(format!(".pi/agents/{fork_name}.md"))).unwrap();
            check(&settled);
            assert!(settled.contains("My body."));
            if beside {
                check(&fs::read_to_string(file).unwrap());
            }
        }
    }
}
