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

use kendex_core::attest::{Document, Row, State};
use kendex_core::process::Hardened;

const DECLARATION: &str = "---\nname: github-repository-settings\ndescription: fixture review rules\nrepo-effects:\n  configured-by: bot-instructions\n  summary: \"Renders the fixture review file in this repository.\"\n  writes:\n    - \".github/copilot-instructions.md\"\n  installer: \"scripts/github-repository-settings setup-install\"\n  checker: \"scripts/github-repository-settings check\"\n---\nFixture.\n";

/// Writes the review file and says so on stdout, as the package's render does.
const RENDERS: &str = "#!/bin/sh\nmkdir -p .github\necho rules >.github/copilot-instructions.md\necho 'wrote .github/copilot-instructions.md'\n";

/// Refuses as the package does for a manifest with no `[bot-instructions]`.
const REFUSES: &str = "#!/bin/sh\necho 'bot-instructions: unconfigured=kendex.toml' >&2\necho 'no table' >&2\nexit 2\n";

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
    Command::new(env!("CARGO_BIN_EXE_kendex"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(test_util::fixture_env(home))
        .env("KENDEX_BACKGROUND_REFRESH", "off")
        .env("KENDEX_UI", "plain")
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .output()
        .expect("kendex binary runs")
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Merged,
    SplitCopy,
    SplitMixed,
    SplitAdopted,
}

#[allow(clippy::unwrap_used)]
fn installed_for_verification(home: &Path, trusted: &Path, layout: Layout) -> PathBuf {
    let project = home.join("dev/app");
    let placement = match layout {
        Layout::Merged | Layout::SplitCopy => String::new(),
        Layout::SplitMixed => {
            String::from("\n[skills.bot-instructions]\nsource = \"cat\"\nmethod = \"symlink\"\n")
        }
        Layout::SplitAdopted => String::from(
            "\n[skills.github-repository-settings]\nsource = \"in-place\"\nmethod = \"symlink\"\n\n[skills.bot-instructions]\nsource = \"in-place\"\nmethod = \"symlink\"\n",
        ),
    };
    write(
        &project.join("kendex.toml"),
        &format!(
            "schema = 8\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"copy\"\n\n[sources.cat]\npath = \"catalog\"\n\n[bot-instructions]\nschema = 1\n\n[bot-instructions.repo]\nname = \"fixture\"\nsummary = \"Trusted verification with installed doctrine.\"\n\n[bot-instructions.bots]\ncodex = true\ncopilot = true\n{placement}"
        ),
    );
    let catalog = project.join("catalog/skills");
    fs::create_dir_all(&catalog).unwrap();
    let successor = if layout == Layout::SplitAdopted {
        project.join(".agents/skills/github-repository-settings")
    } else {
        catalog.join("github-repository-settings")
    };
    let predecessor = if layout == Layout::SplitAdopted {
        project.join(".agents/skills/bot-instructions")
    } else {
        catalog.join("bot-instructions")
    };
    let doctrine = fs::read_to_string(trusted.join("SKILL.md")).unwrap();
    let routing = fs::read_to_string(trusted.join("schemas/renders.md")).unwrap();
    write(
        &project.join("AGENTS.md"),
        "# Fixture\n\n## Code Review Rules\n",
    );
    write(
        &predecessor.join("SKILL.md"),
        &doctrine
            .replace("name: github-repository-settings", "name: bot-instructions")
            .replace("dependencies:\n  required: [reviewer, review-gate]\n", ""),
    );
    write(&predecessor.join("schemas/renders.md"), &routing);
    if layout != Layout::Merged {
        write(
            &successor.join("SKILL.md"),
            &DECLARATION.replace(
                "repo-effects:",
                "dependencies:\n  required: [bot-instructions]\nrepo-effects:",
            ),
        );
    } else {
        write(
            &successor.join("SKILL.md"),
            &doctrine.replace("dependencies:\n  required: [reviewer, review-gate]\n", ""),
        );
        write(&successor.join("schemas/renders.md"), &routing);
        fs::create_dir_all(successor.join("scripts")).unwrap();
        fs::copy(
            trusted.join("scripts/bot-instructions"),
            successor.join("scripts/bot-instructions"),
        )
        .unwrap();
    }
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["config", "gc.auto", "0"]);
    git(&project, &["config", "maintenance.auto", "false"]);
    let add = [
        "add",
        "cat",
        "--skill",
        "github-repository-settings,bot-instructions",
        "--yes",
        "--leave",
    ];
    let applied = kendex(
        home,
        &project,
        match layout {
            Layout::Merged | Layout::SplitCopy => &add,
            Layout::SplitMixed => &[
                "add",
                "cat",
                "--skill",
                "github-repository-settings",
                "--yes",
                "--leave",
            ],
            Layout::SplitAdopted => &["apply", "--yes", "--leave"],
        },
    );
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    project
}

