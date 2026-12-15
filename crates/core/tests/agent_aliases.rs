//! Consumer files from the catalog rename reach the real lookup, plan and
//! transactional apply. The must-fail control runs this fixture on main.

use std::fs;
use std::path::{Path, PathBuf};

use crate::test_util::{git, rooted, source_path};
use kendex_core::apply::{self, Op};
use kendex_core::engine::{
    DeclarationStatus, EngineReport, PlanOptions, adopt, audit, desired::native_dir, plan_apply,
};
use kendex_core::env::{Env, FakeOs};
use kendex_core::frontmatter::{self, Map, Value};
use kendex_core::manifest::{self, DEFAULT_SOURCE_REPO, HookAgents};
use kendex_core::model::{HarnessId, ItemKind, Scope};
use kendex_core::source::{find_item, local_source_root, source_config_for};
use kendex_core::source_read::SealedSource;

struct Fixture {
    _tmp: tempfile::TempDir,
    env: Env,
    scope: Scope,
    project: PathBuf,
    source: PathBuf,
}

#[allow(clippy::unwrap_used)]
fn fixture(consumer: &str) -> Fixture {
    catalog_fixture(consumer, None)
}

#[allow(clippy::unwrap_used)]
fn catalog_fixture(consumer: &str, repo: Option<&str>) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let project = home.join("project");
    let source = repo.map_or_else(|| home.join("catalog"), |repo| home.join("git").join(repo));
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::create_dir_all(source.join("agents")).unwrap();
    fs::create_dir_all(source.join("skills/review/templates")).unwrap();
    fs::write(
        source.join("kendex.toml"),
        "is_source_catalog = true\n[agent-skills]\nmaintainer = []\nruntime = []\n",
    )
    .unwrap();
    for name in ["maintainer", "runtime"] {
        fs::write(
            source.join("agents").join(format!("{name}.md")),
            format!(
                "---\nname: {name}\ndescription: Change consumer code\nrole: engineer\n---\nBody.\n"
            ),
        )
        .unwrap();
    }
    fs::write(
        source.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review changes\n---\nBody.\n",
    )
    .unwrap();
    fs::write(source.join("skills/review/templates/issue.md"), "Labels: agent:generalist, agent:engineer.\nKeep agent:engineer-extra and otheragent:generalist.\n").unwrap();
    fs::write(
        source.join("skills/review/kendex.settings.toml.example"),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:generalist,agent:engineer\"\n",
    )
    .unwrap();
    fs::write(
        project.join("kendex.toml"),
        format!(
            "{consumer}\n[sources.cat]\n{}\n",
            repo.map_or_else(|| source_path(&source), |repo| format!("repo = '{repo}'"))
        ),
    )
    .unwrap();
    Fixture {
        _tmp: tmp,
        env: if repo.is_some() {
            publish_fixture(&home, &source, &project)
        } else {
            Env::fake(&home, FakeOs::Linux)
        },
        scope: Scope::Project {
            root: project.clone(),
        },
        project,
        source,
    }
}

