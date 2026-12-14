//! `kendex bot-instructions-render`, the verb a consumer refresh calls: the
//! installed package's render, run once with no setup record, its streams and
//! exit status relayed as the package wrote them.
#![cfg(unix)]

use crate::test_util;
use test_util::rooted;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kendex_core::process::Hardened;

const DECLARATION: &str = "---\nname: github-repository-settings\ndescription: fixture review rules\nrepo-effects:\n  configured-by: bot-instructions\n  summary: \"Renders the fixture review file in this repository.\"\n  writes:\n    - \".github/copilot-instructions.md\"\n  installer: \"scripts/github-repository-settings setup-install\"\n  checker: \"scripts/github-repository-settings check\"\n---\nFixture.\n";

/// Writes the review file and says so on stdout, as the package's render does.
const RENDERS: &str = "#!/bin/sh\nmkdir -p .github\necho rules >.github/copilot-instructions.md\necho 'wrote .github/copilot-instructions.md'\n";

#[allow(clippy::unwrap_used)]
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[allow(clippy::unwrap_used)]
fn git(dir: &Path, args: &[&str]) {
    let out = Hardened::git(args, Some(dir)).run().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[allow(clippy::expect_used)]
fn kendex(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    kendex_command(home, cwd, args)
        .output()
        .expect("kendex binary runs")
}

fn kendex_command(home: &Path, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kendex"));
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(test_util::fixture_env(home))
        .env("KENDEX_BACKGROUND_REFRESH", "off")
        .env("KENDEX_UI", "plain")
        .env("PATH", std::env::var("PATH").unwrap_or_default());
    command
}

/// A repository that installs the fixture package from a catalog inside it,
/// for the claude harness, so the copy sits in a harness directory. Nobody
/// set it up: the install runs with no terminal and no consent flag.
#[allow(clippy::unwrap_used)]
fn installed(home: &Path, launcher: &str) -> PathBuf {
    let project = home.join("dev/app");
    write(
        &project.join("kendex.toml"),
        "schema = 8\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"copy\"\n\n[sources.cat]\npath = \"catalog\"\n\n[skills.github-repository-settings]\nsource = \"cat\"\n",
    );
    let package = project.join("catalog/skills/github-repository-settings");
    write(&package.join("SKILL.md"), DECLARATION);
    let script = package.join("scripts/github-repository-settings");
    write(&script, launcher);
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["config", "gc.auto", "0"]);
    git(&project, &["config", "maintenance.auto", "false"]);
    let applied = kendex(home, &project, &["apply", "--yes", "--leave"]);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    fs::remove_file(project.join(".github/copilot-instructions.md")).ok();
    project
}

#[allow(clippy::unwrap_used)]
fn armed(project: &Path) -> bool {
    recorded(project, "github-repository-settings")
}

#[allow(clippy::unwrap_used)]
fn recorded(project: &Path, name: &str) -> bool {
    let repo = kendex_core::guard::Repo::at(project).unwrap();
    kendex_core::repo_effects::armed::recorded(
        kendex_core::repo_effects::armed::record_dir(&repo, false),
        name,
    )
    .unwrap()
}

/// The skip instruction is part of add's setup contract (KEN-5246).
#[test]
#[allow(clippy::unwrap_used)]
fn add_reports_only_repository_setup_that_is_still_needed() {
    for allowed in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = home.join("dev/app");
        write(
            &project.join("kendex.toml"),
            "schema = 8\n[install]\nharnesses = [\"claude\"]\nmethod = \"copy\"\n[sources.cat]\npath = \"catalog\"\n",
        );
        let package = project.join("catalog/skills/github-repository-settings");
        write(&package.join("SKILL.md"), DECLARATION);
        let script = package.join("scripts/github-repository-settings");
        write(&script, RENDERS);
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        git(&project, &["init", "-q", "-b", "main"]);
        let mut args = vec![
            "add",
            "cat",
            "--skill",
            "github-repository-settings",
            "--yes",
            "--leave",
        ];
        if allowed {
            args.push("--allow-repo-effects");
        }
        let ran = kendex(&home, &project, &args);
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{said}");
        assert_eq!(
            said.contains("github-repository-settings: render skipped"),
            !allowed,
            "{said}"
        );
        assert_eq!(armed(&project), allowed);
        assert_eq!(
            project.join(".github/copilot-instructions.md").exists(),
            allowed
        );
    }
}

#[allow(clippy::unwrap_used)]
fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}

