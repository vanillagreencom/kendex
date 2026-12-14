//! The installed github-repository-settings package driven through kendex's own
//! render and removal routes. Every case here runs the package's shell
//! script, which kendex launches through `sh`.
#![cfg(unix)]

use crate::test_util;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::test_util::rooted;
use kendex_core::apply::Plan;
use kendex_core::bot_instructions;
use kendex_core::commit_offer::{self, Before, Staleness};
use kendex_core::engine::GeneratedPaths;
use kendex_core::env::{Env, FakeOs};
use kendex_core::lock::{EmittedArtifact, Lock, LockEntry, Reason};
use kendex_core::manifest::Method;
use kendex_core::model::{HarnessId, ItemKind, Scope};
use kendex_core::process::Hardened;

const PACKAGE: &str = "github-repository-settings";
const CODEX_PACKAGE: &str = ".agents/skills/github-repository-settings";
const CLAUDE_PACKAGE: &str = ".claude/skills/github-repository-settings";
const STANDALONE_PACKAGE: &str = ".agents/skills/bot-instructions";

mod owner_selection;
mod owner_transfer;

struct Fixture {
    _tmp: tempfile::TempDir,
    env: Env,
    root: PathBuf,
    scope: Scope,
}

#[allow(clippy::unwrap_used)]
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            copy_tree(&source, &destination);
        } else {
            fs::copy(&source, &destination).unwrap();
        }
    }
}

fn successor_package() -> PathBuf {
    test_util::checkout_root().join("skills/github-repository-settings")
}

/// Keep the old install's spec and declaration, but use the successor's
/// inner launcher, which speaks the standalone protocol.
#[allow(clippy::unwrap_used)]
fn install_standalone_fixture(package: &Path) {
    let spec = test_util::checkout_root().join("tools/tests/fixtures/review-predecessor");
    let successor = successor_package();
    let scripts = successor.join("scripts");
    copy_tree(&scripts.join("lib"), &package.join("scripts/lib"));
    fs::copy(
        scripts.join("bot-instructions"),
        package.join("scripts/bot-instructions"),
    )
    .unwrap();
    fs::copy(spec.join("SKILL.md"), package.join("SKILL.md")).unwrap();
    copy_tree(&spec.join("schemas"), &package.join("schemas"));
    fs::copy(
        successor.join("schemas/repo-toml.md"),
        package.join("schemas/repo-toml.md"),
    )
    .unwrap();
}

#[allow(clippy::unwrap_used)]
fn git(root: &Path, args: &[&str]) {
    let output = Hardened::git(args, Some(root)).run().unwrap();
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture(manifest: &str) -> Fixture {
    fixture_with_arming(manifest, true)
}

#[allow(clippy::unwrap_used)]
fn fixture_with_arming(manifest: &str, armed: bool) -> Fixture {
    fixture_at(manifest, armed, HarnessId::Codex, CODEX_PACKAGE)
}

#[allow(clippy::unwrap_used)]
fn fixture_at(manifest: &str, armed: bool, harness: HarnessId, package_rel: &str) -> Fixture {
    let fixture = blank_fixture(manifest);
    let Fixture { root, env, .. } = &fixture;
    let package = root.join(package_rel);
    let name = if package_rel == STANDALONE_PACKAGE {
        "bot-instructions"
    } else {
        PACKAGE
    };
    if name == PACKAGE {
        copy_tree(&successor_package(), &package);
        fs::write(
            root.join("kendex.settings.toml"),
            "[env]\nGITHUB_STANDARD_BOT_REVIEW = \"on\"\n",
        )
        .unwrap();
    } else {
        install_standalone_fixture(&package);
    }
    git(root, &["add", "-A"]);
    record_named_install(env, root, harness, name, package);
    if armed {
        let repo = kendex_core::guard::Repo::at(root).unwrap();
        kendex_core::repo_effects::armed::arm(
            kendex_core::repo_effects::armed::record_dir(&repo, false),
            name,
        )
        .unwrap();
    }
    fixture
}

#[allow(clippy::unwrap_used)]
fn blank_fixture(manifest: &str) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = rooted(&tmp);
    let root = base.join("consumer");
    let env = Env::fake(base.join("home"), FakeOs::Linux);
    fs::create_dir(&root).unwrap();
    fs::write(root.join("kendex.toml"), manifest).unwrap();
    git(&root, &["init", "--quiet"]);
    git(&root, &["config", "gc.auto", "0"]);
    git(&root, &["config", "maintenance.auto", "false"]);
    git(&root, &["add", "-A"]);
    Fixture {
        scope: Scope::Project { root: root.clone() },
        env,
        root,
        _tmp: tmp,
    }
}

/// The install record naming `package` as this project's copy of the
/// package, the record `installed_declaration` reads.
#[allow(clippy::unwrap_used)]
fn record_install(env: &Env, root: &Path, harness: HarnessId, package: PathBuf) {
    record_named_install(env, root, harness, PACKAGE, package);
}

fn record_named_install(env: &Env, root: &Path, harness: HarnessId, name: &str, package: PathBuf) {
    record_install_for(env, root, harness, name, package, Reason::Requested);
}

/// The reason another installed skill requires `name`, the one a
/// dependency-only arrival records.
fn required_by(harness: HarnessId) -> Reason {
    Reason::RequiredBy {
        by: kendex_core::lock::InstallRef {
            source: "local".to_owned(),
            kind: ItemKind::Skill,
            name: "requirer".to_owned(),
            harness,
        },
    }
}

#[allow(clippy::unwrap_used)]
fn record_install_for(
    env: &Env,
    root: &Path,
    harness: HarnessId,
    name: &str,
    package: PathBuf,
    reason: Reason,
) {
    let path = kendex_core::lock::lock_path(
        env,
        &Scope::Project {
            root: root.to_owned(),
        },
    );
    let mut lock = kendex_core::lock::load(&path).unwrap();
    lock.entries.insert(
        kendex_core::lock::entry_key(ItemKind::Skill, name, harness),
        LockEntry {
            requirer_provenance: None,
            name: name.to_owned(),
            kind: ItemKind::Skill,
            harness,
            source: "local".to_owned(),
            source_repo: "local".to_owned(),
            machine: Some(kendex_core::lock::MachineRecord {
                method: Method::Copy,
                installed_at: "2026-09-20T00:00:00Z".to_owned(),
            }),
            source_hash: "fixture".to_owned(),
            source_commit: None,
            selector: None,
            rendered_hash: Some("fixture".to_owned()),
            enabled: true,
            upstream_skills: None,
            emitted: Some(EmittedArtifact {
                kind: ItemKind::Skill,
                name: name.to_owned(),
                paths: vec![package],
            }),
            registration: None,
            output_style: None,
            reasons: BTreeSet::from([reason]),
        },
    );
    kendex_core::lock::save(
        &kendex_core::lock::lock_path(
            env,
            &Scope::Project {
                root: root.to_owned(),
            },
        ),
        &lock,
    )
    .unwrap();
}

fn enabled_fixture() -> Fixture {
    enabled_fixture_with_arming(true)
}

#[allow(clippy::unwrap_used)]
fn enabled_fixture_with_arming(armed: bool) -> Fixture {
    enabled_fixture_at(armed, HarnessId::Codex, CODEX_PACKAGE)
}