/// Serve the declared GitHub catalog from a fixture repo under `home/git`.
#[allow(clippy::unwrap_used)]
pub(super) fn publish_fixture(home: &Path, source: &Path, project: &Path) -> Env {
    git(source, &["init", "--quiet", "-b", "main"]);
    git(source, &["add", "-A"]);
    git(
        source,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"],
    );
    let env = Env::fake(home, FakeOs::Linux).with_var(
        "KENDEX_GIT_BASE",
        &format!("file://{}", home.join("git").display()),
    );
    let manifest = manifest::load_for_mutation(&project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    let synced = kendex_core::remote::sync_sources(&env, &manifest).unwrap();
    assert!(synced.failures.is_empty(), "{:?}", synced.failures);
    env
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_allowlist_switches_when_refresh_removes_the_unedited_legacy_agent() {
    let f = dropped_dependency_fixture();
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    let manifest = f.project.join("kendex.toml");

    execute_pi_plan(&f, refresh_options());
    assert!(!agents.join("generalist.md").exists());
    assert_pi_delegate(&agents, &manifest, "maintainer");
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_allowlist_keeps_the_unedited_legacy_agent_without_a_sweep() {
    let f = dropped_dependency_fixture();
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    execute_pi_plan(&f, PlanOptions::current());
    assert_pi_delegate(&agents, &f.project.join("kendex.toml"), "generalist");
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_allowlist_uses_the_edited_legacy_agent_only_if_its_name_still_matches() {
    for (legacy_name, delegate) in [
        ("generalist", "generalist"),
        ("personal-generalist", "maintainer"),
    ] {
        let f = dropped_dependency_fixture();
        let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
        let manifest = f.project.join("kendex.toml");
        let legacy = agents.join("generalist.md");
        let content = fs::read_to_string(&legacy).unwrap();
        let edited = format!(
            "{}\nThe user's edit.\n",
            content.replacen("name: generalist\n", &format!("name: {legacy_name}\n"), 1)
        );
        fs::write(&legacy, &edited).unwrap();
        execute_pi_plan(&f, refresh_options());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), edited);
        assert_pi_delegate(&agents, &manifest, delegate);

        execute_pi_plan(
            &f,
            PlanOptions {
                overwrite_edited: true,
                ..refresh_options()
            },
        );
        assert!(!legacy.exists());
        assert_pi_delegate(&agents, &manifest, "maintainer");
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_allowlist_keeps_the_legacy_agent_if_its_catalog_disappears() {
    let f = dropped_dependency_fixture();
    let local = local_source_root(&f.env, &f.scope);
    fs::rename(&local, local.with_file_name("offline-catalog")).unwrap();
    let report = plan_apply(&f.env, &f.scope, &refresh_options()).unwrap();
    assert_eq!(report.declaration_status, DeclarationStatus::Incomplete);
    apply::execute(&f.env, &report.plan).unwrap();
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    assert_pi_delegate(&agents, &f.project.join("kendex.toml"), "generalist");
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_alias_render_does_not_release_the_edited_callers_dependency_hold() {
    let f = legacy_dependency_fixture(
        "[agents.runtime]\nsource = 'local'\n[agent-skills]\nruntime = ['old-guide']\n\
         [skills.lead]\nsource = 'local'",
    );
    let manifest = f.project.join("kendex.toml");
    let mut requested = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    requested.agent_skills.insert("runtime".into(), Vec::new());
    let released = toml::to_string(&requested).unwrap();
    let release =
        format!("{released}\n[agent-frontmatter.pi.runtime]\nallowed-subagents = ['generalist']\n");
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    let runtime = agents.join("runtime.md");

    // Let the real renderer produce the locally edited bytes that happen
    // to agree with one alias choice after the assignment is removed.
    fs::write(
        &manifest,
        format!("{release}\n[agents.generalist]\nsource = 'local'\n"),
    )
    .unwrap();
    let preview = plan_apply(&f.env, &f.scope, &PlanOptions::current()).unwrap();
    let edited = preview
        .plan
        .ops
        .iter()
        .find_map(|planned| match &planned.op {
            Op::WriteFile { path, bytes, .. } if path == &runtime => Some(bytes),
            _ => None,
        })
        .unwrap();
    fs::write(&runtime, edited).unwrap();
    fs::write(&manifest, release).unwrap();

    let report = plan_apply(&f.env, &f.scope, &refresh_options()).unwrap();
    let key = |kind, name| kendex_core::lock::entry_key(kind, name, HarnessId::Pi);
    assert!(
        report
            .record
            .entries
            .contains_key(&key(ItemKind::Skill, "old-guide"))
    );
    apply::execute(&f.env, &report.plan).unwrap();
    assert_eq!(fs::read(&runtime).unwrap(), *edited);
    assert_pi_delegate(&agents, &manifest, "generalist");
}

#[test]
#[allow(clippy::unwrap_used)]
fn pi_alias_retention_absorbs_an_edit_to_a_forked_caller() {
    let f = legacy_dependency_fixture(
        "[agents.runtime]\nsource = 'local'\n[agents.generalist]\nsource = 'local'\n\
         [agent-skills]\nruntime = ['old-guide']\n[skills.lead]\nsource = 'local'\n\
         [agent-frontmatter.pi.runtime]\nallowed-subagents = ['generalist']\n\
         [forks.agent.runtime]\nsource = 'cat'\nforked-at = '2026-01-01'",
    );
    let manifest = f.project.join("kendex.toml");
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    assert_pi_delegate(&agents, &manifest, "generalist");

    let mut requested = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    requested.skills.remove("lead");
    requested.agents.remove("generalist");
    fs::write(&manifest, toml::to_string(&requested).unwrap()).unwrap();
    let runtime = agents.join("runtime.md");
    let source = local_source_root(&f.env, &f.scope).join("agents/runtime.md");
    let before = fs::read_to_string(&source).unwrap();
    let key = |kind, name| kendex_core::lock::entry_key(kind, name, HarnessId::Pi);
    let caller = key(ItemKind::Agent, "runtime");
    let previous =
        kendex_core::lock::load(&kendex_core::lock::lock_path(&f.env, &f.scope)).unwrap();
    let installed = fs::read_to_string(&runtime).unwrap();
    let edited = installed.replace("Body.", "My fork edit.");
    assert_ne!(edited, installed);
    fs::write(&runtime, &edited).unwrap();

    let report = plan_apply(&f.env, &f.scope, &refresh_options()).unwrap();
    assert!(report.fork_edits.iter().any(|edit| {
        edit.kind == ItemKind::Agent && edit.name == "runtime" && edit.harness == HarnessId::Pi
    }));
    assert!(
        report
            .record
            .entries
            .contains_key(&key(ItemKind::Skill, "old-guide"))
    );
    assert_ne!(
        report.record.entries[&caller].rendered_hash,
        previous.entries[&caller].rendered_hash,
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), before);
    apply::execute(&f.env, &report.plan).unwrap();
    assert!(
        fs::read_to_string(&source)
            .unwrap()
            .contains("My fork edit.")
    );
    assert_eq!(fs::read_to_string(&runtime).unwrap(), edited);
    assert_pi_delegate(&agents, &manifest, "generalist");
}

#[allow(clippy::unwrap_used)]
fn dropped_dependency_fixture() -> Fixture {
    let f = legacy_dependency_fixture(
        "[agents.runtime]\nsource = 'cat'\n[skills.old-guide]\nsource = 'local'",
    );
    let path = f.project.join("kendex.toml");
    let installed = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        format!(
            "{installed}\n[agent-frontmatter.pi.runtime]\nallowed-subagents = ['generalist']\n"
        ),
    )
    .unwrap();
    fs::write(
        local_source_root(&f.env, &f.scope).join("skills/old-guide/SKILL.md"),
        format!("{LEGACY_SKILL}---\nBody.\n"),
    )
    .unwrap();
    f
}

const LEGACY_SKILL: &str = "---\nname: old-guide\ndescription: Guide the project\n";

#[allow(clippy::unwrap_used)]
fn legacy_dependency_fixture(consumer: &str) -> Fixture {
    let manifest = format!(
        "schema = 8\n[install]\nharnesses = ['pi']\nmethod = 'copy'\n\
         [agents.maintainer]\nsource = 'cat'\n[agent-frontmatter.pi.maintainer]\npane = false\n\
         {consumer}"
    );
    let f = catalog_fixture(&manifest, Some(DEFAULT_SOURCE_REPO));
    let local = local_source_root(&f.env, &f.scope);
    let guide = local.join("skills/old-guide/SKILL.md");
    fs::create_dir_all(guide.parent().unwrap()).unwrap();
    let lead = local.join("skills/lead/SKILL.md");
    fs::create_dir_all(lead.parent().unwrap()).unwrap();
    fs::write(
        &lead,
        "---\nname: lead\ndescription: Load the caller and its skill assignment\ndependencies:\n  agents: [runtime]\n---\nBody.\n",
    ).unwrap();
    fs::create_dir_all(local.join("agents")).unwrap();
    fs::copy(
        f.source.join("agents/runtime.md"),
        local.join("agents/runtime.md"),
    )
    .unwrap();
    fs::write(
        local.join("agents/generalist.md"),
        "---\nname: generalist\ndescription: Legacy agent\n---\nLegacy body.\n",
    )
    .unwrap();
    fs::write(
        &guide,
        format!("{LEGACY_SKILL}dependencies:\n  agents: [generalist]\n---\nBody.\n"),
    )
    .unwrap();
    execute_pi_plan(&f, PlanOptions::current());
    let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
    assert!(agents.join("generalist.md").is_file());

    f
}

fn refresh_options() -> PlanOptions {
    PlanOptions {
        sweep_unneeded: true,
        ..PlanOptions::current()
    }
}

#[allow(clippy::unwrap_used)]
fn execute_pi_plan(f: &Fixture, options: PlanOptions) {
    let report = plan_apply(&f.env, &f.scope, &options).unwrap();
    assert_eq!(report.declaration_status, DeclarationStatus::Complete);
    assert!(report.refused.is_empty());
    apply::execute(&f.env, &report.plan).unwrap();
}

#[allow(clippy::unwrap_used)]
fn assert_pi_delegate(agents: &Path, manifest: &Path, target: &str) {
    let caller = pi_frontmatter(&agents.join("runtime.md"));
    assert_eq!(
        caller.string_list("allowed-subagents"),
        Some(vec![target.to_owned()])
    );
    let child = pi_frontmatter(&agents.join(format!("{target}.md")));
    let value = |key| child.get(key).and_then(Value::as_str);
    assert_eq!(value("name"), Some(target));
    assert!(value("description").is_some_and(|description| !description.is_empty()));
    // The shipped Pi delegate-subagent-runtime test exercises the refusal
    // when this field identifies a persistent pane instead of a background agent.
    assert!(matches!(value("pane"), None | Some("false")));
    let saved = manifest::load_for_mutation(manifest).unwrap().unwrap();
    assert_eq!(
        saved.agent_frontmatter["pi"]["runtime"]
            .allowed_subagents
            .as_deref(),
        Some([target.to_owned()].as_slice())
    );
}

#[allow(clippy::unwrap_used)]
fn pi_frontmatter(path: &Path) -> Map {
    let text = fs::read_to_string(path).unwrap();
    let (yaml, _) = frontmatter::split(&text).unwrap();
    frontmatter::parse(yaml).unwrap()
}

#[test]
#[allow(clippy::unwrap_used)]
fn lookup_reads_old_names_through_the_catalog_resolver() {
    let f = fixture("schema = 8");
    let sealed = SealedSource::open(&f.source).unwrap();
    let config =
        source_config_for(&sealed, "https://github.com/VanillaGreenCom/Kendex.git").unwrap();
    for (old, new) in [("generalist", "maintainer"), ("engineer", "runtime")] {
        assert_eq!(
            find_item(&sealed, &config, ItemKind::Agent, old),
            Some(f.source.join("agents").join(format!("{new}.md")))
        );
        assert_eq!(
            find_item(&sealed, &config, ItemKind::Agent, new),
            Some(f.source.join("agents").join(format!("{new}.md")))
        );
        assert_eq!(find_item(&sealed, &config, ItemKind::Skill, old), None);
    }
    assert_eq!(
        find_item(&sealed, &config, ItemKind::Agent, "engineer-extra"),
        None
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn third_party_agents_keep_their_names_labels_and_settings() {
    let f = fixture(include_str!("fixtures/agent_aliases.toml"));
    for name in ["generalist", "engineer"] {
        fs::write(
            f.source.join("agents").join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: Third-party agent\n---\nBody.\n"),
        )
        .unwrap();
    }
    let settings = "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n";
    fs::write(f.project.join("kendex.settings.toml"), settings).unwrap();
    let sealed = SealedSource::open(&f.source).unwrap();
    let config = source_config_for(&sealed, "someone/kendex").unwrap();
    for name in ["generalist", "engineer"] {
        assert_eq!(
            find_item(&sealed, &config, ItemKind::Agent, name),
            Some(f.source.join("agents").join(format!("{name}.md")))
        );
    }

    let report = audit(&f.env, &f.scope).unwrap();
    assert_eq!(report.declaration_status, DeclarationStatus::Complete);
    assert!(
        report
            .warnings
            .iter()
            .all(|warning| warning.kind != ItemKind::Agent)
    );
    apply::execute(&f.env, &report.plan).unwrap();
    let manifest = kendex_core::manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    for name in ["generalist", "engineer"] {
        assert!(manifest.agents.contains_key(name));
        assert_eq!(manifest.agent_skills[name], ["review"]);
        assert!(
            f.project
                .join(".claude/agents")
                .join(format!("{name}.md"))
                .is_file()
        );
    }
    assert_eq!(
        fs::read_to_string(f.project.join("kendex.settings.toml")).unwrap(),
        settings
    );
    let installed = f.project.join(".claude/skills/review");
    for path in ["templates/issue.md", "kendex.settings.toml.example"] {
        assert_eq!(
            fs::read(installed.join(path)).unwrap(),
            fs::read(f.source.join("skills/review").join(path)).unwrap()
        );
    }
}

#[allow(clippy::unwrap_used)]
fn mixed_catalog_fixture(review_harnesses: &str) -> Fixture {
    let mut f = fixture(&format!(
        "schema = 8\n[install]\nharnesses = ['claude', 'pi']\nmethod = 'copy'\n\
         [agents.maintainer]\nsource = 'official'\n\
         [agents.engineer]\nsource = 'official'\n\
         [agent-frontmatter.pi.engineer]\nallowed-subagents = ['generalist']\n\
         [skills.review]\nsource = 'cat'\nharnesses = [{review_harnesses}]\n\
         [skills.guide]\nsource = 'official'\n\
         [skill-instructions]\nreview = 'Use agent:generalist and agent:engineer.'\n\
         guide = 'Consumer delegates to agent:generalist.'",
    ));
    fs::write(
        f.source.join("agents/generalist.md"),
        "---\nname: generalist\ndescription: Third-party agent\n---\nBody.\n",
    )
    .unwrap();
    fs::write(
        f.source.join("skills/review/kendex.settings.toml.example"),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:generalist,agent:engineer\"\nREVIEW_DELEGATES = \"agent:engineer\" # required\n",
    )
    .unwrap();
    fs::write(
        f.source.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review changes\ndependencies:\n  agents: [generalist]\n---\nBody.\n",
    )
    .unwrap();
    let home = f.project.parent().unwrap();
    let official = home.join("git").join(DEFAULT_SOURCE_REPO);
    fs::create_dir_all(official.join("agents")).unwrap();
    fs::copy(f.source.join("kendex.toml"), official.join("kendex.toml")).unwrap();
    let guide = official.join("skills/guide");
    fs::create_dir_all(&guide).unwrap();
    fs::write(guide.join("SKILL.md"), "---\nname: guide\ndescription: Guide the project\n---\nPublisher delegates to agent:generalist.\n").unwrap();
    for name in ["maintainer", "runtime"] {
        let path = format!("agents/{name}.md");
        fs::copy(f.source.join(&path), official.join(&path)).unwrap();
    }
    let manifest = f.project.join("kendex.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{before}\n[sources.official]\nrepo = '{DEFAULT_SOURCE_REPO}'\n"),
    )
    .unwrap();
    f.env = publish_fixture(home, &official, &f.project);
    fs::write(
        f.project.join("kendex.settings.toml"),
        "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n",
    )
    .unwrap();
    f
}

#[test]
#[allow(clippy::unwrap_used)]
fn catalog_text_and_consumer_labels_use_their_own_provenance() {
    for (review_harnesses, installs_pi_delegate) in [("'claude', 'pi'", true), ("'claude'", false)]
    {
        let f = mixed_catalog_fixture(review_harnesses);
        let options = PlanOptions {
            arriving_skills: ["review".to_owned()].into(),
            ..PlanOptions::current()
        };
        let report = plan_apply(&f.env, &f.scope, &options).unwrap();
        assert_eq!(report.declaration_status, DeclarationStatus::Complete);
        apply::execute(&f.env, &report.plan).unwrap();
        let saved = manifest::load_for_mutation(&f.project.join("kendex.toml"))
            .unwrap()
            .unwrap();
        assert!(!saved.agents.contains_key("generalist"));
        assert!(saved.agents.contains_key("runtime"));
        assert!(f.project.join(".claude/agents/generalist.md").is_file());
        let agents = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent).unwrap();
        assert_eq!(agents.join("generalist.md").is_file(), installs_pi_delegate);
        assert_eq!(
            saved.agent_frontmatter["pi"]["runtime"]
                .allowed_subagents
                .as_deref(),
            Some(["generalist".to_owned()].as_slice())
        );
        assert_eq!(
            pi_frontmatter(&agents.join("runtime.md")).string_list("allowed-subagents"),
            installs_pi_delegate.then(|| vec!["generalist".to_owned()])
        );
        let settings = fs::read_to_string(f.project.join("kendex.settings.toml")).unwrap();
        let settings: toml::Value = toml::from_str(&settings).unwrap();
        assert_eq!(
            settings["env"]["LINEAR_AGENT_LABELS"].as_str(),
            Some("agent:generalist,agent:runtime")
        );
        assert_eq!(
            settings["env"]["REVIEW_DELEGATES"].as_str(),
            Some("agent:engineer")
        );
        let installed = f.project.join(".claude/skills/review");
        assert!(
            fs::read_to_string(installed.join("SKILL.md"))
                .unwrap()
                .contains("Use agent:generalist and agent:runtime.")
        );
        for path in ["templates/issue.md", "kendex.settings.toml.example"] {
            assert_eq!(
                fs::read(installed.join(path)).unwrap(),
                fs::read(f.source.join("skills/review").join(path)).unwrap()
            );
        }
        let guide = fs::read_to_string(f.project.join(".claude/skills/guide/SKILL.md")).unwrap();
        assert!(guide.contains("Publisher delegates to agent:maintainer."));
        assert!(guide.contains("Consumer delegates to agent:generalist."));
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_legacy_consumer_renders_with_skills_labels_templates_and_one_warning_per_name() {
    let f = catalog_fixture(
        include_str!("fixtures/agent_aliases.toml"),
        Some(DEFAULT_SOURCE_REPO),
    );
    fs::write(f.project.join("kendex.settings.toml"), "# consumer settings\n[env]\nKEEP = 'untouched' # consumer\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer,agent:rust' # taxonomy\n").unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    assert_eq!(report.declaration_status, DeclarationStatus::Complete);
    assert!(report.refused.is_empty());
    for (old, new) in [("generalist", "maintainer"), ("engineer", "runtime")] {
        let warnings: Vec<_> = report
            .warnings
            .iter()
            .filter(|warning| warning.name == old && warning.harness.is_none())
            .collect();
        assert_eq!(warnings.len(), 1);
        let warning = warnings[0];
        assert!(warning.message.contains(new));
        for setting in [
            format!("agents.{old}"),
            format!("agent-skills.{old}"),
            format!("agent-additional-instructions.{old}"),
            format!("agent-launch-instructions.{old}"),
            format!("agent-frontmatter.pi.{old}"),
            "skill-instructions.review".to_owned(),
            "env.LINEAR_AGENT_LABELS".to_owned(),
            Path::new("templates")
                .join("issue.md")
                .display()
                .to_string(),
            "kendex.settings.toml.example".to_owned(),
        ] {
            assert!(
                warning.message.contains(&setting),
                "missing {setting}: {warning:?}"
            );
        }
    }
    apply::execute(&f.env, &report.plan).unwrap();
    for (name, instructions) in [
        ("maintainer", "Consumer maintainer instructions."),
        ("runtime", "Consumer runtime instructions."),
    ] {
        let agent = fs::read_to_string(f.project.join(".claude/agents").join(format!("{name}.md")))
            .unwrap();
        assert!(
            agent.lines().any(|line| line == "skills: review"),
            "{agent}"
        );
        assert!(agent.contains(instructions), "{agent}");
    }
    let template =
        fs::read_to_string(f.project.join(".claude/skills/review/templates/issue.md")).unwrap();
    assert_eq!(
        template,
        "Labels: agent:maintainer, agent:runtime.\nKeep agent:engineer-extra and otheragent:generalist.\n"
    );
    let settings = fs::read_to_string(f.project.join("kendex.settings.toml")).unwrap();
    assert_eq!(
        settings,
        "# consumer settings\n[env]\nKEEP = 'untouched' # consumer\nLINEAR_AGENT_LABELS = \"agent:maintainer,agent:runtime,agent:rust\" # taxonomy\n"
    );
    let manifest = kendex_core::manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    assert!(manifest.agents.contains_key("maintainer"));
    assert!(manifest.agents.contains_key("runtime"));
    assert_custom_hooks(&f, &manifest, &report);
    for (name, allowed, launch) in [
        ("maintainer", "runtime", "Launch agent:runtime."),
        ("runtime", "maintainer", "Launch agent:maintainer."),
    ] {
        assert_eq!(manifest.agent_skills[name], ["review"]);
        assert_eq!(manifest.agent_launch_instructions[name], launch);
        assert_eq!(
            manifest.agent_frontmatter["pi"][name]
                .allowed_subagents
                .as_deref(),
            Some([allowed.to_owned()].as_slice())
        );
    }
    let after = audit(&f.env, &f.scope).unwrap();
    assert_eq!(after.declaration_status, DeclarationStatus::Complete);
    assert!(
        after
            .warnings
            .iter()
            .filter(|warning| ["generalist", "engineer"].contains(&warning.name.as_str()))
            .all(|warning| !warning.message.contains("agents.generalist")
                && !warning.message.contains("agents.engineer")
                && !warning.message.contains("custom-hooks"))
    );
}

#[allow(clippy::unwrap_used)]
fn assert_custom_hooks(
    f: &Fixture,
    manifest: &kendex_core::manifest::Manifest,
    report: &EngineReport,
) {
    let cases = [
        (
            "scalar",
            HookAgents::One("maintainer".into()),
            &["maintainer"][..],
            true,
        ),
        (
            "list",
            HookAgents::Many(vec!["maintainer".into(), "reviewer".into(), "all".into()]),
            &["maintainer"][..],
            true,
        ),
        (
            "role",
            HookAgents::One("engineer".into()),
            &["maintainer", "runtime"][..],
            false,
        ),
        (
            "role-list",
            HookAgents::Many(vec!["engineer".into()]),
            &["maintainer", "runtime"][..],
            false,
        ),
        ("everyone", HookAgents::One("all".into()), &[][..], false),
    ];
    assert_eq!(manifest.custom_hooks.len(), cases.len());
    for (index, (name, selector, recipients, renamed)) in cases.into_iter().enumerate() {
        assert_eq!(manifest.custom_hooks[index].agents, selector, "{name}");
        for old in ["generalist", "engineer"] {
            let warning = report
                .warnings
                .iter()
                .find(|warning| warning.name == old && warning.harness.is_none())
                .unwrap();
            let setting = format!("custom-hooks[{index}].agents");
            assert_eq!(
                warning.message.contains(&setting),
                old == "generalist" && renamed,
                "{setting}: {warning:?}"
            );
        }
        for agent_name in ["maintainer", "runtime"] {
            let agent = fs::read_to_string(
                f.project
                    .join(".claude/agents")
                    .join(format!("{agent_name}.md")),
            )
            .unwrap();
            assert_eq!(
                agent.contains(&format!("command: \"./{name}.sh\"")),
                recipients.contains(&agent_name),
                "{name} on {agent_name}: {agent}"
            );
        }
    }
    let hook_registry: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(f.project.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(
        hook_registry["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "./everyone.sh"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_taxonomy_without_an_arriving_skill_still_resolves_legacy_labels() {
    let f = catalog_fixture("schema = 8", Some(DEFAULT_SOURCE_REPO));
    fs::write(
        f.project.join("kendex.settings.toml"),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:generalist,agent:engineer\"\n",
    )
    .unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    assert_eq!(report.warnings.len(), 2);
    apply::execute(&f.env, &report.plan).unwrap();
    assert_eq!(
        fs::read_to_string(f.project.join("kendex.settings.toml")).unwrap(),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:maintainer,agent:runtime\"\n"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn two_settings_for_one_agent_are_refused_before_writes() {
    for (section, settings) in [
        (
            "agents",
            "[agents.generalist]\nsource = 'cat'\n[agents.maintainer]\nsource = 'cat'\n",
        ),
        (
            "agent-skills",
            "[agent-skills]\ngeneralist = ['review']\nmaintainer = []\n",
        ),
        (
            "agent-additional-instructions",
            "[agent-additional-instructions]\ngeneralist = 'old'\nmaintainer = 'new'\n",
        ),
    ] {
        let f = catalog_fixture(
            &format!("schema = 8\n{settings}"),
            Some(DEFAULT_SOURCE_REPO),
        );
        let before = fs::read(f.project.join("kendex.toml")).unwrap();
        let result = audit(&f.env, &f.scope);
        assert!(
            matches!(
                result,
                Err(kendex_core::error::CoreError::AgentAliasCollision { .. })
            ),
            "{section}"
        );
        assert_eq!(fs::read(f.project.join("kendex.toml")).unwrap(), before);
    }
}

#[derive(Clone, Copy, Debug)]
enum LocalOrigin {
    Fork,
    Adopt,
}

/// Fork stores the edited agent under its installed name. The fixture pins
/// its captured declaration and provenance; adoption runs the capture producer.
#[test]
#[allow(clippy::unwrap_used)]
fn local_forks_and_adoptions_keep_their_names_and_customizations() {
    for origin in [LocalOrigin::Fork, LocalOrigin::Adopt] {
        let f = fixture(include_str!("fixtures/agent_aliases_local.toml"));
        for scope in [Scope::Global, f.scope.clone()] {
            let path = kendex_core::manifest::manifest_path(&f.env, &scope);
            let before = capture_local_agents(&f, &scope, origin);
            let local = local_source_root(&f.env, &scope);
            let captured: Vec<_> = ["generalist", "engineer"]
                .map(|name| fs::read(local.join("agents").join(format!("{name}.md"))).unwrap())
                .into();
            if let Scope::Project { root } = &scope {
                fs::write(
                    root.join("kendex.settings.toml"),
                    "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n",
                )
                .unwrap();
            }
            let report = audit(&f.env, &scope).unwrap();
            assert_eq!(
                report.declaration_status,
                DeclarationStatus::Complete,
                "local identity lost for {origin:?} in {scope:?}"
            );
            assert!(report.refused.is_empty());
            assert!(
                report
                    .warnings
                    .iter()
                    .all(|warning| warning.harness.is_some()
                        || !["generalist", "engineer"].contains(&warning.name.as_str()))
            );
            apply::execute(&f.env, &report.plan).unwrap();
            let after = kendex_core::manifest::load_for_mutation(&path)
                .unwrap()
                .unwrap();
            assert_eq!(after, before, "{origin:?} in {scope:?}");
            assert_local_renderings(&f.env, &scope, &local, &captured);
            if let Scope::Project { root } = &scope {
                assert_eq!(
                    fs::read_to_string(root.join("kendex.settings.toml")).unwrap(),
                    "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n"
                );
                assert_eq!(
                    fs::read_to_string(root.join(".claude/skills/review/templates/issue.md"))
                        .unwrap(),
                    fs::read_to_string(f.source.join("skills/review/templates/issue.md")).unwrap()
                );
            }
            let settled = audit(&f.env, &scope).unwrap();
            assert_eq!(settled.declaration_status, DeclarationStatus::Complete);
            assert!(settled.drift.is_empty());
        }
    }
}

#[allow(clippy::unwrap_used)]
fn capture_local_agents(
    f: &Fixture,
    scope: &Scope,
    origin: LocalOrigin,
) -> kendex_core::manifest::Manifest {
    let path = kendex_core::manifest::manifest_path(&f.env, scope);
    let mut manifest = kendex_core::manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    if matches!(origin, LocalOrigin::Adopt) {
        manifest.forks.clear();
    }
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, toml::to_string(&manifest).unwrap()).unwrap();
    let local = local_source_root(&f.env, scope);
    let agents = native_dir(&f.env, scope, HarnessId::Claude, ItemKind::Agent).unwrap();
    for name in ["generalist", "engineer"] {
        let content =
            format!("---\nname: {name}\ndescription: Local agent\n---\nMy {name} body.\n");
        match origin {
            LocalOrigin::Fork => {
                fs::create_dir_all(local.join("agents")).unwrap();
                fs::write(local.join("agents").join(format!("{name}.md")), &content).unwrap();
            }
            LocalOrigin::Adopt => {
                fs::create_dir_all(&agents).unwrap();
                fs::write(agents.join(format!("{name}.md")), &content).unwrap();
                let plan = adopt::adopt(&f.env, scope, ItemKind::Agent, name, &[HarnessId::Claude])
                    .unwrap();
                apply::execute(&f.env, &plan).unwrap();
            }
        }
    }
    manifest
}

#[allow(clippy::unwrap_used)]
fn assert_local_renderings(
    env: &Env,
    scope: &Scope,
    local: &std::path::Path,
    captured: &[Vec<u8>],
) {
    let sealed = SealedSource::open(local).unwrap();
    let config = source_config_for(&sealed, "local").unwrap();
    let agents = native_dir(env, scope, HarnessId::Claude, ItemKind::Agent).unwrap();
    for (index, (name, canonical, peer)) in [
        ("generalist", "maintainer", "engineer"),
        ("engineer", "runtime", "generalist"),
    ]
    .into_iter()
    .enumerate()
    {
        let file = local.join("agents").join(format!("{name}.md"));
        assert_eq!(
            find_item(&sealed, &config, ItemKind::Agent, name),
            Some(file.clone())
        );
        assert_eq!(fs::read(&file).unwrap(), captured[index]);
        assert!(
            !local
                .join("agents")
                .join(format!("{canonical}.md"))
                .exists()
        );
        let agent = fs::read_to_string(agents.join(format!("{name}.md"))).unwrap();
        for expected in [
            format!("name: {name}"),
            format!("My {name} body."),
            format!("Local {name} instructions: agent:{peer}."),
            format!("Launch agent:{peer}."),
            "skills: review".to_owned(),
        ] {
            assert!(agent.contains(&expected), "missing {expected}: {agent}");
        }
        assert_eq!(
            agent.contains("./local.sh"),
            name == "generalist",
            "{agent}"
        );
        assert!(
            fs::read_to_string(agents.join(format!("{canonical}.md")))
                .unwrap()
                .contains("Body.")
        );
    }
}
