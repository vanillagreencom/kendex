use std::fs;
use std::path::PathBuf;

use crate::engine::{WritePlan, audit, fork};
use crate::env::{Env, FakeOs};
use crate::error::{CoreError, Result};
use crate::hash::RenderedIdentity;
use crate::lock;
use crate::manifest;
use crate::model::{HarnessId, ItemKind, Scope};

// Written by the install plan at 91e6cc318, before the renderer switched to
// declared settings. The lock records these bytes before the edit.
const REVIEWER: &str = include_str!("agent_tests/previous-rev.md");
const PLANNER: &str = include_str!("agent_tests/previous-plan.md");
const ORIGINAL_BODY: &str = "Publisher instructions.";
const EDITED_BODY: &str = "My instructions.";

struct Installed {
    _tmp: tempfile::TempDir,
    env: Env,
    scope: Scope,
    name: &'static str,
    source: PathBuf,
    rendered: PathBuf,
}

#[allow(clippy::unwrap_used)]
impl Installed {
    fn previous(name: &'static str, settings: &str, rendered: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::test_util::rooted(&tmp);
        let catalog = home.join("catalog");
        let project = home.join("project");
        fs::create_dir_all(catalog.join("agents")).unwrap();
        fs::create_dir_all(project.join(".pi")).unwrap();
        fs::write(catalog.join("kendex.toml"), "is_source_catalog = true\n").unwrap();
        let source = catalog.join("agents").join(format!("{name}.md"));
        fs::write(
            &source,
            format!(
                "---\nname: {name}\ndescription: Fixture agent\n{settings}---\n{ORIGINAL_BODY}\n"
            ),
        )
        .unwrap();
        let env = Env::fake(&home, FakeOs::Linux);
        let scope = Scope::Project { root: project };
        fs::write(
            manifest::manifest_path(&env, &scope),
            format!(
                "schema = {}\n[install]\nharnesses = ['pi']\n[sources.catalog]\n{}\n[agents.{name}]\nsource = 'catalog'\n",
                manifest::MANIFEST_SCHEMA,
                crate::test_util::source_path(&catalog),
            ),
        )
        .unwrap();
        let path = crate::engine::desired::native_dir(&env, &scope, HarnessId::Pi, ItemKind::Agent)
            .unwrap()
            .join(format!("{name}.md"));
        let install = Self {
            _tmp: tmp,
            env,
            scope,
            name,
            source,
            rendered: path,
        };
        install.apply();
        fs::write(&install.rendered, rendered).unwrap();
        let record = lock::lock_path(&install.env, &install.scope);
        let mut lock = lock::load(&record).unwrap();
        let key = lock::entry_key(ItemKind::Agent, name, HarnessId::Pi);
        let identity = RenderedIdentity::from_path(&install.rendered, true).unwrap();
        lock.entries.get_mut(&key).unwrap().rendered_hash = Some(identity.exact().to_owned());
        lock::save(&record, &lock).unwrap();
        install
    }

    fn apply(&self) {
        let report = audit(&self.env, &self.scope).unwrap();
        assert!(report.refused.is_empty());
        crate::apply::execute(&self.env, &report.plan).unwrap();
    }

    fn fork(&self) -> Result<WritePlan> {
        fork::fork(
            &self.env,
            &self.scope,
            ItemKind::Agent,
            self.name,
            HarnessId::Pi,
        )
    }

    fn captured(&self) -> PathBuf {
        crate::source::local_source_root(&self.env, &self.scope)
            .join("agents")
            .join(format!("{}.md", self.name))
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn verified_previous_pi_defaults_allow_a_fork_with_the_remaining_denies() {
    for (name, settings, previous, removed) in [
        ("rev", "role: reviewer\nmodel: inherit\n", REVIEWER, ""),
        ("plan", "role: planner\n", PLANNER, ", stop_subagent"),
    ] {
        let install = Installed::previous(name, settings, previous);
        let mut edited = previous.replace(ORIGINAL_BODY, EDITED_BODY);
        if !removed.is_empty() {
            assert!(edited.contains(removed));
            edited = edited.replace(removed, "");
        }
        fs::write(&install.rendered, &edited).unwrap();
        let plan = install.fork().unwrap();
        crate::apply::execute(&install.env, &plan.plan).unwrap();
        install.apply();
        let captured = fs::read_to_string(install.captured()).unwrap();
        let body = crate::frontmatter::split(&captured).unwrap().1;
        assert_eq!(body.trim(), EDITED_BODY, "{name}");
        let rendered = fs::read_to_string(&install.rendered).unwrap();
        let denies = |text: &str| {
            let (yaml, _) = crate::frontmatter::split(text).unwrap();
            crate::frontmatter::parse_tolerant(yaml)
                .unwrap()
                .map
                .string_list("deny-tools")
                .unwrap()
        };
        assert_eq!(denies(&rendered), denies(&edited), "{name}");
        let (header, _) = crate::frontmatter::split(&rendered).unwrap();
        let header = crate::frontmatter::parse_tolerant(header).unwrap().map;
        assert!(header.get("model").is_none(), "{name}");
        assert!(header.get("pane").is_none(), "{name}");
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn unverifiable_pi_restrictions_refuse_before_writing() {
    for matching in [true, false] {
        let install = Installed::previous("plan", "role: planner\n", PLANNER);
        let edited = PLANNER.replace(ORIGINAL_BODY, EDITED_BODY);
        let edited = if matching {
            edited.replace("delegate_subagent\n", "delegate_subagent, bash\n")
        } else {
            let changed = fs::read_to_string(&install.source)
                .unwrap()
                .replace(ORIGINAL_BODY, "Updated publisher instructions.");
            fs::write(&install.source, changed).unwrap();
            edited
        };
        fs::write(&install.rendered, &edited).unwrap();
        let manifest = manifest::manifest_path(&install.env, &install.scope);
        let record = lock::lock_path(&install.env, &install.scope);
        let manifest_before = fs::read(&manifest).unwrap();
        let record_before = fs::read(&record).unwrap();

        assert!(matches!(
            install.fork(),
            Err(CoreError::ForkWidensAccess { .. })
        ));
        assert_eq!(fs::read_to_string(&install.rendered).unwrap(), edited);
        assert_eq!(fs::read(&manifest).unwrap(), manifest_before);
        assert_eq!(fs::read(&record).unwrap(), record_before);
        assert!(!install.captured().exists());
    }
}
