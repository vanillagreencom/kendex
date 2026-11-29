//! Consumer files from the catalog rename reach the real lookup, plan and
//! transactional apply. The must-fail control runs this fixture on main.

use std::fs;
use std::path::{Path, PathBuf};

use crate::test_util::{rooted, source_path};
use kendex_core::apply;
use kendex_core::engine::ops::{AddRequest, add, remove};
use kendex_core::engine::{
    Asked, DeclarationStatus, DriftState, EngineReport, Held, PlanOptions, adopt, audit,
    desired::native_dir, plan_apply,
};
use kendex_core::env::{Env, FakeOs};
use kendex_core::manifest::{self, DEFAULT_SOURCE_REPO, HookAgents};
use kendex_core::model::{HarnessId, ItemKind, Scope};
use kendex_core::process::Hardened;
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
    fixture_with_catalog(consumer, None)
}

fn official_fixture(consumer: &str) -> Fixture {
    fixture_with_catalog(consumer, Some(DEFAULT_SOURCE_REPO))
}

#[allow(clippy::unwrap_used)]
fn fixture_with_catalog(consumer: &str, repo: Option<&str>) -> Fixture {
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
        env: match repo {
            Some(_) => publish_fixture(&home, &source, &project),
            None => Env::fake(&home, FakeOs::Linux),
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
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    ] {
        assert!(
            Hardened::git(args, Some(source))
                .run()
                .unwrap()
                .status
                .success(),
            "git {args:?}"
        );
    }
    let base = format!("file://{}", home.join("git").display());
    let env = Env::fake(home, FakeOs::Linux).with_var("KENDEX_GIT_BASE", &base);
    let manifest = manifest::load_for_mutation(&project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    let synced = kendex_core::remote::sync_sources(&env, &manifest).unwrap();
    assert!(synced.failures.is_empty(), "{:?}", synced.failures);
    env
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
fn mixed_catalog_fixture(consumer: &str) -> Fixture {
    let mut f = fixture(&format!(
        "schema = 8\n[install]\nharnesses = ['claude']\nmethod = 'copy'\n{consumer}"
    ));
    fs::write(
        f.source.join("agents/generalist.md"),
        "---\nname: generalist\ndescription: Third-party agent\n---\nBody.\n",
    )
    .unwrap();
    let third_party_config = f.source.join("kendex.toml");
    let third_party = fs::read_to_string(&third_party_config).unwrap();
    fs::write(
        third_party_config,
        format!("{third_party}\n[bundles.reviewers]\nagents = ['generalist']\n[bundles.runners]\nagents = ['runtime']\n"),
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
    fs::write(
        official.join("kendex.toml"),
        format!("{}\n[bundles.runners]\nagents = ['runtime']\n[bundles.maintainers]\nagents = ['maintainer']\n", third_party.replace("maintainer = []\nruntime = []", "maintainer = ['assigned']\nruntime = ['assigned']")),
    )
    .unwrap();
    for name in ["maintainer", "runtime"] {
        let path = format!("agents/{name}.md");
        fs::copy(f.source.join(&path), official.join(&path)).unwrap();
    }
    fs::write(
        official.join("agents/scout.md"),
        "---\nname: scout\ndescription: Scout the project\n---\nBody.\n",
    )
    .unwrap();
    for (name, body) in [
        (
            "policy",
            "dependencies:\n  agents: [runtime]\n---\nPublisher delegates to agent:generalist.\n",
        ),
        ("assigned", "---\nAssigned by the consumer.\n"),
        (
            "bootstrap",
            "dependencies:\n  agents: [maintainer]\n---\nStart with the maintainer.\n",
        ),
    ] {
        let dir = official.join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Official {name}\n{body}"),
        )
        .unwrap();
    }
    let manifest = f.project.join("kendex.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{before}\n[sources.official]\nrepo = '{DEFAULT_SOURCE_REPO}'\n"),
    )
    .unwrap();
    f.env = publish_fixture(home, &official, &f.project);
    f
}

#[test]
#[allow(clippy::unwrap_used)]
fn catalog_text_and_consumer_labels_use_their_own_provenance() {
    let f = mixed_catalog_fixture(
        "[agents.maintainer]\nsource = 'official'\n\
         [skills.review]\nsource = 'cat'\n\
         [skills.policy]\nsource = 'official'\n\
         [agent-additional-instructions]\n\
         generalist = 'Third-party work stays here.'\n\
         engineer = 'Official runtime work goes here.'\n\
         [agent-skills]\nengineer = ['assigned']\n\
         [skill-instructions]\n\
         review = 'Use agent:generalist and agent:engineer.'\n\
         policy = 'Consumer delegates to agent:generalist.'",
    );
    let manifest = f.project.join("kendex.toml");
    let settings = f.project.join("kendex.settings.toml");
    fs::write(
        &settings,
        "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n",
    )
    .unwrap();

    let report = audit(&f.env, &f.scope).unwrap();
    assert_eq!(report.declaration_status, DeclarationStatus::Complete);
    apply::execute(&f.env, &report.plan).unwrap();
    assert_eq!(
        fs::read_to_string(settings).unwrap(),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:generalist,agent:runtime\"\n"
    );
    let planned = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    assert!(!planned.agents.contains_key("generalist"));
    assert!(!planned.agents.contains_key("runtime"));
    assert_eq!(planned.agent_skills["runtime"], ["assigned"]);
    for (agent, instruction) in [
        ("generalist", "Third-party work stays here."),
        ("runtime", "Official runtime work goes here."),
    ] {
        let text = fs::read_to_string(f.project.join(".claude/agents").join(format!("{agent}.md")))
            .unwrap();
        assert!(text.contains(instruction));
    }
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.name == "engineer" && warning.harness.is_none())
    );
    let skills = f.project.join(".claude/skills");
    assert!(skills.join("assigned/SKILL.md").is_file());
    let policy = fs::read_to_string(skills.join("policy/SKILL.md")).unwrap();
    assert!(policy.contains("Publisher delegates to agent:maintainer."));
    assert!(policy.contains("Consumer delegates to agent:generalist."));
    let installed = skills.join("review");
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
}