const SUCCESSOR: &str = "github-repository-settings";
const PREDECESSOR: &str = "bot-instructions";
const INSTALLED_DOCTRINE: &str = "Raise a defect only in the reviewed lines";

fn successor_package() -> PathBuf {
    test_util::checkout_root().join("skills/github-repository-settings")
}

#[derive(Clone, Copy)]
enum Predecessor {
    Absent,
    Declared,
    NoEffects,
}

/// Use the old declaration and doctrine, not a second renderer.
#[allow(clippy::unwrap_used)]
fn install_standalone_fixture(package: &Path, mode: &str, predecessor: Predecessor) {
    let spec = test_util::checkout_root().join("tools/tests/fixtures/review-predecessor");
    let successor = successor_package();
    let scripts = successor.join("scripts");
    let mut skill = fs::read_to_string(spec.join("SKILL.md")).unwrap();
    if mode.is_empty() {
        let changed = skill.replacen(
            "### scope\n",
            &format!("### scope\n\n{INSTALLED_DOCTRINE}.\n"),
            1,
        );
        assert_ne!(changed, skill);
        skill = changed;
    }
    if matches!(predecessor, Predecessor::NoEffects) {
        let (before, effects) = skill.split_once("\nrepo-effects:\n").unwrap();
        let (_, body) = effects.split_once("\n---\n").unwrap();
        skill = format!("{before}\n---\n{body}");
    }
    write(&package.join("SKILL.md"), &skill);
    copy_tree(&spec.join("schemas"), &package.join("schemas"));
    fs::copy(
        successor.join("schemas/repo-toml.md"),
        package.join("schemas/repo-toml.md"),
    )
    .unwrap();
    copy_tree(&scripts.join("lib"), &package.join("scripts/lib"));
    fs::copy(
        scripts.join("bot-instructions"),
        package.join("scripts/bot-instructions"),
    )
    .unwrap();
}

#[allow(clippy::unwrap_used)]
fn project_with_renderers(
    home: &Path,
    mode: &str,
    direct: bool,
    predecessor: Predecessor,
    harnesses: &[&str],
) -> PathBuf {
    let project = home.join("dev/app");
    let catalog = project.join("catalog/skills");
    let successor = successor_package();
    let installed_source = catalog.join(SUCCESSOR);
    for directory in ["scripts", "schemas"] {
        copy_tree(
            &successor.join(directory),
            &installed_source.join(directory),
        );
    }
    fs::copy(
        successor.join("SKILL.md"),
        installed_source.join("SKILL.md"),
    )
    .unwrap();
    let legacy_skill = if matches!(predecessor, Predecessor::Absent) {
        ""
    } else {
        install_standalone_fixture(&catalog.join(PREDECESSOR), mode, predecessor);
        "\n[skills.bot-instructions]\nsource = \"cat\"\n"
    };
    for name in ["reviewer", "review-gate", "consumer"] {
        let requires = if name == "consumer" {
            "dependencies:\n  required: [github-repository-settings]\n"
        } else {
            ""
        };
        write(
            &catalog.join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: fixture\n{requires}---\nFixture.\n"),
        );
    }
    let selected = if direct { SUCCESSOR } else { "consumer" };
    write(
        &project.join("kendex.toml"),
        &format!(
            "schema = 8\n[install]\nharnesses = {harnesses:?}\nmethod = \"copy\"\n\
         [sources.cat]\npath = \"catalog\"\n{legacy_skill}\
         [skills.{selected}]\nsource = \"cat\"\n[bot-instructions]\nschema = 1\n\
         [bot-instructions.repo]\nname = \"Fixture\"\nsummary = \"Review file fixture.\"\n\
         [bot-instructions.bots]\ncodex = true\ncopilot = true\n",
        ),
    );
    write(
        &project.join("kendex.settings.toml"),
        &format!("[env]\nGITHUB_STANDARD_BOT_REVIEW = \"{mode}\"\n"),
    );
    write(
        &project.join("AGENTS.md"),
        "# Fixture\n\n## Code Review Rules\n\n## Project Notes\n\nKeep these notes.\n",
    );
    git(&project, &["init", "-q", "-b", "main"]);
    let applied = kendex(&home, &project, &["apply", "--yes", "--leave"]);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    project
}