#[allow(clippy::unwrap_used)]
fn enabled_fixture_at(armed: bool, harness: HarnessId, package_rel: &str) -> Fixture {
    let canonical = include_str!(
        "../../../skills/github-repository-settings/tests/fixtures/review-manifest.toml"
    );
    let fixture = fixture_at(canonical, armed, harness, package_rel);
    for directory in [
        ".bot-instructions",
        ".agents/skills/dev",
        ".claude/agents",
        "src/tests",
        "docs/generated",
    ] {
        fs::create_dir_all(fixture.root.join(directory)).unwrap();
    }
    fs::write(
        fixture
            .root
            .join(".bot-instructions/coderabbit-schema.json"),
        include_bytes!("fixtures/review-coderabbit-schema.json"),
    )
    .unwrap();
    for (path, text) in [
        (".agents/skills/dev/SKILL.md", "x\n"),
        (".claude/agents/a.md", "x\n"),
        (".claude/settings.json", "{}\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("docs/guide.md", "prose\n"),
        ("docs/generated/api.md", "prose\n"),
        ("README.md", "# fixture\n"),
        ("src/tests/t.rs", "x\n"),
        (
            ".kendex-generated.json",
            "[\".agents/skills/github-repository-settings/SKILL.md\",\".agents/skills/dev/SKILL.md\",\".claude/agents/a.md\",\".claude/settings.json\",\".kendex-generated.json\"]\n",
        ),
        (
            "AGENTS.md",
            "# fixture\n\n## Code Review Rules\n\nHand-written today.\n\n## Something else\n\nText.\n",
        ),
    ] {
        fs::write(fixture.root.join(path), text).unwrap();
    }
    if package_rel != CODEX_PACKAGE {
        let inventory = fixture.root.join(".kendex-generated.json");
        let text = fs::read_to_string(&inventory).unwrap();
        fs::write(inventory, text.replace(CODEX_PACKAGE, package_rel)).unwrap();
    }
    git(&fixture.root, &["add", "-A"]);
    adopt_at(&fixture.root, package_rel);
    let render = if package_rel == STANDALONE_PACKAGE {
        "render"
    } else {
        "setup-install"
    };
    run_package_at(&fixture.root, package_rel, render);
    git(&fixture.root, &["add", "-A"]);
    fixture
}

/// The trusted checker owns the file set. The installed launcher is data,
/// and an edited output fails comparison before it can grant ownership.
#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_compares_whole_bot_files_without_running_installed_code() {
    enum Change {
        None,
        Output,
        Launcher,
    }
    for change in [Change::None, Change::Output, Change::Launcher] {
        let fixture = enabled_fixture_at(false, HarnessId::Codex, STANDALONE_PACKAGE);
        let copilot = fixture.root.join(".github/copilot-instructions.md");
        match change {
            Change::None => {}
            Change::Output => {
                let text = fs::read_to_string(&copilot).unwrap();
                fs::write(&copilot, format!("{text}\nHand-written rules.\n")).unwrap();
            }
            Change::Launcher => {
                fs::write(
                    fixture
                        .root
                        .join(STANDALONE_PACKAGE)
                        .join("scripts/bot-instructions"),
                    "#!/bin/sh\ntouch judged-code-ran\nexit 1\n",
                )
                .unwrap();
            }
        }
        let before = fs::read(&copilot).unwrap();
        let index = fs::read(fixture.root.join(".git/index")).unwrap();
        let positions =
            bot_instructions::verify(&fixture.env, &fixture.scope, &successor_package());
        match change {
            Change::Output => assert!(matches!(
                positions,
                Err(kendex_core::error::CoreError::Guard { check, .. })
                    if check == "bot-instructions"
            )),
            Change::None | Change::Launcher => {
                let positions = positions.unwrap().unwrap();
                assert!(positions.iter().any(|position| position.path == copilot));
                assert!(
                    positions
                        .iter()
                        .all(|position| position.owns == kendex_core::engine::Owns::File)
                );
                assert!(
                    !positions
                        .iter()
                        .any(|position| position.path == fixture.root.join("AGENTS.md"))
                );
            }
        }
        assert_eq!(fs::read(&copilot).unwrap(), before);
        assert_eq!(fs::read(fixture.root.join(".git/index")).unwrap(), index);
        assert!(!fixture.root.join("judged-code-ran").exists());
        let repo = kendex_core::guard::Repo::at(&fixture.root).unwrap();
        assert!(
            !kendex_core::repo_effects::armed::recorded(
                kendex_core::repo_effects::armed::record_dir(&repo, false),
                "bot-instructions",
            )
            .unwrap()
        );
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_successor_verifies_its_committed_mode_without_running_installed_code() {
    enum Predecessor {
        Absent,
        RemovedAfterPin,
        Enabled,
        Disabled,
    }
    use Predecessor::{Absent, Disabled, Enabled, RemovedAfterPin};

    const INSTALLED_DOCTRINE: &str = "Raise a defect only in the reviewed lines";
    for (mode, other_mode, predecessor, tampered) in [
        ("on", "off", Absent, ".github/copilot-instructions.md"),
        ("off", "on", Absent, "AGENTS.md"),
        (
            "on",
            "off",
            RemovedAfterPin,
            ".github/copilot-instructions.md",
        ),
        ("", "off", Enabled, ".github/copilot-instructions.md"),
        ("", "off", Disabled, ".github/copilot-instructions.md"),
    ] {
        let fixture = enabled_fixture_at(false, HarnessId::Claude, CLAUDE_PACKAGE);
        let root = &fixture.root;
        let sibling = root.join(".claude/skills/bot-instructions");
        let trusted = successor_package();
        let standalone_sibling = matches!(predecessor, Enabled | Disabled);
        let lock_path = kendex_core::lock::lock_path(&fixture.env, &fixture.scope);
        let settings = root.join("kendex.settings.toml");
        let setting = |mode| format!("[env]\nGITHUB_STANDARD_BOT_REVIEW = \"{mode}\"\n");
        let mut launchers = vec![
            root.join(CLAUDE_PACKAGE)
                .join("scripts/github-repository-settings"),
            root.join(CLAUDE_PACKAGE).join("scripts/bot-instructions"),
        ];
        if !matches!(predecessor, Absent) {
            install_standalone_fixture(&sibling);
            record_named_install(
                &fixture.env,
                root,
                HarnessId::Claude,
                "bot-instructions",
                sibling.clone(),
            );
        }
        if standalone_sibling {
            let doctrine = sibling.join("SKILL.md");
            let source = fs::read_to_string(&doctrine).unwrap();
            let installed = source.replacen(
                "### scope\n",
                &format!("### scope\n\n{INSTALLED_DOCTRINE}.\n"),
                1,
            );
            assert_ne!(installed, source);
            fs::write(&doctrine, installed).unwrap();
            if matches!(predecessor, Disabled) {
                fs::rename(doctrine, sibling.join("SKILL.md.disabled")).unwrap();
                let mut lock = kendex_core::lock::load(&lock_path).unwrap();
                let legacy = lock
                    .entries
                    .values_mut()
                    .find(|entry| entry.name == "bot-instructions")
                    .unwrap();
                legacy.enabled = false;
                kendex_core::lock::save(&lock_path, &lock).unwrap();
            }
            launchers.push(sibling.join("scripts/bot-instructions"));
        } else if matches!(predecessor, RemovedAfterPin) {
            record_install_for(
                &fixture.env,
                root,
                HarnessId::Claude,
                PACKAGE,
                root.join(CLAUDE_PACKAGE),
                required_by(HarnessId::Claude),
            );
            fs::write(&settings, setting("")).unwrap();
            assert_eq!(
                bot_instructions::render_once(&fixture.env, &fixture.scope)
                    .unwrap()
                    .unwrap()
                    .code,
                0
            );
            fs::write(&settings, setting(mode)).unwrap();
            git(root, &["add", "-A"]);
            commit_fixture(root);
            fs::remove_dir_all(&sibling).unwrap();
            let mut lock = kendex_core::lock::load(&lock_path).unwrap();
            lock.entries
                .retain(|_, entry| entry.name != "bot-instructions");
            kendex_core::lock::save(&lock_path, &lock).unwrap();
        }
        fs::write(&settings, setting(mode)).unwrap();
        run_package_at(root, CLAUDE_PACKAGE, "setup-install");
        git(root, &["add", "-A"]);
        commit_fixture(root);
        fs::write(&settings, setting(other_mode)).unwrap();

        for program in launchers {
            fs::write(
                program,
                format!(
                    "#!/bin/sh\ntouch '{}/judged-code-ran'\nexit 1\n",
                    root.display()
                ),
            )
            .unwrap();
        }
        let verify = || {
            bot_instructions::verify_selected(
                &fixture.env,
                &fixture.scope,
                standalone_sibling.then_some(trusted.as_path()),
                &trusted,
            )
        };
        let index = fs::read(root.join(".git/index")).unwrap();

        let verified = verify().unwrap().unwrap();
        let checked = if standalone_sibling {
            "bot-instructions"
        } else {
            PACKAGE
        };
        assert_eq!(verified.package, checked);
        if mode != "off" {
            assert!(verified.positions.iter().any(|position| {
                position.path == root.join(tampered)
                    && position.owns == kendex_core::engine::Owns::File
            }));
            assert!(
                verified
                    .positions
                    .iter()
                    .all(|position| { position.path != root.join("AGENTS.md") })
            );
        } else {
            assert!(verified.positions.is_empty());
        }
        if standalone_sibling {
            let doctrine = root.join(".github/instructions/code-review.md");
            assert!(
                fs::read_to_string(&doctrine)
                    .unwrap()
                    .contains(INSTALLED_DOCTRINE)
            );
            assert!(verified.positions.iter().any(|position| {
                position.path == doctrine && position.owns == kendex_core::engine::Owns::File
            }));
            for wrong_spec in [trusted.clone(), root.join(CLAUDE_PACKAGE)] {
                let program = trusted.join("scripts/bot-instructions");
                let wrong = Hardened::package_script(
                    &program,
                    vec![
                        "check".into(),
                        "--repo".into(),
                        root.as_os_str().to_owned(),
                        "--spec".into(),
                        wrong_spec.into_os_string(),
                        "--json".into(),
                    ],
                    root,
                    kendex_core::process::ScriptEnvironment::Trusted,
                )
                .unwrap()
                .run()
                .unwrap();
                // Exit one identifies compared output that disagreed with the spec.
                assert_eq!(wrong.status.code(), Some(1));
            }
        }

        let file = root.join(tampered);
        let text = fs::read_to_string(&file).unwrap();
        let altered = if mode != "off" {
            format!("{text}\nEdited instruction.\n")
        } else {
            text.replace(
                "## Something else",
                "Edited instruction.\n\n## Something else",
            )
        };
        assert_ne!(altered, text);
        fs::write(&file, &altered).unwrap();
        assert!(matches!(
            verify(),
            Err(kendex_core::error::CoreError::Guard { check, .. }) if check == checked
        ));
        assert_eq!(fs::read_to_string(file).unwrap(), altered);
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
        assert!(!root.join("judged-code-ran").exists());
        let declared =
            kendex_core::engine::installed_declaration(&fixture.env, &fixture.scope, PACKAGE)
                .unwrap()
                .unwrap();
        assert!(!kendex_core::repo_effects::armed_here(&fixture.scope, &declared).unwrap());
        if standalone_sibling {
            fs::write(root.join(tampered), &text).unwrap();
            assert!(matches!(
                bot_instructions::verify_selected(&fixture.env, &fixture.scope, None, &trusted),
                Err(kendex_core::error::CoreError::Guard { check, .. }) if check == PACKAGE
            ));
            let mut lock = kendex_core::lock::load(&lock_path).unwrap();
            lock.entries
                .retain(|_, entry| entry.name != "bot-instructions");
            kendex_core::lock::save(&lock_path, &lock).unwrap();
            assert!(matches!(
                verify(),
                Err(kendex_core::error::CoreError::Guard { check, .. }) if check == PACKAGE
            ));
            assert!(!root.join("judged-code-ran").exists());
        }
    }
}

/// Interpreter startup settings come from a caller's process, not from the
/// trusted checker. The selected tool path still has to reach the checker.
#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_excludes_caller_settings_and_interpreter_imports() {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    const ROOT: &str = "KENDEX_TEST_CHECKER_ROOT";
    const CALLER_SETTING: &str = "KENDEX_TEST_CHECKER_SETTING";
    if let Some(root) = std::env::var_os(ROOT) {
        assert!(std::env::var_os("PYTHONPATH").is_some());
        assert!(std::env::var_os("BASH_ENV").is_some());
        assert!(std::env::var_os(CALLER_SETTING).is_some());
        let root = PathBuf::from(root);
        let env = Env::fake(root.parent().unwrap().join("home"), FakeOs::Linux);
        let scope = Scope::Project { root: root.clone() };
        let positions = bot_instructions::verify(&env, &scope, &successor_package())
            .unwrap()
            .unwrap();
        assert!(positions.iter().any(|position| {
            position.path == root.join(".github/copilot-instructions.md")
                && position.owns == kendex_core::engine::Owns::File
        }));
        fs::write(root.parent().unwrap().join("checker-proof"), "verified").unwrap();
        return;
    }

    let fixture = enabled_fixture_at(false, HarnessId::Codex, STANDALONE_PACKAGE);
    let base = fixture.root.parent().unwrap();
    let tools = base.join("tools");
    let imports = base.join("imports");
    fs::create_dir(&tools).unwrap();
    fs::create_dir(&imports).unwrap();
    let inherited_path = std::env::var_os("PATH").unwrap();
    let python = std::env::split_paths(&inherited_path)
        .map(|directory| directory.join("python3"))
        .find(|path| kendex_core::fs::is_executable(path))
        .unwrap();
    let python = std::path::absolute(python).unwrap();
    let selected_python = tools.join("python3");
    fs::write(
        &selected_python,
        format!(
            "#!/bin/sh\n[ -z \"${{{CALLER_SETTING}+x}}\" ] || exit 1\nprintf '%s' invoked > {tool:?}\nexec {python:?} \"$@\"\n",
            tool = base.join("selected-tool-ran"),
        ),
    )
    .unwrap();
    fs::set_permissions(&selected_python, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        imports.join("sitecustomize.py"),
        format!(
            "from pathlib import Path\nPath({:?}).write_text('executed')\n",
            base.join("import-ran"),
        ),
    )
    .unwrap();
    let shell_startup = base.join("shell-startup");
    fs::write(
        &shell_startup,
        format!(
            "printf '%s' executed > {:?}\n",
            base.join("shell-startup-ran")
        ),
    )
    .unwrap();
    let path =
        std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(&inherited_path)))
            .unwrap();
    let mut environment = vec![
        (ROOT, fixture.root.as_os_str().to_owned()),
        (CALLER_SETTING, OsString::from("caller-value")),
        ("PATH", path),
        ("PYTHONPATH", imports.into_os_string()),
        (
            "PYTHONHOME",
            base.join("absent-python-home").into_os_string(),
        ),
        ("BASH_ENV", shell_startup.into_os_string()),
        ("TMPDIR", base.as_os_str().to_owned()),
    ];
    environment.extend(test_util::fixture_env(&base.join("home")));
    let output = test_util::reexecute_test(
        module_path!(),
        "trusted_verification_excludes_caller_settings_and_interpreter_imports",
        &environment,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(fs::read(base.join("checker-proof")).unwrap(), b"verified");
    assert_eq!(
        fs::read(base.join("selected-tool-ran")).unwrap(),
        b"invoked"
    );
    assert!(!base.join("import-ran").exists());
    assert!(!base.join("shell-startup-ran").exists());
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_refuses_code_in_the_checked_project() {
    let fixture = enabled_fixture_at(false, HarnessId::Codex, STANDALONE_PACKAGE);
    for trusted in [
        fixture.root.join(STANDALONE_PACKAGE),
        fixture.root.parent().unwrap().to_owned(),
    ] {
        let verified = bot_instructions::verify(&fixture.env, &fixture.scope, &trusted);
        assert!(matches!(
            verified,
            Err(kendex_core::error::CoreError::Guard { check, .. }) if check == "bot-instructions"
        ));
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_without_configuration_grants_no_positions() {
    let trusted = successor_package();
    for (install, owner) in [
        (STANDALONE_PACKAGE, "bot-instructions"),
        (CODEX_PACKAGE, PACKAGE),
    ] {
        let fixture = fixture_at(
            "schema = 8\n[install]\nharnesses = [\"codex\"]\n",
            false,
            HarnessId::Codex,
            install,
        );
        commit_fixture(&fixture.root);
        let verified = bot_instructions::verify_selected(
            &fixture.env,
            &fixture.scope,
            (install == STANDALONE_PACKAGE).then_some(trusted.as_path()),
            &trusted,
        )
        .unwrap()
        .unwrap();
        assert_eq!(verified.package, owner);
        assert!(verified.positions.is_empty());
    }
}

/// A caller can select an older or incompatible trusted checker. Its report
/// must read at this version and must not grant a position outside the project.
#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_rejects_unusable_reports() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_at("schema = 8\n", false, HarnessId::Codex, STANDALONE_PACKAGE);
    let trusted = fixture.root.parent().unwrap().join("trusted");
    let launcher = trusted.join("scripts/bot-instructions");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    for report in [
        "check clean",
        r#"{"version":2,"paths":[".github/copilot-instructions.md"]}"#,
        r#"{"version":1,"paths":["../outside.md"]}"#,
        r#"{"version":1,"paths":["/outside.md"]}"#,
    ] {
        fs::write(&launcher, format!("#!/bin/sh\nprintf '%s\\n' '{report}'\n")).unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
        let verified = bot_instructions::verify(&fixture.env, &fixture.scope, &trusted);
        assert!(matches!(
            verified,
            Err(kendex_core::error::CoreError::Guard { check, .. }) if check == "bot-instructions"
        ));
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn trusted_verification_refuses_a_launcher_link_into_the_checked_project() {
    let fixture = enabled_fixture_at(false, HarnessId::Codex, STANDALONE_PACKAGE);
    let trusted = fixture.root.parent().unwrap().join("trusted");
    let launcher = trusted.join("scripts/bot-instructions");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(
        fixture
            .root
            .join(STANDALONE_PACKAGE)
            .join("scripts/bot-instructions"),
        &launcher,
    )
    .unwrap();
    let verified = bot_instructions::verify(&fixture.env, &fixture.scope, &trusted);
    assert!(matches!(
        verified,
        Err(kendex_core::error::CoreError::Guard { check, .. }) if check == "repo-effects"
    ));
}

/// Adopt the fixture's hand-written surfaces.
///
/// The package reports the hand-written `## Code Review Rules` region under
/// `agents-region` and exits 1 while still taking it over, because the managed
/// region is one directive line. The `render` that follows is the migration.
///
/// Exit 1 is the findings status of every clause the adopt path can raise, so
/// the finding is named rather than the status accepted bare: a fixture whose
/// manifest failed `toml-schema` would otherwise pass this setup silently.
#[allow(clippy::unwrap_used)]
fn adopt_at(root: &Path, package_rel: &str) {
    let output = package_output(root, package_rel, "adopt");
    let code = output.status.code();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reported_region = code == Some(1) && stderr.contains("agents-region:");
    assert!(
        code == Some(0) || reported_region,
        "bot-instructions adopt exited {code:?} without agents-region:\n{}\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[allow(clippy::unwrap_used)]
fn run_package(root: &Path, verb: &str) {
    run_package_at(root, CODEX_PACKAGE, verb);
}

#[allow(clippy::unwrap_used)]
fn run_package_at(root: &Path, package_rel: &str, verb: &str) {
    let output = package_output(root, package_rel, verb);
    assert!(
        output.status.success(),
        "bot-instructions {verb} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[allow(clippy::unwrap_used)]
fn package_output(root: &Path, package_rel: &str, verb: &str) -> std::process::Output {
    package_run(root, package_rel, &[verb])
}

#[allow(clippy::unwrap_used)]
fn package_run(root: &Path, package_rel: &str, args: &[&str]) -> std::process::Output {
    let launcher = if package_rel == STANDALONE_PACKAGE || args.first() == Some(&"adopt") {
        "scripts/bot-instructions"
    } else {
        "scripts/github-repository-settings"
    };
    let script = root.join(package_rel).join(launcher);
    let mut argv: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    argv.extend(["--repo".into(), root.as_os_str().to_owned()]);
    Hardened::package_script(
        &script,
        argv,
        root,
        kendex_core::process::ScriptEnvironment::Installed,
    )
    .unwrap()
    .run()
    .unwrap()
}

/// Commit what the fixture staged, so a later change reads as one.
fn commit_fixture(root: &Path) {
    git(
        root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
}

/// Change the installed doctrine, the way a refresh of the package does.
#[allow(clippy::unwrap_used)]
fn change_doctrine(root: &Path) -> PathBuf {
    let doctrine = root.join(CODEX_PACKAGE).join("SKILL.md");
    let current = fs::read_to_string(&doctrine).unwrap();
    let changed = current.replacen(
        "Raise a defect only in changed lines",
        "Raise a defect only in lines changed by this pull request",
        1,
    );
    assert_ne!(
        changed, current,
        "the doctrine mutation found no source text"
    );
    fs::write(&doctrine, changed).unwrap();
    doctrine
}

/// The offer's view of the project, with `generated` as the files kendex
/// wrote.
#[allow(clippy::expect_used)]
fn offer_scan(fixture: &Fixture, generated: &GeneratedPaths) -> commit_offer::Scan {
    commit_offer::scan(&fixture.scope, generated, &Before::Untaken)
        .expect("the offer reads the project")
        .expect("the project has changes kendex owns")
}

/// Whether `bot-instructions check --staged`, the commit-guards pre-commit
/// lane, passes over these paths staged. The index is put back after.
fn staged_check_passes(root: &Path, owned: &[commit_offer::Owned]) -> bool {
    let mut add = vec!["add", "--"];
    add.extend(owned.iter().map(|owned| owned.path.as_str()));
    git(root, &add);
    let output = package_run(root, CODEX_PACKAGE, &["check", "--staged"]);
    git(root, &["reset", "--quiet"]);
    match output.status.code() {
        Some(0) => true,
        Some(1) => false,
        other => panic!(
            "check --staged could not answer ({other:?}):\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

#[test]
fn a_doctrine_update_rerenders_enabled_surfaces_and_adds_them_to_the_change_set() {
    let fixture = enabled_fixture();
    let copilot = fixture.root.join(".github/copilot-instructions.md");
    let doctrine_file = fixture.root.join(".github/instructions/code-review.md");
    let agents = fixture.root.join("AGENTS.md");
    let before_copilot = fs::read_to_string(&copilot).expect("the first render exists");
    let before_doctrine = fs::read_to_string(&doctrine_file).expect("the first doctrine exists");
    let before_agents = fs::read_to_string(&agents).expect("the first region exists");

    let doctrine = fixture
        .root
        .join(".agents/skills/github-repository-settings/SKILL.md");
    let current = fs::read_to_string(&doctrine).expect("the installed doctrine reads");
    let changed = current.replacen(
        "Raise a defect only in changed lines",
        "Raise a defect only in lines changed by this pull request",
        1,
    );
    assert_ne!(
        changed, current,
        "the doctrine mutation found no source text"
    );
    fs::write(&doctrine, changed).expect("the refreshed doctrine is written");

    let rendered =
        bot_instructions::render(&fixture.env, &fixture.scope).expect("the refresh re-renders");
    let mut generated = GeneratedPaths::default();
    rendered.add_to(&mut generated);
    let expected: BTreeSet<PathBuf> = [
        ".coderabbit.yaml",
        ".github/copilot-instructions.md",
        ".github/instructions/code-review.md",
        ".github/instructions/docs-architecture.instructions.md",
        ".github/instructions/docs.instructions.md",
        ".github/instructions/tests.instructions.md",
        ".macroscope/correctness/docs-architecture.md",
        ".macroscope/correctness/docs.md",
        ".macroscope/correctness/doctrine.md",
        ".macroscope/correctness/tests.md",
        ".macroscope/ignore.md",
        ".pr_agent.toml",
        "REVIEW.md",
        "best_practices.md",
    ]
    .into_iter()
    .map(|path| fixture.root.join(path))
    .collect();
    assert_eq!(generated.whole, expected);
    let expected_region = kendex_core::commit_offer::OwnedRegion::new(
        agents.clone(),
        "## Code Review Rules".to_owned(),
        fixture.root.join(CODEX_PACKAGE),
        "scripts/github-repository-settings setup-install".to_owned(),
    )
    .expect("the package reports a valid region");
    assert_eq!(generated.regions, BTreeSet::from([expected_region.clone()]));
    let mut discovered = GeneratedPaths::default();
    bot_instructions::add_to_generated(&fixture.env, &fixture.scope, &mut discovered)
        .expect("the commit offer discovers the rendered surfaces");
    assert_eq!(discovered.whole, expected);
    assert_eq!(discovered.regions, BTreeSet::from([expected_region]));
    assert_ne!(
        fs::read_to_string(&doctrine_file).expect("the refreshed doctrine surface reads"),
        before_doctrine,
        "a doctrine edit has to reach the file every bot is pointed at"
    );
    // The two pointer surfaces carry no doctrine, so a doctrine edit leaves
    // them byte for byte as they were. Asserting that is what keeps a silent
    // return to restating the blocks from passing this test.
    assert_eq!(
        fs::read_to_string(&copilot).expect("the refreshed Copilot surface reads"),
        before_copilot
    );
    assert_eq!(
        fs::read_to_string(&agents).expect("the refreshed AGENTS region reads"),
        before_agents
    );
    run_package(&fixture.root, "check");
}

/// A package version that stops producing a surface leaves its marked file
/// behind. The render removes it, and the commit offer carries the deletion
/// beside the writes, so the commit passes the staged check.
#[test]
fn a_surface_the_render_no_longer_produces_is_removed_and_offered() {
    let fixture = enabled_fixture();
    let retired = fixture
        .root
        .join(".github/instructions/retired.instructions.md");
    fs::copy(
        fixture
            .root
            .join(".github/instructions/docs.instructions.md"),
        &retired,
    )
    .expect("a rendered surface copies to the retired path");
    git(&fixture.root, &["add", "-A"]);
    commit_fixture(&fixture.root);

    let mut discovered = GeneratedPaths::default();
    bot_instructions::add_to_generated(&fixture.env, &fixture.scope, &mut discovered)
        .expect("the commit offer discovers the render");
    assert!(discovered.whole.contains(&retired));
    let rendered =
        bot_instructions::render(&fixture.env, &fixture.scope).expect("the refresh re-renders");
    let mut generated = GeneratedPaths::default();
    rendered.add_to(&mut generated);
    assert!(generated.whole.contains(&retired));
    assert!(!retired.exists());

    // The desktop and the setup routes build their offer from a discovery
    // made after the render already removed the file.
    let mut after = GeneratedPaths::default();
    bot_instructions::add_to_generated(&fixture.env, &fixture.scope, &mut after)
        .expect("the commit offer discovers the render after it ran");
    assert!(after.whole.contains(&retired));

    for generated in [generated, after] {
        let scan = offer_scan(&fixture, &generated);
        let owned = &scan.owned;
        assert!(
            owned
                .iter()
                .any(|owned| owned.path == ".github/instructions/retired.instructions.md"),
            "the offer carries the removal: {owned:?}"
        );
        assert!(staged_check_passes(&fixture.root, owned));
    }
}

/// The verb a consumer refresh calls renders an install no record armed,
/// found where a copy delivery put it, and leaves no record behind.
#[test]
fn a_render_once_runs_an_unarmed_copy_and_records_nothing() {
    let fixture = enabled_fixture_at(false, HarnessId::Claude, CLAUDE_PACKAGE);
    let copilot = fixture.root.join(".github/copilot-instructions.md");
    fs::remove_file(&copilot).expect("the rendered surface is removed");

    let ran = bot_instructions::render_once(&fixture.env, &fixture.scope)
        .expect("the installed package runs")
        .expect("the copy is found");
    assert_eq!(ran.code, 0, "the render failed: {ran:?}");
    assert!(copilot.exists(), "the render wrote nothing");
    let declared =
        kendex_core::engine::installed_declaration(&fixture.env, &fixture.scope, PACKAGE)
            .expect("the declaration reads")
            .expect("the package declares its effect");
    assert!(
        !kendex_core::repo_effects::armed_here(&fixture.scope, &declared)
            .expect("the setup record reads"),
        "the run wrote a setup record"
    );
}

#[test]
fn a_render_once_where_the_package_is_not_installed_runs_nothing() {
    let fixture = enabled_fixture();
    fs::remove_dir_all(fixture.root.join(CODEX_PACKAGE)).expect("the package is removed");
    assert!(
        bot_instructions::render_once(&fixture.env, &fixture.scope)
            .expect("an absent package is no error")
            .is_none()
    );
}

#[test]
fn a_project_with_every_bot_surface_disabled_is_untouched() {
    let fixture = fixture(
        "schema = 8\n\n[bot-instructions]\nschema = 1\n\n[bot-instructions.repo]\nname = \"fixture\"\nsummary = \"A fixture with no review bot enabled.\"\n",
    );
    let rendered = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect("the disabled render is a no-op");
    let mut generated = GeneratedPaths::default();
    rendered.add_to(&mut generated);
    assert!(generated.whole.is_empty());
    assert!(
        !fixture
            .root
            .join(".github/copilot-instructions.md")
            .exists()
    );
    assert!(!fixture.root.join("AGENTS.md").exists());
}

#[test]
fn an_invalid_manifest_names_the_input_and_the_render_repair() {
    let fixture = fixture(
        "schema = 8\n\n[bot-instructions]\nschema = 1\n\n[bot-instructions.bots]\ncopilot = true\n",
    );
    let error = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect_err("the incomplete bot manifest must refuse")
        .to_string();
    assert!(
        error.contains("kendex.toml"),
        "the refusal did not name the manifest:\n{error}"
    );
    assert!(
        error.contains("'.agents/skills/github-repository-settings/scripts/github-repository-settings' 'setup-install'"),
        "the refusal did not name the render repair:\n{error}"
    );
    assert!(
        error.contains("repair the reported cause, then run"),
        "the refusal did not put the cause before the rerun:\n{error}"
    );
}

#[test]
fn a_claude_only_copy_runs_and_names_its_installed_repair_command() {
    let fixture = fixture_at(
        "schema = 8\n\n[bot-instructions]\nschema = 1\n\n[bot-instructions.bots]\ncopilot = true\n",
        true,
        HarnessId::Claude,
        ".claude/skills/github-repository-settings",
    );

    let error = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect_err("the incomplete bot manifest must refuse")
        .to_string();

    assert!(
        error.contains("'.claude/skills/github-repository-settings/scripts/github-repository-settings' 'setup-install'"),
        "the refusal did not name the installed Claude copy:\n{error}"
    );
    assert!(
        !error.contains(".agents/skills/github-repository-settings/scripts"),
        "the refusal derived an uninstalled shared copy:\n{error}"
    );
}

#[test]
fn a_claude_only_copy_names_its_running_launcher_in_drift_repairs() {
    let fixture = enabled_fixture_at(true, HarnessId::Claude, CLAUDE_PACKAGE);
    let doctrine = fixture.root.join(CLAUDE_PACKAGE).join("SKILL.md");
    let current = fs::read_to_string(&doctrine).expect("the installed doctrine reads");
    let changed = current.replacen(
        "Raise a defect only in changed lines",
        "Raise a defect only in lines changed by this pull request",
        1,
    );
    assert_ne!(
        changed, current,
        "the doctrine mutation found no source text"
    );
    fs::write(doctrine, changed).expect("the installed doctrine changes");

    let output = package_output(&fixture.root, CLAUDE_PACKAGE, "check");
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(
            "run `.claude/skills/github-repository-settings/scripts/bot-instructions render`"
        ),
        "the drift repair did not name the running Claude copy:\n{error}"
    );
    assert!(
        !error.contains(".agents/skills/github-repository-settings/scripts"),
        "the drift repair named an uninstalled shared copy:\n{error}"
    );
}

#[test]
fn an_unarmed_install_runs_no_package_code_and_names_the_setup_step() {
    let fixture = enabled_fixture_with_arming(false);
    let copilot = fixture.root.join(".github/copilot-instructions.md");
    let before = fs::read_to_string(&copilot).expect("the adopted fixture was rendered");
    let doctrine = fixture
        .root
        .join(".agents/skills/github-repository-settings/SKILL.md");
    let current = fs::read_to_string(&doctrine).expect("the installed doctrine reads");
    let changed = current.replacen(
        "Raise a defect only in changed lines",
        "Raise a defect only in lines changed by this pull request",
        1,
    );
    assert_ne!(
        changed, current,
        "the doctrine mutation found no source text"
    );
    fs::write(doctrine, changed).expect("the installed doctrine changes");

    let rendered = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect("an unarmed package is skipped");
    assert_eq!(
        rendered
            .skipped()
            .map(bot_instructions::Skipped::line)
            .as_deref(),
        Some(
            "github-repository-settings: render skipped; use Set up on the github-repository-settings package page, or remove and add it with --allow-repo-effects, then apply again"
        )
    );
    assert_eq!(
        fs::read_to_string(copilot).expect("the existing surface remains"),
        before,
        "the unarmed package code ran"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn removing_the_successor_preserves_output_with_a_predecessor_in_another_harness() {
    for armed in [false, true] {
        let fixture = enabled_fixture_with_arming(false);
        let predecessor = fixture.root.join(".claude/skills/bot-instructions");
        install_standalone_fixture(&predecessor);
        record_named_install(
            &fixture.env,
            &fixture.root,
            HarnessId::Claude,
            "bot-instructions",
            predecessor,
        );
        let repo = kendex_core::guard::Repo::at(&fixture.root).unwrap();
        let records = kendex_core::repo_effects::armed::record_dir(&repo, false);
        if armed {
            kendex_core::repo_effects::armed::arm(records, "bot-instructions").unwrap();
        }
        let output = package_run(&fixture.root, CODEX_PACKAGE, &["check", "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let files = output["paths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .chain(["AGENTS.md"])
            .map(|path| {
                let path = fixture.root.join(path);
                let bytes = fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect::<Vec<_>>();
        let declared =
            kendex_core::engine::installed_declaration(&fixture.env, &fixture.scope, PACKAGE)
                .unwrap()
                .unwrap();
        let planned =
            kendex_core::lock::load(&kendex_core::lock::lock_path(&fixture.env, &fixture.scope))
                .unwrap();
        let plan = Plan::landed(fixture.scope.clone(), Vec::new()).unwrap();
        kendex_core::repo_effects::undo(&plan, &[declared], &planned, &mut |_| {}).unwrap();
        for (path, before) in files {
            assert_eq!(fs::read(&path).unwrap(), before, "{}", path.display());
        }
        assert_eq!(
            kendex_core::repo_effects::armed::recorded(records, "bot-instructions").unwrap(),
            armed
        );
    }
}

#[test]
fn removal_revokes_automatic_rendering_before_a_declined_reinstall() {
    let fixture = enabled_fixture();
    let lock_path = kendex_core::lock::lock_path(&fixture.env, &fixture.scope);
    let installed = kendex_core::lock::load(&lock_path).expect("the installed lock reads");
    let declared =
        kendex_core::engine::installed_declaration(&fixture.env, &fixture.scope, PACKAGE)
            .expect("the declaration reads")
            .expect("the package declares its effect");
    let mut said = Vec::new();
    let plan = Plan::landed(fixture.scope.clone(), Vec::new()).expect("the removal plan lands");

    kendex_core::repo_effects::undo(
        &plan,
        std::slice::from_ref(&declared),
        &Lock::default(),
        &mut |line| said.push(line.into_line()),
    )
    .expect("removal retires the effect");
    assert!(
        said.iter()
            .any(|line| line.contains("removed .github/copilot-instructions.md")),
        "the uninstaller did not report retirement: {said:?}"
    );
    assert!(
        !kendex_core::repo_effects::armed_here(&fixture.scope, &declared)
            .expect("the permission record reads"),
        "removal left automatic execution armed"
    );

    let empty = Lock {
        version: kendex_core::lock::LOCK_VERSION,
        ..Lock::default()
    };
    kendex_core::lock::save(&lock_path, &empty).expect("the removal writes its lock");
    kendex_core::lock::save(&lock_path, &installed).expect("the reinstall writes its lock");
    let copilot = fixture.root.join(".github/copilot-instructions.md");
    assert!(!copilot.exists(), "retirement kept a marked output");
    let doctrine = declared.root.join("SKILL.md");
    let changed = fs::read_to_string(&doctrine)
        .expect("the reinstalled doctrine reads")
        .replacen(
            "Raise a defect only in changed lines",
            "Raise a defect only in lines changed by this pull request",
            1,
        );
    fs::write(doctrine, changed).expect("the reinstalled doctrine changes");

    let rendered = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect("declining setup lets the update continue");
    assert!(
        rendered.skipped().is_some(),
        "the declined setup was not named"
    );
    assert!(
        !copilot.exists(),
        "the declined reinstall executed the renderer"
    );
}

/// What one row of the stale table expects `commit_offer::stale` to say.
enum Holds {
    NotSetUp,
    OutOfDate,
    Unchecked(&'static str),
    InvalidManifest,
    Nothing,
}

/// What the action making the offer sets up only after it, as
/// `commit_offer::Deferred` names the package under test.
enum Defers {
    Nothing,
    /// The walkthrough after the offer sets the package up.
    Walked,
    /// The package is the pending successor, and the walkthrough after the
    /// offer sets it up.
    WalkedSuccessor,
}

/// Manifest bytes at HEAD and an optional edit the offer may carry.
struct ManifestInput {
    primary: &'static str,
    local: Option<&'static str>,
    edit: Option<(&'static str, &'static str)>,
    carry: bool,
}

const UNCONFIGURED: &str = "schema = 8\n";
const CONFIGURED: &str = "schema = 8\n[bot-instructions]\n";
const CATALOG: &str = "is_source_catalog = true\n";
const CONFIGURED_CATALOG: &str = "is_source_catalog = true\n[bot-instructions]\n";

/// One standing a package can have when the offer touches it.
struct StaleRow {
    what: &'static str,
    manifest: Option<ManifestInput>,
    armed: bool,
    doctrine_changed: bool,
    rendered: bool,
    declares: fn(&Path, String) -> String,
    defers: Defers,
    holds: Holds,
}

impl StaleRow {
    #[allow(clippy::unwrap_used)]
    fn fixture(&self) -> Fixture {
        match &self.manifest {
            None => enabled_fixture_with_arming(self.armed),
            Some(input) => {
                let fixture = fixture_with_arming(input.primary, self.armed);
                if let Some(local) = input.local {
                    fs::write(fixture.root.join("kendex-local.toml"), local).unwrap();
                }
                fixture
            }
        }
    }
}

/// The declaration edits a row applies to the installed copy before the
/// fixture is committed.
fn as_shipped(_: &Path, text: String) -> String {
    text
}

fn no_installer(_: &Path, text: String) -> String {
    without(
        text,
        "  installer: \"scripts/github-repository-settings setup-install\"\n",
    )
}

fn no_checker(_: &Path, text: String) -> String {
    let text = without(
        text,
        "  checker: \"scripts/github-repository-settings check\"\n",
    );
    without(
        text,
        "  staged-checker: \"scripts/github-repository-settings check --staged\"\n",
    )
}

/// A checker that takes no arguments at all, the way a package that never
/// heard of `--staged` writes one, and no staged checker.
#[allow(clippy::unwrap_used)]
fn plain_checker_only(package: &Path, text: String) -> String {
    use std::os::unix::fs::PermissionsExt;
    let script = package.join("scripts/plain-check");
    fs::write(
        &script,
        "#!/bin/sh\nif [ \"$#\" -ne 0 ]; then\n  echo \"plain-check: unknown argument $1\" >&2\n  exit 2\nfi\nexec \"$(dirname \"$0\")/github-repository-settings\" check\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let text = replaced(
        text,
        "  checker: \"scripts/github-repository-settings check\"\n",
        "  checker: \"scripts/plain-check\"\n",
    );
    without(
        text,
        "  staged-checker: \"scripts/github-repository-settings check --staged\"\n",
    )
}

fn writes_into_git(_: &Path, text: String) -> String {
    replaced(
        text,
        "  writes:\n",
        "  writes:\n    - \".git/hooks/pre-commit\"\n",
    )
}

#[allow(clippy::unwrap_used)]
fn check_cannot_answer(package: &Path, text: String) -> String {
    use std::os::unix::fs::PermissionsExt;
    let script = package.join("scripts/fail-check");
    fs::write(
        &script,
        "#!/bin/sh\necho 'fail-check: the manifest would not read' >&2\nexit 2\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let text = replaced(
        text,
        "  checker: \"scripts/github-repository-settings check\"\n",
        "  checker: \"scripts/fail-check\"\n",
    );
    replaced(
        text,
        "  staged-checker: \"scripts/github-repository-settings check --staged\"\n",
        "  staged-checker: \"scripts/fail-check\"\n",
    )
}

fn without(text: String, line: &str) -> String {
    replaced(text, line, "")
}

fn replaced(text: String, from: &str, to: &str) -> String {
    assert_eq!(
        text.matches(from).count(),
        1,
        "the declaration edit found {from:?}"
    );
    text.replacen(from, to, 1)
}

const UNARMED_ROW: StaleRow = StaleRow {
    what: "not set up here",
    manifest: None,
    armed: false,
    doctrine_changed: true,
    rendered: false,
    declares: as_shipped,
    defers: Defers::Nothing,
    holds: Holds::NotSetUp,
};

const STALE_ROWS: &[StaleRow] = &[
    UNARMED_ROW,
    StaleRow {
        what: "set up, its files not rendered",
        manifest: None,
        armed: true,
        doctrine_changed: true,
        rendered: false,
        declares: as_shipped,
        defers: Defers::Nothing,
        holds: Holds::OutOfDate,
    },
    StaleRow {
        what: "set up and rendered",
        manifest: None,
        armed: true,
        doctrine_changed: true,
        rendered: true,
        declares: as_shipped,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "set up, its check cannot answer",
        manifest: None,
        armed: true,
        doctrine_changed: true,
        rendered: false,
        declares: check_cannot_answer,
        defers: Defers::Nothing,
        holds: Holds::Unchecked("fail-check: the manifest would not read"),
    },
    StaleRow {
        what: "set up and rendered, a checker that takes no --staged",
        manifest: None,
        armed: true,
        doctrine_changed: true,
        rendered: true,
        declares: plain_checker_only,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "not touched by the offer",
        manifest: None,
        armed: false,
        doctrine_changed: false,
        rendered: false,
        declares: as_shipped,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "no installer to set it up with",
        manifest: None,
        armed: false,
        doctrine_changed: true,
        rendered: false,
        declares: no_installer,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "an effect inside .git",
        manifest: None,
        armed: false,
        doctrine_changed: true,
        rendered: false,
        declares: writes_into_git,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "set up, no check to ask",
        manifest: None,
        armed: true,
        doctrine_changed: true,
        rendered: false,
        declares: no_checker,
        defers: Defers::Nothing,
        holds: Holds::Nothing,
    },
    StaleRow {
        what: "consumer: table absent",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: None,
            edit: None,
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: table added, edit left out",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: None,
            edit: Some(("kendex.toml", CONFIGURED)),
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: table added, edit left out, set up by the walkthrough",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: None,
            edit: Some(("kendex.toml", CONFIGURED)),
            carry: false,
        }),
        defers: Defers::Walked,
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "pending successor untouched by the offer: table added, edit left out, set up by the walkthrough",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: None,
            edit: Some(("kendex.toml", CONFIGURED)),
            carry: false,
        }),
        doctrine_changed: false,
        defers: Defers::WalkedSuccessor,
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: table added, edit carried",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: None,
            edit: Some(("kendex.toml", CONFIGURED)),
            carry: true,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: empty table present",
        manifest: Some(ManifestInput {
            primary: CONFIGURED,
            local: None,
            edit: None,
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: table removed, edit left out",
        manifest: Some(ManifestInput {
            primary: CONFIGURED,
            local: None,
            edit: Some(("kendex.toml", UNCONFIGURED)),
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "consumer: table removed, edit carried",
        manifest: Some(ManifestInput {
            primary: CONFIGURED,
            local: None,
            edit: Some(("kendex.toml", UNCONFIGURED)),
            carry: true,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: table absent",
        manifest: Some(ManifestInput {
            primary: CONFIGURED_CATALOG,
            local: Some(UNCONFIGURED),
            edit: None,
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: table added, edit left out",
        manifest: Some(ManifestInput {
            primary: CONFIGURED_CATALOG,
            local: Some(UNCONFIGURED),
            edit: Some(("kendex-local.toml", CONFIGURED)),
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: table added, edit carried",
        manifest: Some(ManifestInput {
            primary: CONFIGURED_CATALOG,
            local: Some(UNCONFIGURED),
            edit: Some(("kendex-local.toml", CONFIGURED)),
            carry: true,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: empty table present",
        manifest: Some(ManifestInput {
            primary: CATALOG,
            local: Some(CONFIGURED),
            edit: None,
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: table removed, edit left out",
        manifest: Some(ManifestInput {
            primary: CATALOG,
            local: Some(CONFIGURED),
            edit: Some(("kendex-local.toml", UNCONFIGURED)),
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "source catalog: table removed, edit carried",
        manifest: Some(ManifestInput {
            primary: CATALOG,
            local: Some(CONFIGURED),
            edit: Some(("kendex-local.toml", UNCONFIGURED)),
            carry: true,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "candidate catalog uses its local table despite a working ordinary manifest",
        manifest: Some(ManifestInput {
            primary: CATALOG,
            local: Some(CONFIGURED),
            edit: Some(("kendex.toml", UNCONFIGURED)),
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "candidate ordinary manifest keeps its table despite a working catalog marker",
        manifest: Some(ManifestInput {
            primary: CONFIGURED,
            local: Some(UNCONFIGURED),
            edit: Some(("kendex.toml", CATALOG)),
            carry: false,
        }),
        holds: Holds::NotSetUp,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "candidate catalog ignores its root table despite a working ordinary manifest",
        manifest: Some(ManifestInput {
            primary: CONFIGURED_CATALOG,
            local: Some(UNCONFIGURED),
            edit: Some(("kendex.toml", CONFIGURED)),
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "candidate ordinary manifest ignores the local table despite a working catalog marker",
        manifest: Some(ManifestInput {
            primary: UNCONFIGURED,
            local: Some(CONFIGURED),
            edit: Some(("kendex.toml", CONFIGURED_CATALOG)),
            carry: false,
        }),
        holds: Holds::Nothing,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "malformed candidate root cannot become proven absence",
        manifest: Some(ManifestInput {
            primary: "[broken\n",
            local: None,
            edit: Some(("kendex.toml", UNCONFIGURED)),
            carry: false,
        }),
        holds: Holds::InvalidManifest,
        ..UNARMED_ROW
    },
    StaleRow {
        what: "malformed candidate local manifest cannot become proven absence",
        manifest: Some(ManifestInput {
            primary: CATALOG,
            local: Some("[broken\n"),
            edit: Some(("kendex-local.toml", UNCONFIGURED)),
            carry: false,
        }),
        holds: Holds::InvalidManifest,
        ..UNARMED_ROW
    },
];

/// Each touched package is judged against the offered commit. Manifest
/// rows distinguish carried changes from prior edits and keep source-catalog
/// selection tied to that same commit; a package the walkthrough after the
/// offer sets up, in the loop or as the pending successor, also reads the
/// working tree's table.
#[test]
#[allow(clippy::unwrap_used)]
fn a_package_whose_files_the_offer_would_carry_stale_holds_the_commit() {
    for row in STALE_ROWS {
        let what = row.what;
        let fixture = row.fixture();
        let package = fixture.root.join(CODEX_PACKAGE);
        let skill = package.join("SKILL.md");
        let declared = (row.declares)(&package, fs::read_to_string(&skill).unwrap());
        fs::write(&skill, declared).unwrap();
        git(&fixture.root, &["add", "-A"]);
        commit_fixture(&fixture.root);
        let mut generated = GeneratedPaths::default();
        let readme = fixture.root.join("README.md");
        fs::write(&readme, "# fixture, changed\n").unwrap();
        generated.whole.insert(readme);
        if row.doctrine_changed {
            generated.whole.insert(change_doctrine(&fixture.root));
        }
        if row.rendered {
            bot_instructions::render(&fixture.env, &fixture.scope)
                .expect("the armed package renders")
                .add_to(&mut generated);
        }

        let edit = row
            .manifest
            .as_ref()
            .and_then(|input| input.edit.map(|edit| (input, edit)));
        if let Some((input, (name, text))) = edit
            && !input.carry
        {
            fs::write(fixture.root.join(name), text).unwrap();
        }
        let before = Before::read(
            &fixture.scope,
            &generated,
            edit.map(|(_, (name, _))| fixture.root.join(name)),
        );
        if let Some((input, (name, text))) = edit
            && input.carry
        {
            fs::write(fixture.root.join(name), text).unwrap();
        }
        let scan = commit_offer::scan(&fixture.scope, &generated, &before)
            .unwrap()
            .unwrap();
        if let Some((input, (name, _))) = edit {
            assert_eq!(
                scan.carried().contains(name),
                input.carry,
                "{what}: manifest carry premise"
            );
        }
        let effects =
            kendex_core::engine::installed_declaration(&fixture.env, &fixture.scope, PACKAGE)
                .unwrap()
                .unwrap();
        let walked = std::slice::from_ref(&effects);
        let deferred = match row.defers {
            Defers::Nothing => commit_offer::Deferred::default(),
            Defers::Walked => commit_offer::Deferred {
                successor: None,
                walked,
            },
            Defers::WalkedSuccessor => commit_offer::Deferred {
                successor: Some(&effects),
                walked,
            },
        };
        let stale = commit_offer::stale(
            &fixture.env,
            &fixture.scope,
            &scan,
            &generated,
            &scan.carried(),
            deferred,
        );
        if let Holds::InvalidManifest = row.holds {
            assert!(
                matches!(stale, Err(kendex_core::error::CoreError::TomlParse { .. })),
                "{what}: {stale:?}"
            );
            continue;
        }
        let stale = stale.expect("the packages are asked");

        match row.holds {
            Holds::InvalidManifest => unreachable!("handled above"),
            Holds::Nothing => assert!(stale.is_empty(), "{what}: {stale:?}"),
            Holds::NotSetUp => {
                assert_eq!(stale.len(), 1, "{what}: {stale:?}");
                assert_eq!(stale[0].disclosure.name, PACKAGE, "{what}");
                assert_eq!(stale[0].why, Staleness::NotSetUp, "{what}");
            }
            Holds::OutOfDate => {
                assert_eq!(stale.len(), 1, "{what}: {stale:?}");
                let Staleness::OutOfDate(said) = &stale[0].why else {
                    panic!("{what}: {:?}", stale[0].why);
                };
                assert!(
                    said.iter()
                        .any(|line| line.starts_with("bot-instructions: findings=")),
                    "{what}: the check's own words did not travel: {said:?}"
                );
            }
            Holds::Unchecked(words) => {
                assert_eq!(stale.len(), 1, "{what}: {stale:?}");
                assert_eq!(
                    stale[0].why,
                    Staleness::Unchecked(vec![words.to_owned()]),
                    "{what}"
                );
            }
        }
    }
}

/// The offer after a refresh that changed an unarmed package's doctrine.
/// The commit it used to offer is one `bot-instructions check --staged`,
/// the pre-commit lane, refuses; the offer now holds it. The setup the
/// hold offers renders the files, and the commit it then offers passes
/// that check.
///
/// Must-fail control: `commit_offer::stale` answering empty for a package
/// not set up here restores the old offer, and the first assertion fails.
#[test]
fn an_unarmed_doctrine_change_never_offers_the_commit_the_staged_check_refuses() {
    let fixture = enabled_fixture_with_arming(false);
    commit_fixture(&fixture.root);
    let mut generated = GeneratedPaths::default();
    generated.whole.insert(change_doctrine(&fixture.root));
    let rendered = bot_instructions::render(&fixture.env, &fixture.scope)
        .expect("an unarmed package is skipped");
    assert!(rendered.skipped().is_some(), "the unarmed render ran");
    rendered.add_to(&mut generated);

    let scan = offer_scan(&fixture, &generated);
    let stale = commit_offer::stale(
        &fixture.env,
        &fixture.scope,
        &scan,
        &generated,
        &scan.carried(),
        commit_offer::Deferred::default(),
    )
    .expect("the packages are asked");
    assert_eq!(
        stale.iter().map(|held| &held.why).collect::<Vec<_>>(),
        [&Staleness::NotSetUp],
        "the commit was offered over a package not set up here"
    );
    assert!(
        !staged_check_passes(&fixture.root, &scan.owned),
        "the premise failed: the old offer's commit passes the staged check"
    );

    kendex_core::repo_effects::arm(&fixture.scope, &stale[0].disclosure.declared)
        .expect("the setup the hold offers runs");
    bot_instructions::add_to_generated(&fixture.env, &fixture.scope, &mut generated)
        .expect("the setup's files join the offer");
    let scan = offer_scan(&fixture, &generated);
    let stale = commit_offer::stale(
        &fixture.env,
        &fixture.scope,
        &scan,
        &generated,
        &scan.carried(),
        commit_offer::Deferred::default(),
    )
    .expect("the packages are asked again");
    assert!(stale.is_empty(), "still held after the setup: {stale:?}");
    assert!(
        staged_check_passes(&fixture.root, &scan.owned),
        "the commit offered after the setup fails the staged check"
    );
}

/// A linked work tree of a repository whose main checkout set the package
/// up is not set up itself, and its skip line names the main checkout
/// rather than leaving the state unexplained.
#[test]
#[allow(clippy::unwrap_used)]
fn a_linked_work_tree_names_the_main_checkout_in_its_skip_line() {
    let fixture = enabled_fixture();
    commit_fixture(&fixture.root);
    let linked = fixture.root.parent().unwrap().join("linked");
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "second",
            linked.to_str().unwrap(),
        ],
    );
    let linked = linked.canonicalize().unwrap();
    record_install(
        &fixture.env,
        &linked,
        HarnessId::Codex,
        linked.join(CODEX_PACKAGE),
    );

    let rendered = bot_instructions::render(
        &fixture.env,
        &Scope::Project {
            root: linked.clone(),
        },
    )
    .expect("a package set up elsewhere is skipped here");

    assert_eq!(
        rendered.skipped().map(bot_instructions::Skipped::line),
        Some(format!(
            "github-repository-settings: render skipped in this work tree; it is set up in the main checkout at {}, and each work tree is set up on its own: use Set up on the github-repository-settings package page, then apply again",
            kendex_core::paths::slashed(&fixture.root)
        ))
    );
}

/// One way an input of the package's render can change while its
/// re-rendered files are carried.
enum Edit {
    Nothing,
    GainCodex,
    UnreadKey,
    DeleteManifest,
    DropSkillTree,
}

/// What was read of the project before the render.
enum Reading {
    /// Nothing: the offer was opened with no action behind it.
    Untaken,
    /// A reading taken over a hand edit to the manifest, which the action
    /// then writes.
    OverManifestEdit,
}

/// What the check over the commit holds it with.
enum OverCommit {
    Nothing,
    Split(&'static [&'static str]),
}

/// An armed fixture, committed, whose doctrine then changed and whose
/// package re-rendered after `edit`: the offer's scan, against what
/// `reading` read before the render, and the set it was read from. A
/// deleted manifest is deleted after the render, which reads it.
#[allow(clippy::unwrap_used, clippy::expect_used)]
fn edited_offer(
    what: &str,
    edit: &Edit,
    reading: &Reading,
) -> (Fixture, GeneratedPaths, commit_offer::Scan) {
    let fixture = enabled_fixture();
    if let Edit::GainCodex = edit {
        let tracked = fixture.root.join(".codex/skills/local/SKILL.md");
        fs::create_dir_all(tracked.parent().unwrap()).unwrap();
        fs::write(&tracked, "x\n").unwrap();
        git(&fixture.root, &["add", "-A"]);
    }
    commit_fixture(&fixture.root);
    let manifest = fixture.root.join("kendex.toml");
    let before = match reading {
        Reading::Untaken => Before::Untaken,
        Reading::OverManifestEdit => {
            let text = fs::read_to_string(&manifest).unwrap();
            fs::write(&manifest, format!("# mine\n{text}")).unwrap();
            Before::read(
                &fixture.scope,
                &GeneratedPaths::default(),
                [manifest.clone()],
            )
        }
    };
    let mut generated = GeneratedPaths::default();
    generated.whole.insert(change_doctrine(&fixture.root));
    let replace = |path: &str, from: &str, to: &str| {
        let path = fixture.root.join(path);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{what}: {from:?}");
        fs::write(&path, text.replacen(from, to, 1)).unwrap();
    };
    match edit {
        Edit::Nothing | Edit::DeleteManifest => {}
        Edit::GainCodex => replace(
            "kendex.toml",
            "harnesses = [\"claude\"]\n",
            "harnesses = [\"claude\", \"codex\"]\n",
        ),
        Edit::UnreadKey => replace(
            "kendex.toml",
            "[skills.dev]\nsource = \"local\"\n",
            "[skills.dev]\nsource = \"elsewhere\"\n",
        ),
        Edit::DropSkillTree => replace(
            ".kendex-generated.json",
            "\".agents/skills/dev/SKILL.md\",",
            "",
        ),
    }
    bot_instructions::render(&fixture.env, &fixture.scope)
        .expect("the armed package renders")
        .add_to(&mut generated);
    if let Edit::DeleteManifest = edit {
        fs::remove_file(&manifest).unwrap();
    }
    let scan = commit_offer::scan(&fixture.scope, &generated, &before)
        .expect("the offer reads the project")
        .expect("the project has changes kendex owns");
    (fixture, generated, scan)
}

/// A set-up package that declares a staged checker is judged by it, run
/// against the index the commit would hand the pre-commit chain: it
/// passes, and the commit is offered whatever the working tree says. One
/// row per way an input can be left behind while the package's re-rendered
/// files are carried: a pending doctrine change
/// outside the commit, `[install] harnesses` gaining a harness whose render
/// root holds a tracked tree, a manifest key the render does not read, the
/// manifest deleted, which fails the working-tree check and passes the one
/// over the commit, and the inventory dropping a skill tree. The manifest
/// a harness joined is named left out where no reading was taken, and
/// where the action wrote it over a hand edit, and carried in a third row;
/// the inventory is carried in one row and left out in another, where it
/// is named. Every row leaves the repository's own index as it found it
/// and no candidate index behind.
#[test]
#[allow(
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "one table: each row an edit, what was read before it and what the commit carries"
)]
fn a_commit_is_held_only_where_the_check_over_it_fails() {
    /// Which changed paths the commit carries.
    enum Carries<'a> {
        /// Every changed path kendex owns whole.
        Owned,
        /// Those, but for this one.
        AllBut(&'a str),
        /// Those and the manifest.
        AndTheManifest,
    }
    let doctrine = format!("{CODEX_PACKAGE}/SKILL.md");
    let inventory = ".kendex-generated.json";
    let rows = [
        (
            "the doctrine left out of the commit",
            Reading::Untaken,
            Edit::Nothing,
            Carries::AllBut(doctrine.as_str()),
            OverCommit::Split(&[".agents/skills/github-repository-settings/SKILL.md"]),
        ),
        (
            "every pending change, the doctrine included",
            Reading::Untaken,
            Edit::Nothing,
            Carries::Owned,
            OverCommit::Nothing,
        ),
        (
            "harnesses gains codex over a tracked .codex/skills tree",
            Reading::Untaken,
            Edit::GainCodex,
            Carries::Owned,
            OverCommit::Split(&["kendex.toml"]),
        ),
        (
            "harnesses gains codex over a manifest holding a hand edit",
            Reading::OverManifestEdit,
            Edit::GainCodex,
            Carries::Owned,
            OverCommit::Split(&["kendex.toml"]),
        ),
        (
            "harnesses gains codex, the manifest carried",
            Reading::Untaken,
            Edit::GainCodex,
            Carries::AndTheManifest,
            OverCommit::Nothing,
        ),
        (
            "a manifest key the render does not read",
            Reading::Untaken,
            Edit::UnreadKey,
            Carries::Owned,
            OverCommit::Nothing,
        ),
        (
            "the manifest deleted",
            Reading::Untaken,
            Edit::DeleteManifest,
            Carries::Owned,
            OverCommit::Nothing,
        ),
        (
            "the inventory drops a skill tree, left out of the commit",
            Reading::Untaken,
            Edit::DropSkillTree,
            Carries::AllBut(inventory),
            OverCommit::Split(&[".kendex-generated.json"]),
        ),
        (
            "the inventory drops a skill tree, carried",
            Reading::Untaken,
            Edit::DropSkillTree,
            Carries::Owned,
            OverCommit::Nothing,
        ),
    ];
    for (what, reading, edit, carries, holds) in rows {
        let (fixture, generated, scan) = edited_offer(what, &edit, &reading);
        let mut carried = scan.carried();
        assert!(carried.len() > 1, "{what}: the render changed nothing");
        match carries {
            Carries::Owned => {}
            Carries::AllBut(left) => assert!(carried.remove(left), "{what}: {left} did not change"),
            Carries::AndTheManifest => {
                carried.insert("kendex.toml".to_owned());
            }
        }
        let git_dir = fixture.root.join(".git");
        let index_before = fs::read(git_dir.join("index")).unwrap();

        let stale = commit_offer::stale(
            &fixture.env,
            &fixture.scope,
            &scan,
            &generated,
            &carried,
            commit_offer::Deferred::default(),
        )
        .expect("the packages are asked");

        assert!(
            fs::read(git_dir.join("index")).unwrap() == index_before,
            "{what}: the repository's index changed"
        );
        let behind: Vec<String> = fs::read_dir(&git_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("kendex-candidate-"))
            .collect();
        assert!(behind.is_empty(), "{what}: left behind {behind:?}");
        let got: Vec<&Staleness> = stale.iter().map(|held| &held.why).collect();
        let findings = |said: &[String]| {
            said.iter()
                .any(|line| line.starts_with("bot-instructions: findings="))
        };
        match (holds, got.as_slice()) {
            (OverCommit::Nothing, []) => {}
            (OverCommit::Split(want), [Staleness::Split { left, said }]) => {
                assert_eq!(left, want, "{what}");
                assert!(findings(said), "{what}: the check's words: {said:?}");
            }
            (_, got) => panic!("{what}: {got:?}"),
        }
    }
}