#[test]
#[allow(clippy::unwrap_used)]
fn suppression_follows_the_supplier_of_the_legacy_agent() {
    for (declarations, written, suppressed) in [
        (
            "[agents.maintainer]\nsource = 'official'\n[bundles.reviewers]\nsource = 'cat'",
            Some("generalist"),
            &[][..],
        ),
        (
            "[agents.maintainer]\nsource = 'official'\n[bundles.reviewers]\nsource = 'cat'\n[suppressed]\nagent = ['generalist']",
            None,
            &["generalist"],
        ),
        (
            "[agents.maintainer]\nsource = 'official'\n[skills.review]\nsource = 'cat'\n[suppressed]\nagent = ['generalist']",
            None,
            &["generalist"],
        ),
        (
            "[bundles.runners]\nsource = 'official'\n[suppressed]\nagent = ['engineer']",
            None,
            &["runtime"],
        ),
        (
            "[bundles.runners]\nsource = 'cat'\n[suppressed]\nagent = ['engineer']",
            Some("runtime"),
            &["engineer"],
        ),
        (
            "[bundles.runners]\nsource = 'official'\n[skills.review]\nsource = 'cat'\n[suppressed]\nagent = ['engineer', 'generalist']",
            None,
            &["runtime", "generalist"],
        ),
    ] {
        let f = mixed_catalog_fixture(declarations);
        let report = audit(&f.env, &f.scope).unwrap();
        apply::execute(&f.env, &report.plan).unwrap();
        let manifest = manifest::load_for_mutation(&f.project.join("kendex.toml"))
            .unwrap()
            .unwrap();
        let names = manifest
            .suppressed
            .get(&ItemKind::Agent)
            .map_or(&[][..], Vec::as_slice);
        assert!(
            names
                .iter()
                .map(String::as_str)
                .eq(suppressed.iter().copied()),
            "{declarations}"
        );
        for name in ["generalist", "runtime"] {
            let file = f.project.join(".claude/agents").join(format!("{name}.md"));
            assert_eq!(
                file.is_file(),
                written == Some(name),
                "{declarations}: {name}"
            );
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_catalog_outage_cannot_reassign_a_kept_removed_agent() {
    let mut readings = Vec::new();
    for (supplier, missing_agent_only) in [
        ("[bundles.reviewers]", false),
        ("[skills.review]", false),
        ("[skills.review]", true),
    ] {
        let f = mixed_catalog_fixture(&format!(
            "[agents.maintainer]\nsource = 'official'\n{supplier}\nsource = 'cat'\n\
             [agent-additional-instructions]\ngeneralist = 'Review for this project.'"
        ));
        let manifest = f.project.join("kendex.toml");
        let settings = f.project.join("kendex.settings.toml");
        let taxonomy = "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist'\n";
        fs::write(&settings, taxonomy).unwrap();
        let agent = f.project.join(".claude/agents/generalist.md");
        let report = audit(&f.env, &f.scope).unwrap();
        apply::execute(&f.env, &report.plan).unwrap();
        assert!(agent.is_file(), "{supplier}");
        let report = remove(
            &f.env,
            &f.scope,
            &["generalist".into()],
            Some(ItemKind::Agent),
            false,
        )
        .unwrap();
        apply::execute(&f.env, &report.plan).unwrap();
        assert!(!agent.exists(), "{supplier}");

        let missing = if missing_agent_only {
            f.source.join("agents/generalist.md")
        } else {
            f.source.clone()
        };
        let offline = missing.with_extension("offline");
        fs::rename(&missing, &offline).unwrap();
        for phase in ["offline", "restored"] {
            if phase == "restored" {
                fs::rename(&offline, &missing).unwrap();
            }
            let report = audit(&f.env, &f.scope).unwrap();
            apply::execute(&f.env, &report.plan).unwrap();
            let saved = manifest::load_for_mutation(&manifest).unwrap().unwrap();
            readings.push((
                supplier,
                missing_agent_only,
                phase,
                saved.suppressed.get(&ItemKind::Agent).cloned(),
                saved
                    .agent_additional_instructions
                    .get("generalist")
                    .cloned(),
                fs::read_to_string(&settings).unwrap(),
                agent.exists(),
            ));
        }
    }
    let expected = |supplier, missing_agent_only, phase| {
        (
            supplier,
            missing_agent_only,
            phase,
            Some(vec!["generalist".to_owned()]),
            Some("Review for this project.".to_owned()),
            "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist'\n".to_owned(),
            false,
        )
    };
    assert_eq!(
        readings,
        [
            expected("[bundles.reviewers]", false, "offline"),
            expected("[bundles.reviewers]", false, "restored"),
            expected("[skills.review]", false, "offline"),
            expected("[skills.review]", false, "restored"),
            expected("[skills.review]", true, "offline"),
            expected("[skills.review]", true, "restored"),
        ]
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_qualified_legacy_add_changes_only_the_official_agent() {
    for (declarations, enabled, third_party_installed, kept_removed) in [
        ("[agents.generalist]\nsource = 'cat'", true, true, false),
        (
            "[bundles.reviewers]\nsource = 'cat'\n[suppressed]\nagent = ['generalist', 'maintainer']",
            true,
            false,
            true,
        ),
        (
            "[agents.generalist]\nsource = 'official'\nenabled = false",
            false,
            false,
            false,
        ),
        (
            "[bundles.maintainers]\nsource = 'official'\n[suppressed]\nagent = ['generalist']",
            true,
            false,
            false,
        ),
    ] {
        let f = mixed_catalog_fixture(declarations);
        // The legacy manifest in the last row has never been applied by a
        // build that knows its replacement.
        if third_party_installed {
            let report = audit(&f.env, &f.scope).unwrap();
            apply::execute(&f.env, &report.plan).unwrap();
        }
        let report = add(
            &f.env,
            &f.scope,
            &AddRequest {
                agents: vec!["official::generalist".into()],
                ..AddRequest::default()
            },
        )
        .unwrap();
        let Asked::Named(asked) = &report.asked else {
            panic!("Expected a named add");
        };
        assert!(asked.contains(&Held::Item {
            kind: ItemKind::Agent,
            name: "maintainer".into()
        }));
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.name == "generalist")
        );
        apply::execute(&f.env, &report.plan).unwrap();
        let saved = manifest::load_for_mutation(&f.project.join("kendex.toml"))
            .unwrap()
            .unwrap();
        assert_eq!(saved.agents["maintainer"].source, "official");
        assert_eq!(saved.agents["maintainer"].enabled, enabled);
        let agents_dir = f.project.join(".claude/agents");
        assert_eq!(
            agents_dir.join("generalist.md").is_file(),
            third_party_installed
        );
        let names = saved
            .suppressed
            .get(&ItemKind::Agent)
            .map_or(&[][..], Vec::as_slice);
        assert!(
            names
                .iter()
                .map(String::as_str)
                .eq(kept_removed.then_some("generalist"))
        );
        assert_eq!(
            saved
                .agents
                .get("generalist")
                .map(|decl| decl.source.as_str()),
            third_party_installed.then_some("cat")
        );
        assert_eq!(saved.skills["assigned"].source, "official");
        assert!(f.project.join(".claude/skills/assigned/SKILL.md").is_file());
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn an_upstream_skill_merge_keeps_the_first_pass_alias_proof() {
    let f = mixed_catalog_fixture(
        "[agents.generalist]\nsource = 'cat'\n[bundles.runners]\nsource = 'official'\n\
         [agent-skills]\ngeneralist = []",
    );
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let manifest = f.project.join("kendex.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{before}\n[suppressed]\nagent = ['engineer']\n"),
    )
    .unwrap();
    let settings = f.project.join("kendex.settings.toml");
    fs::write(&settings, "[env]\nLINEAR_AGENT_LABELS = 'agent:engineer'\n").unwrap();
    let config = f.source.join("kendex.toml");
    let before = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        before.replace("[agent-skills]", "[agent-skills]\ngeneralist = ['review']"),
    )
    .unwrap();

    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let saved = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    assert_eq!(saved.agent_skills["generalist"], ["review"]);
    assert_eq!(saved.suppressed[&ItemKind::Agent], ["runtime"]);
    assert_eq!(
        fs::read_to_string(settings).unwrap(),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:runtime\"\n"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn an_upstream_skill_merge_can_reach_a_kept_removed_literal_agent() {
    let f = mixed_catalog_fixture(
        "[agents.maintainer]\nsource = 'official'\n[skills.bootstrap]\nsource = 'cat'\n\
         [agent-skills]\ncoordinator = []\n[agent-additional-instructions]\ngeneralist = 'Local review.'",
    );
    fs::write(
        f.source.join("agents/coordinator.md"),
        "---\nname: coordinator\ndescription: Coordinate the review\n---\nBody.\n",
    )
    .unwrap();
    let bootstrap = f.source.join("skills/bootstrap/SKILL.md");
    fs::create_dir_all(bootstrap.parent().unwrap()).unwrap();
    let bootstrap_start = "---\nname: bootstrap\ndescription: Start the review\ndependencies:\n";
    fs::write(
        &bootstrap,
        format!("{bootstrap_start}  agents: [coordinator, generalist]\n---\nBody.\n"),
    )
    .unwrap();
    let settings = f.project.join("kendex.settings.toml");
    let taxonomy = "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist'\n";
    fs::write(&settings, taxonomy).unwrap();
    let review_agent = f.project.join(".claude/agents/generalist.md");
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    assert!(review_agent.is_file());
    let report = remove(
        &f.env,
        &f.scope,
        &["generalist".into()],
        Some(ItemKind::Agent),
        false,
    )
    .unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    assert!(!review_agent.exists());

    fs::write(
        &bootstrap,
        format!("{bootstrap_start}  agents: [coordinator]\n---\nBody.\n"),
    )
    .unwrap();
    let config = f.source.join("kendex.toml");
    let before = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        before.replace("[agent-skills]", "[agent-skills]\ncoordinator = ['review']"),
    )
    .unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let saved = manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.agent_skills["coordinator"], ["review"]);
    assert_eq!(saved.suppressed[&ItemKind::Agent], ["generalist"]);
    assert_eq!(
        saved.agent_additional_instructions["generalist"],
        "Local review."
    );
    assert_eq!(fs::read_to_string(settings).unwrap(), taxonomy);
    assert!(!review_agent.exists());
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_legacy_assignment_can_establish_another_official_alias() {
    let f = mixed_catalog_fixture(
        "[skills.bootstrap]\nsource = 'official'\n[agent-skills]\ngeneralist = ['policy']\n\
         [suppressed]\nagent = ['engineer']",
    );
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let saved = manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.agent_skills["maintainer"], ["policy"]);
    assert_eq!(saved.suppressed[&ItemKind::Agent], ["runtime"]);
    assert!(f.project.join(".claude/skills/policy/SKILL.md").is_file());
    assert!(!f.project.join(".claude/agents/runtime.md").exists());
}

#[test]
#[allow(clippy::unwrap_used)]
fn an_unread_supplier_defers_official_writes_with_unresolved_legacy_constraints() {
    let denies_bash = |text: &String| {
        text.lines()
            .find_map(|line| line.strip_prefix("disallowedTools: "))
            .is_some_and(|tools| tools.split(',').any(|tool| tool.trim() == "Bash"))
    };
    for restriction in [true, false] {
        let f = mixed_catalog_fixture(if restriction {
            "[skills.review]\nsource = 'cat'\n[agents.runtime]\nsource = 'official'\n\
             [agent-frontmatter.claude.runtime]\ndeny-tools = ['Bash']"
        } else {
            "[skills.review]\nsource = 'cat'\n[bundles.runners]\nsource = 'official'\n\
             [suppressed]\nagent = ['engineer']"
        });
        let runtime = f.project.join(".claude/agents/runtime.md");
        let manifest = f.project.join("kendex.toml");
        if restriction {
            let report = audit(&f.env, &f.scope).unwrap();
            apply::execute(&f.env, &report.plan).unwrap();
            let before = fs::read_to_string(&manifest).unwrap();
            fs::write(
                &manifest,
                before.replace(
                    "agent-frontmatter.claude.runtime",
                    "agent-frontmatter.claude.engineer",
                ),
            )
            .unwrap();
        }
        let before = runtime
            .is_file()
            .then(|| fs::read_to_string(&runtime).unwrap());
        assert_eq!(
            before.as_ref().map(denies_bash),
            restriction.then_some(true)
        );
        let offline = f.source.with_extension("offline");
        fs::rename(&f.source, &offline).unwrap();
        let report = audit(&f.env, &f.scope).unwrap();
        apply::execute(&f.env, &report.plan).unwrap();
        let after = runtime
            .is_file()
            .then(|| fs::read_to_string(&runtime).unwrap());
        assert_eq!(after, before, "restriction={restriction}");

        fs::rename(&offline, &f.source).unwrap();
        let report = audit(&f.env, &f.scope).unwrap();
        apply::execute(&f.env, &report.plan).unwrap();
        let saved = manifest::load_for_mutation(&manifest).unwrap().unwrap();
        if restriction {
            assert!(saved.agent_frontmatter["claude"].contains_key("runtime"));
            assert!(denies_bash(&fs::read_to_string(runtime).unwrap()));
        } else {
            assert_eq!(saved.suppressed[&ItemKind::Agent], ["runtime"]);
            assert!(!runtime.exists());
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn suppressing_one_alias_cannot_take_another_suppliers_removal() {
    let f = mixed_catalog_fixture(
        "[agents.maintainer]\nsource = 'official'\n[skills.policy]\nsource = 'official'\n\
         [skills.review]\nsource = 'cat'\n[agent-additional-instructions]\ngeneralist = 'Third-party review.'",
    );
    fs::write(
        f.source.join("agents/coordinator.md"),
        "---\nname: coordinator\ndescription: Coordinate the review\n---\nBody.\n",
    )
    .unwrap();
    let config = f.source.join("kendex.toml");
    let before = fs::read_to_string(&config).unwrap();
    fs::write(
        config,
        before.replace(
            "[agent-skills]",
            "[agent-skills]\ncoordinator = ['assigned']",
        ),
    )
    .unwrap();
    let review = f.source.join("skills/review/SKILL.md");
    let assigned = f.source.join("skills/assigned/SKILL.md");
    fs::create_dir_all(assigned.parent().unwrap()).unwrap();
    let write_skill = |file: &Path, name, agents| {
        fs::write(file, format!("---\nname: {name}\ndescription: Fixture skill\ndependencies:\n  agents: [{agents}]\n---\n{agents}\n")).unwrap();
    };
    write_skill(&review, "review", "coordinator, generalist");
    write_skill(&assigned, "assigned", "");
    let settings = f.project.join("kendex.settings.toml");
    fs::write(
        &settings,
        "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n",
    )
    .unwrap();
    // Keep the taxonomy on disk in its legacy form until the catalog move.
    let initial = audit(&f.env, &f.scope).unwrap();
    assert_eq!(
        initial.record.entries["skill:assigned:claude"].source,
        "official"
    );
    apply::execute(&f.env, &initial.plan).unwrap();
    let agents = f.project.join(".claude/agents");
    assert!(agents.join("generalist.md").is_file());
    let removed = remove(
        &f.env,
        &f.scope,
        &["generalist".into()],
        Some(ItemKind::Agent),
        false,
    )
    .unwrap();
    apply::execute(&f.env, &removed.plan).unwrap();
    assert!(!agents.join("generalist.md").exists());

    write_skill(&review, "review", "coordinator");
    write_skill(&assigned, "assigned", "generalist");
    let manifest = f.project.join("kendex.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        before.replace(
            "agent = [\"generalist\"]",
            "agent = ['engineer', 'generalist']",
        ),
    )
    .unwrap();
    fs::write(
        &settings,
        "[env]\nLINEAR_AGENT_LABELS = 'agent:generalist,agent:engineer'\n",
    )
    .unwrap();
    let report = plan_apply(
        &f.env,
        &f.scope,
        &PlanOptions {
            sweep_unneeded: true,
            ..PlanOptions::current()
        },
    )
    .unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let saved = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    assert_eq!(
        saved.suppressed[&ItemKind::Agent],
        ["runtime", "generalist"]
    );
    assert_eq!(
        saved.agent_additional_instructions["generalist"],
        "Third-party review."
    );
    assert_eq!(
        fs::read_to_string(settings).unwrap(),
        "[env]\nLINEAR_AGENT_LABELS = \"agent:generalist,agent:runtime\"\n"
    );
    // The final graph reached the competing copy, while installation still
    // refuses to replace a skill already recorded from another catalog.
    assert!(report.drift.iter().any(|row| row.kind == ItemKind::Skill
        && row.name == "assigned"
        && row.state == DriftState::Conflict));
    assert_eq!(
        report.record.entries["skill:assigned:claude"].source,
        "official"
    );
    assert!(
        !report
            .drift
            .iter()
            .any(|row| row.name == "maintainer" && row.state == DriftState::Conflict)
    );
    assert!(!agents.join("generalist.md").exists());
    assert!(!agents.join("runtime.md").exists());
}

#[test]
#[allow(clippy::unwrap_used)]
fn an_unresolved_delegate_holds_only_its_pi_agent_file() {
    let f = mixed_catalog_fixture(
        "[agents.maintainer]\nsource = 'official'\n[agents.scout]\nsource = 'official'\n[skills.review]\nsource = 'cat'\n\
         [agent-frontmatter.pi.scout]\nallowed-subagents = ['maintainer']\n\
         [agent-additional-instructions]\nscout = 'Original scout instructions.'",
    );
    fs::write(
        f.source.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review changes\n---\nBody.\n",
    )
    .unwrap();
    let manifest = f.project.join("kendex.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, before.replace("['claude']", "['claude', 'pi']")).unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let pi = native_dir(&f.env, &f.scope, HarnessId::Pi, ItemKind::Agent)
        .unwrap()
        .join("scout.md");
    let claude = f.project.join(".claude/agents/scout.md");
    let before = fs::read_to_string(&pi).unwrap();
    assert!(before.contains("allowed-subagents: maintainer"));
    let offline = f.source.with_extension("offline");
    fs::rename(&f.source, &offline).unwrap();
    let saved = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        saved.replace("maintainer']", "generalist']").replace(
            "Original scout instructions.",
            "Updated scout instructions.",
        ),
    )
    .unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    assert_eq!(fs::read_to_string(&pi).unwrap(), before);
    assert!(
        fs::read_to_string(claude)
            .unwrap()
            .contains("Updated scout instructions.")
    );
    let saved = manifest::load_for_mutation(&manifest).unwrap().unwrap();
    assert_eq!(
        saved.agent_frontmatter["pi"]["scout"]
            .allowed_subagents
            .as_deref(),
        Some(["generalist".into()].as_slice())
    );

    fs::rename(&offline, &f.source).unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let text = fs::read_to_string(pi).unwrap();
    assert!(text.contains("allowed-subagents: maintainer"));
    assert!(text.contains("Updated scout instructions."));
}

#[test]
#[allow(clippy::unwrap_used)]
fn role_selectors_and_disabled_hooks_do_not_require_alias_proof() {
    let f = mixed_catalog_fixture(
        "[agents.runtime]\nsource = 'official'\n[agents.maintainer]\nsource = 'official'\n[skills.review]\nsource = 'cat'\n\
         [[custom-hooks]]\nevent = 'PreToolUse'\ncommand = './check'\nagents = 'engineer'\n\
         [[custom-hooks]]\nevent = 'PreToolUse'\ncommand = './other'\nagents = 'generalist'\nenabled = false",
    );
    fs::rename(&f.source, f.source.with_extension("offline")).unwrap();
    let report = audit(&f.env, &f.scope).unwrap();
    apply::execute(&f.env, &report.plan).unwrap();
    let agents = f.project.join(".claude/agents");
    assert_eq!(
        [
            agents.join("runtime.md").is_file(),
            agents.join("maintainer.md").is_file()
        ],
        [true, true]
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_fresh_add_reports_the_deferred_agent_until_its_supplier_returns() {
    let f = mixed_catalog_fixture(
        "[skills.review]\nsource = 'cat'\n[agent-frontmatter.claude.engineer]\ndeny-tools = ['Bash']",
    );
    let offline = f.source.with_extension("offline");
    fs::rename(&f.source, &offline).unwrap();
    let request = AddRequest {
        agents: vec!["official::engineer".into()],
        ..AddRequest::default()
    };
    let runtime = f.project.join(".claude/agents/runtime.md");
    let report = add(&f.env, &f.scope, &request).unwrap();
    assert_eq!(
        report.skipped_asked(),
        [(ItemKind::Agent, "runtime".to_owned())]
    );
    assert!(report.drift.iter().any(|row| row.name == "runtime"
        && row.state == DriftState::Conflict
        && row.remedy.is_none()));
    apply::execute(&f.env, &report.plan).unwrap();
    assert!(!runtime.exists());
    let manifest = manifest::load_for_mutation(&f.project.join("kendex.toml"))
        .unwrap()
        .unwrap();
    assert_eq!(manifest.agents["runtime"].source, "official");
    assert!(manifest.agent_frontmatter["claude"].contains_key("engineer"));

    fs::rename(&offline, &f.source).unwrap();
    let report = add(&f.env, &f.scope, &request).unwrap();
    assert!(report.skipped_asked().is_empty());
    apply::execute(&f.env, &report.plan).unwrap();
    assert!(
        fs::read_to_string(runtime)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("disallowedTools: "))
            .unwrap()
            .split(',')
            .any(|tool| tool.trim() == "Bash")
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_legacy_consumer_renders_with_skills_labels_templates_and_one_warning_per_name() {
    let f = official_fixture(include_str!("fixtures/agent_aliases.toml"));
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
    let f = official_fixture("schema = 8");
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
        let f = official_fixture(&format!("schema = 8\n{settings}"));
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