#[allow(clippy::unwrap_used)]
fn trusted_row(home: &Path, project: &Path, trusted: &Path) -> (Output, Row) {
    let verified = kendex(
        home,
        project,
        &[
            "verify",
            "--scope",
            "project",
            "--strict",
            "--json",
            "--bot-instructions-from",
            trusted.to_str().unwrap(),
        ],
    );
    let document: Document = serde_json::from_slice(&verified.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&verified.stderr)));
    let row = document
        .rows
        .into_iter()
        .find(|row| row.kind == "bot-instructions")
        .unwrap_or_else(|| panic!("trusted verification must report its row"));
    (verified, row)
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verify_uses_the_installed_doctrine_and_selected_mode() {
    let trusted = test_util::checkout_root().join("skills/github-repository-settings");
    for layout in [
        Layout::Merged,
        Layout::SplitCopy,
        Layout::SplitMixed,
        Layout::SplitAdopted,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let home = rooted(&tmp).join("home");
        let project = installed_for_verification(&home, &trusted, layout);
        let launch = if layout == Layout::SplitAdopted {
            ".agents/skills"
        } else {
            ".claude/skills"
        };
        let skills = project.join(launch);
        let successor = skills.join("github-repository-settings");
        let spec = if layout != Layout::Merged {
            skills.join("bot-instructions")
        } else {
            successor.clone()
        };
        write(
            &project.join("kendex.settings.toml"),
            "[env]\nGITHUB_STANDARD_BOT_REVIEW = \"off\"\n",
        );
        let package = |verb| {
            Command::new(trusted.join("scripts/bot-instructions"))
                .args([
                    verb,
                    "--repo",
                    project.to_str().unwrap(),
                    "--spec",
                    spec.to_str().unwrap(),
                    "--output",
                    "local",
                ])
                .current_dir(&project)
                .env_clear()
                .envs(test_util::fixture_env(&home))
                .env("PATH", std::env::var_os("PATH").unwrap())
                .output()
                .unwrap()
        };
        let adopted = package("adopt");
        let findings = String::from_utf8_lossy(&adopted.stderr);
        assert!(
            adopted.status.success()
                || (adopted.status.code() == Some(1) && findings.contains("agents-region:")),
            "{findings}"
        );
        for disabled in [false, true]
            .into_iter()
            .filter(|disabled| !disabled || layout != Layout::SplitAdopted)
        {
            if disabled {
                let disabled = kendex(
                    &home,
                    &project,
                    &["disable", "github-repository-settings", "--yes", "--leave"],
                );
                assert!(
                    disabled.status.success(),
                    "{}",
                    String::from_utf8_lossy(&disabled.stderr)
                );
                assert!(successor.join("SKILL.md.disabled").is_file());
            }
            let rendered = package("render");
            assert!(
                rendered.status.success(),
                "{}",
                String::from_utf8_lossy(&rendered.stderr)
            );
            assert!(!project.join(".github/copilot-instructions.md").exists());
            let pointer = format!(
                "{launch}/{}/SKILL.md{}#doctrine",
                spec.file_name().unwrap().to_str().unwrap(),
                if disabled && layout == Layout::Merged {
                    ".disabled"
                } else {
                    ""
                }
            );
            assert!(
                fs::read_to_string(project.join("AGENTS.md"))
                    .unwrap()
                    .contains(&pointer)
            );
            let (_, row) = trusted_row(&home, &project, &trusted);
            assert_eq!(
                row.state,
                State::Ok,
                "layout={layout:?}, disabled={disabled}: {:?}",
                row.detail
            );
            assert!(row.positions.is_empty());
        }
        if layout == Layout::Merged {
            fs::remove_file(successor.join("schemas/renders.md")).unwrap();
            let (_, row) = trusted_row(&home, &project, &trusted);
            assert_eq!(row.state, State::Failed);
            assert!(row.positions.is_empty());
        }
        if layout == Layout::SplitMixed {
            assert!(spec.is_symlink());
            fs::remove_file(&spec).unwrap();
            std::os::unix::fs::symlink(&successor, &spec).unwrap();
            let (_, row) = trusted_row(&home, &project, &trusted);
            assert_eq!(row.state, State::Failed);
            assert!(row.positions.is_empty());
            assert!(
                row.detail
                    .unwrap()
                    .contains(".claude/skills/bot-instructions")
            );
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verify_reports_an_unset_mode_as_uncompared() {
    let trusted = test_util::checkout_root().join("skills/github-repository-settings");
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp).join("home");
    let project = installed_for_verification(&home, &trusted, Layout::Merged);
    for disabled in [false, true] {
        if disabled {
            let changed = kendex(
                &home,
                &project,
                &["disable", "github-repository-settings", "--yes", "--leave"],
            );
            assert!(
                changed.status.success(),
                "{}",
                String::from_utf8_lossy(&changed.stderr)
            );
        }
        let (verified, row) = trusted_row(&home, &project, &trusted);
        assert!(
            verified.status.success(),
            "disabled={disabled}: {}",
            String::from_utf8_lossy(&verified.stderr)
        );
        assert_eq!(row.state, State::Notice);
        assert!(row.positions.is_empty());
    }
}

#[allow(clippy::unwrap_used)]
fn armed(project: &Path) -> bool {
    let repo = kendex_core::guard::Repo::at(project).unwrap();
    kendex_core::repo_effects::armed::recorded(
        kendex_core::repo_effects::armed::record_dir(&repo, false),
        "github-repository-settings",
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

#[test]
#[allow(clippy::unwrap_used)]
fn the_render_runs_where_nobody_set_the_package_up_and_records_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp).join("home");
    let project = installed(&home, RENDERS);
    assert!(
        !project
            .join(".agents/skills/github-repository-settings")
            .exists(),
        "the fixture meant a copy in the harness directory"
    );

    let ran = kendex(&home, &project, &["bot-instructions-render"]);
    assert_eq!(ran.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&ran.stdout)
            .lines()
            .any(|line| line == "wrote .github/copilot-instructions.md")
    );
    assert!(project.join(".github/copilot-instructions.md").exists());
    assert!(!armed(&project), "the run wrote a setup record");
}

#[test]
#[allow(clippy::unwrap_used)]
fn the_package_refusal_comes_back_with_its_status() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp).join("home");
    let project = installed(&home, REFUSES);

    let ran = kendex(&home, &project, &["bot-instructions-render"]);
    assert_eq!(ran.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&ran.stderr)
            .lines()
            .any(|line| line == "bot-instructions: unconfigured=kendex.toml"),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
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