#[allow(clippy::unwrap_used)]
fn render_library(project: &Path, package: &str, verb: &str, mode: &str) -> Output {
    let program = project
        .join(".claude/skills")
        .join(package)
        .join("scripts/bot-instructions");
    Hardened::package_script(
        &program,
        vec![verb.into(), "--output".into(), mode.into()],
        project,
        kendex_core::process::ScriptEnvironment::Installed,
    )
    .unwrap()
    .run()
    .unwrap()
}

#[test]
#[allow(clippy::unwrap_used)]
fn one_run_renders_the_selected_packages_bytes_without_arming_either() {
    use Predecessor::{Absent, Declared};
    for (mode, direct, predecessor, owner, output) in [
        ("on", true, Absent, SUCCESSOR, "full"),
        ("off", true, Absent, SUCCESSOR, "local"),
        ("on", false, Absent, SUCCESSOR, "full"),
        ("off", true, Declared, SUCCESSOR, "local"),
        ("", true, Declared, PREDECESSOR, "full"),
        ("off", false, Declared, PREDECESSOR, "full"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = project_with_renderers(&home, mode, direct, predecessor, &["claude"]);
        let install = project.join(".claude/skills");
        assert!(install.join(SUCCESSOR).join("SKILL.md").is_file());
        assert_eq!(
            install.join(PREDECESSOR).join("SKILL.md").is_file(),
            matches!(predecessor, Declared)
        );
        for name in [SUCCESSOR, PREDECESSOR] {
            assert!(!recorded(&project, name));
        }
        let adopted = render_library(&project, owner, "adopt", output);
        assert!(
            adopted.status.success(),
            "{}",
            String::from_utf8_lossy(&adopted.stderr)
        );
        git(&project, &["add", "-A"]);
        let before = fs::read(project.join("AGENTS.md")).unwrap();

        let ran = kendex(&home, &project, &["bot-instructions-render"]);

        assert_eq!(
            ran.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        assert_ne!(fs::read(project.join("AGENTS.md")).unwrap(), before);
        let checked = render_library(&project, owner, "check", output);
        assert!(
            checked.status.success(),
            "{}",
            String::from_utf8_lossy(&checked.stderr)
        );
        assert_eq!(
            project.join(".github/copilot-instructions.md").exists(),
            output == "full"
        );

        git(&project, &["add", "-A"]);
        git(
            &project,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "rendered",
            ],
        );
        let trusted = successor_package();
        let trusted = trusted.to_str().unwrap();
        let mut args = vec![
            "verify",
            "--scope",
            "project",
            "--json",
            "--github-repository-settings-from",
            trusted,
        ];
        if matches!(predecessor, Declared) {
            args.extend(["--bot-instructions-from", trusted]);
        }
        if mode.is_empty() {
            args.push(SUCCESSOR);
        }
        let verified = kendex(&home, &project, &args);
        assert!(
            verified.status.success(),
            "{}",
            String::from_utf8_lossy(&verified.stderr)
        );
        let document: kendex_core::attest::Document =
            serde_json::from_slice(&verified.stdout).unwrap();
        let proof = document
            .rows
            .iter()
            .find(|row| row.kind == owner && row.name == owner)
            .unwrap();
        assert_eq!(proof.state, kendex_core::attest::State::Ok);
        if mode.is_empty() {
            let path = ".github/instructions/code-review.md";
            assert!(
                fs::read_to_string(project.join(path))
                    .unwrap()
                    .contains(INSTALLED_DOCTRINE)
            );
            assert!(proof.positions.iter().any(|position| {
                position.path == path && position.owns == kendex_core::engine::Owns::File
            }));
        }
        assert_eq!(
            proof.positions.iter().any(|position| {
                position.path == ".github/copilot-instructions.md"
                    && position.owns == kendex_core::engine::Owns::File
            }),
            output == "full"
        );
        assert!(
            proof
                .positions
                .iter()
                .all(|position| position.path != "AGENTS.md")
        );
        assert!(!recorded(&project, SUCCESSOR));
        assert!(!recorded(&project, PREDECESSOR));
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn removal_uses_the_planned_predecessor_install_and_protects_local_pointers() {
    for (mode, output, remove_both, harnesses) in [
        ("on", "full", false, &["claude"][..]),
        ("on", "full", true, &["claude"][..]),
        ("off", "local", false, &["claude", "codex"][..]),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = project_with_renderers(&home, mode, true, Predecessor::NoEffects, harnesses);
        let adopted = render_library(&project, SUCCESSOR, "adopt", output);
        assert!(
            adopted.status.success(),
            "{}",
            String::from_utf8_lossy(&adopted.stderr)
        );
        let rendered = if output == "local" {
            // Undo loads the declaration from the canonical .agents copy.
            // Render the pointer from the independent Claude copy instead.
            assert_ne!(
                project
                    .join(".agents/skills")
                    .join(SUCCESSOR)
                    .canonicalize()
                    .unwrap(),
                project
                    .join(".claude/skills")
                    .join(SUCCESSOR)
                    .canonicalize()
                    .unwrap()
            );
            render_library(&project, SUCCESSOR, "render", output)
        } else {
            kendex(&home, &project, &["bot-instructions-render"])
        };
        assert!(
            rendered.status.success(),
            "{}",
            String::from_utf8_lossy(&rendered.stderr)
        );
        let agents = project.join("AGENTS.md");
        let before = fs::read(&agents).unwrap();
        let copilot = project.join(".github/copilot-instructions.md");
        let doctrine = project.join(".github/instructions/code-review.md");
        let full_files = if output == "full" {
            Some([fs::read(&copilot).unwrap(), fs::read(&doctrine).unwrap()])
        } else {
            None
        };
        let mut args = vec!["remove", "--kind", "skill", "--leave", "--sweep", SUCCESSOR];
        if remove_both {
            args.push(PREDECESSOR);
        }

        let removed = kendex_command(&home, &project, &args)
            .env("KENDEX_BOT_INSTRUCTIONS_INSTALLED", "off")
            .env("KENDEX_BOT_INSTRUCTIONS_RECOVERY", "on")
            .env("KENDEX_BOT_INSTRUCTIONS_REMOVED_PATHS", "[]")
            .output()
            .unwrap();

        let skills = project.join(".claude/skills");
        let diagnostics = String::from_utf8_lossy(&removed.stderr);
        assert_eq!(removed.status.success(), output == "full", "{diagnostics}");
        assert_eq!(skills.join(PREDECESSOR).is_dir(), !remove_both);
        assert_eq!(skills.join(SUCCESSOR).is_dir(), output == "local");
        if remove_both {
            assert!(!copilot.exists());
            assert!(!doctrine.exists());
            let text = fs::read_to_string(&agents).unwrap();
            let region = text
                .strip_prefix("# Fixture\n\n## Code Review Rules\n")
                .unwrap()
                .strip_suffix("## Project Notes\n\nKeep these notes.\n")
                .unwrap();
            assert!(region.trim().is_empty());
        } else {
            assert_eq!(fs::read(&agents).unwrap(), before);
            if let Some([copilot_before, doctrine_before]) = full_files {
                assert_eq!(fs::read(&copilot).unwrap(), copilot_before);
                assert_eq!(fs::read(&doctrine).unwrap(), doctrine_before);
            } else {
                assert!(diagnostics.contains("github-repository-settings: core-retire-failed="));
                let other_skills = project.join(".agents/skills");
                assert!(other_skills.join(SUCCESSOR).is_dir());
                assert!(
                    fs::read_to_string(&agents)
                        .unwrap()
                        .contains(&format!(".claude/skills/{SUCCESSOR}/SKILL.md#doctrine"))
                );

                let redirected = render_library(&project, PREDECESSOR, "render", output);
                assert!(
                    redirected.status.success(),
                    "{}",
                    String::from_utf8_lossy(&redirected.stderr)
                );
                let pointer = fs::read(&agents).unwrap();
                assert!(
                    fs::read_to_string(&agents)
                        .unwrap()
                        .contains(&format!(".claude/skills/{PREDECESSOR}/SKILL.md#doctrine"))
                );

                let retried = kendex(&home, &project, &args);
                assert!(
                    retried.status.success(),
                    "{}",
                    String::from_utf8_lossy(&retried.stderr)
                );
                for directory in [skills, other_skills] {
                    assert!(directory.join(PREDECESSOR).is_dir());
                    assert!(!directory.join(SUCCESSOR).exists());
                }
                assert_eq!(fs::read(&agents).unwrap(), pointer);
            }
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn one_run_relays_an_unconfigured_success_and_an_unset_mode_refusal() {
    for (configured, mode, status) in [(false, "on", 0), (true, "", 2)] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = project_with_renderers(&home, mode, true, Predecessor::Absent, &["claude"]);
        if !configured {
            let manifest = project.join("kendex.toml");
            let text = fs::read_to_string(&manifest).unwrap();
            let (without_review, _) = text.split_once("\n[bot-instructions]\n").unwrap();
            write(&manifest, without_review);
        }
        git(&project, &["add", "-A"]);
        let index = project.join(".git/index");
        let index_before = fs::read(&index).unwrap();
        let agents = project.join("AGENTS.md");
        let agents_before = fs::read(&agents).unwrap();

        let ran = kendex(&home, &project, &["bot-instructions-render"]);
        let stdout = String::from_utf8_lossy(&ran.stdout);
        let stderr = String::from_utf8_lossy(&ran.stderr);
        assert_eq!(ran.status.code(), Some(status), "{stdout}\n{stderr}");
        if configured {
            assert_eq!(
                stderr.lines().next(),
                Some("bot-instructions: setting=GITHUB_STANDARD_BOT_REVIEW")
            );
        } else {
            let lines = stdout.lines().collect::<Vec<_>>();
            assert!(
                lines.starts_with(&[
                    "github-repository-settings: unconfigured=kendex.toml",
                    "github-repository-settings: renders=none",
                ]),
                "{stdout}"
            );
            // Released consumer refresh jobs scan for the old keyed record.
            assert!(lines[2..].windows(2).any(|pair| pair
                == [
                    "bot-instructions: unconfigured=kendex.toml",
                    "bot-instructions: renders=none",
                ]));
        }
        assert_eq!(fs::read(&agents).unwrap(), agents_before);
        assert_eq!(fs::read(&index).unwrap(), index_before);
        assert!(!project.join(".github/copilot-instructions.md").exists());
        assert!(!project.join(".github/instructions/code-review.md").exists());
        assert!(!armed(&project));
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_project_without_the_package_says_it_is_absent() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp).join("home");
    let project = home.join("dev/app");
    write(
        &project.join("kendex.toml"),
        "schema = 8\n\n[install]\nharnesses = [\"claude\"]\n",
    );
    fs::create_dir_all(project.join(".claude")).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);

    let ran = kendex(&home, &project, &["bot-instructions-render"]);
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim_end(),
        "bot-instructions-render=absent"
    );
}

/// A prior manifest edit stays out of the refresh commit. Only the
/// candidate manifest decides whether the unarmed package holds that commit.
#[test]
#[allow(clippy::unwrap_used)]
fn refresh_commits_package_changes_only_when_the_candidate_is_unconfigured() {
    for (committed_table, working_table, expected_code) in
        [(false, false, 0), (true, false, 1), (false, true, 0)]
    {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = installed(&home, "#!/bin/sh\ntouch package-code-ran\nexit 1\n");
        let source = project.join("catalog/skills/github-repository-settings/SKILL.md");
        let declared = fs::read_to_string(&source).unwrap();
        let manifest = project.join("kendex.toml");
        let original = fs::read_to_string(&manifest).unwrap();
        let configured = format!("{original}\n[bot-instructions]\n");
        if committed_table {
            write(&manifest, &configured);
        }
        for args in [
            &["config", "user.name", "t"][..],
            &["config", "user.email", "t@t"],
            &["config", "commit.gpgsign", "false"],
            &["add", "-A"],
            &["commit", "-qm", "installed"],
        ] {
            git(&project, args);
        }
        write(
            &manifest,
            if working_table {
                &configured
            } else {
                &original
            },
        );
        let updated = format!("{declared}\nUpdated package documentation.\n");
        write(&source, &updated);

        let ran = kendex(&home, &project, &["refresh", "--yes", "--commit"]);

        assert_eq!(
            ran.status.code(),
            Some(expected_code),
            "committed={committed_table}, working={working_table}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let committed = Hardened::git(
            &[
                "show",
                "HEAD:.claude/skills/github-repository-settings/SKILL.md",
            ],
            Some(&project),
        )
        .run()
        .unwrap();
        assert!(committed.status.success());
        let expected = if committed_table { &declared } else { &updated };
        assert_eq!(committed.stdout, expected.as_bytes());
        let head_manifest = Hardened::git(&["show", "HEAD:kendex.toml"], Some(&project))
            .run()
            .unwrap();
        assert!(head_manifest.status.success());
        assert_eq!(
            String::from_utf8(head_manifest.stdout)
                .unwrap()
                .contains("[bot-instructions]"),
            committed_table
        );
        assert_eq!(
            fs::read_to_string(&manifest).unwrap(),
            if working_table { configured } else { original }
        );
        assert!(!armed(&project));
        assert!(!project.join("package-code-ran").exists());
    }
}

/// An armed render that fails after a refresh's write landed leaves that
/// write owed its offer, made over everything the write changed: the
/// commit carries the copy and the record, and the `.gitignore` the write
/// changed beside them, with the failure the run exits on.
#[test]
#[allow(clippy::unwrap_used)]
fn a_render_that_fails_after_the_refresh_wrote_still_commits_the_write() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp).join("home");
    let project = installed(
        &home,
        "#!/bin/sh\nif [ \"$1\" = check ]; then\n  exit 0\nfi\necho 'fixture-render: broke' >&2\nexit 1\n",
    );
    // A file the write changes beside its renders, which only the reading
    // the write took can give to the commit.
    fs::remove_file(project.join(".gitignore")).unwrap();
    for args in [
        &["config", "user.name", "t"][..],
        &["config", "user.email", "t@t"],
        &["config", "commit.gpgsign", "false"],
        &["add", "-A"],
        &["commit", "-qm", "installed"],
    ] {
        git(&project, args);
    }
    let repo = kendex_core::guard::Repo::at(&project).unwrap();
    kendex_core::repo_effects::armed::arm(
        kendex_core::repo_effects::armed::record_dir(&repo, false),
        "github-repository-settings",
    )
    .unwrap();
    let source = project.join("catalog/skills/github-repository-settings/SKILL.md");
    let updated = format!("{DECLARATION}\nUpdated package documentation.\n");
    write(&source, &updated);
    git(&project, &["add", "catalog"]);
    git(&project, &["commit", "-qm", "update the package"]);

    let ran = kendex(&home, &project, &["refresh", "--yes", "--commit"]);

    let said = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(1), "{said}");
    assert!(said.contains("fixture-render: broke"), "{said}");
    let files = Hardened::git(
        &["show", "--name-only", "--format=", "HEAD"],
        Some(&project),
    )
    .run()
    .unwrap();
    let files = String::from_utf8(files.stdout).unwrap();
    for path in [
        ".claude/skills/github-repository-settings/SKILL.md",
        ".kendex-lock.json",
        ".gitignore",
    ] {
        assert!(
            files.lines().any(|line| line == path),
            "{path}: {files}\n{said}"
        );
    }
}

/// A subscription edit is on disk once its write lands, so a render that
/// fails after it is said beside the edit, never in its place: the run
/// names what it changed, then the failure it exits on. Unsubscribing
/// with `--keep-packages` lands its first transaction before the re-sync
/// whose render fails.
#[test]
#[allow(clippy::unwrap_used)]
fn a_render_that_fails_after_a_subscription_edit_keeps_the_edit_said() {
    const BREAKS: &str = "#!/bin/sh\nif [ \"$1\" = check ]; then\n  exit 0\nfi\necho 'fixture-render: broke' >&2\nexit 1\n";
    let cases: [(&[&str], &str, &str); 4] = [
        (
            &["source", "add", "other", "other"],
            "added marketplace 'other'",
            "[sources.other]",
        ),
        (
            &["source", "disable", "cat"],
            "marketplace 'cat' switched off",
            "enabled = false",
        ),
        (
            &["marketplace", "subscribe", "other", "--name", "more"],
            "subscribed to 'more' (other)",
            "[sources.more]",
        ),
        (
            &["marketplace", "unsubscribe", "cat", "--keep-packages"],
            "unsubscribed from 'cat', 1 kept",
            "[skills.github-repository-settings]\nsource = \"local\"",
        ),
    ];
    let mut missed = Vec::new();
    for (args, landed, manifest) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = installed(&home, BREAKS);
        write(
            &project.join("other/skills/note/SKILL.md"),
            "---\nname: note\ndescription: another catalog's skill\n---\nNote.\n",
        );
        let repo = kendex_core::guard::Repo::at(&project).unwrap();
        kendex_core::repo_effects::armed::arm(
            kendex_core::repo_effects::armed::record_dir(&repo, false),
            "github-repository-settings",
        )
        .unwrap();

        let ran = kendex(&home, &project, args);

        let said = String::from_utf8_lossy(&ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{args:?}: {said}");
        assert!(
            fs::read_to_string(project.join("kendex.toml"))
                .unwrap()
                .contains(manifest),
            "{args:?} did not write its edit: {said}"
        );
        let edit = said.lines().position(|line| line.ends_with(landed));
        let failure = said
            .lines()
            .position(|line| line.contains("fixture-render: broke"));
        if !matches!((edit, failure), (Some(edit), Some(failure)) if edit < failure) {
            missed.push(format!(
                "{args:?} did not say {landed:?} before the failure: {said}"
            ));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}
