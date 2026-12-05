//! Jarvis refresh in the README's assistant home: catalog files update,
//! user files retain their bytes, and an edited render is held.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kendex_core::source_read::NOT_RENDERED;

use super::deps_cli::tree;
use super::verify_records::{commit, git, kendex, repository, said, write};
use crate::test_util::rooted;

/// Copies the files under `package` that Git does not ignore into
/// `dest`. Tracked and new untracked files are both copied, so a
/// file the change under test adds is in the fixture; a cache a script run
/// left in the checkout, `scripts/__pycache__` say, is not, since the
/// render omits it and the fixture catalog would then hold what the render
/// cannot.
#[allow(clippy::unwrap_used)]
fn copy_unignored(package: &Path, dest: &Path) {
    let listed = git(
        package,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    );
    for relative in listed.split('\0').filter(|name| !name.is_empty()) {
        let source = package.join(relative);
        let kind = match fs::symlink_metadata(&source) {
            Ok(meta) => meta.file_type(),
            // Listed from the index, deleted in the working tree under test.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read {relative}: {error}"),
        };
        assert!(kind.is_file(), "Jarvis fixture requires regular files");
        let target = dest.join(relative);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, fs::read(source).unwrap()).unwrap();
    }
}

/// The references the fixture writes into its catalog copy for the release
/// to edit and to remove. They hold the fixture's own text, so the release
/// stands whatever the live Jarvis references say or are named.
const EDITED: &str = "references/fixture-notes.md";
const RETIRED: &str = "references/fixture-retired.md";

#[allow(clippy::unwrap_used)]
fn installed(home: &Path) -> (PathBuf, PathBuf, String) {
    let catalog = home.join("catalog");
    let project = home.join("assistant");
    let jarvis = crate::test_util::checkout_root().join("skills/jarvis");
    let agents = crate::test_util::checkout_root().join("agents");
    copy_unignored(&jarvis, &catalog.join("skills/jarvis"));
    write(
        &catalog.join("skills/jarvis").join(EDITED),
        "# Notes\nKeep notes in the assistant home.\n",
    );
    write(
        &catalog.join("skills/jarvis").join(RETIRED),
        "# Retired\nThe next release removes this reference.\n",
    );
    for name in [
        "cpa",
        "legal",
        "operator",
        "auditor",
        "researcher",
        "scout",
        "reviewer-arch",
    ] {
        let file = format!("{name}.md");
        let text = fs::read_to_string(agents.join(&file)).unwrap();
        write(&catalog.join("agents").join(file), &text);
    }
    write(&catalog.join("kendex.toml"), "is_source_catalog = true\n");
    repository(&catalog);
    commit(&catalog, "Jarvis N");
    write(
        &project.join("kendex.toml"),
        "schema = 8\n[sources.own]\npath = \".\"\n[install]\nharnesses = [\"codex\"]\nmethod = \"copy\"\n[agents.operator]\nsource = \"own\"\n",
    );
    write(
        &project.join("agents/operator.md"),
        "---\nname: operator\ndescription: private operator\n---\nUse my private account procedure.\n",
    );
    repository(&project);
    let added = kendex(
        home,
        &project,
        &[
            "add",
            catalog.to_str().unwrap(),
            "--skill",
            "jarvis",
            "--harness",
            "codex",
            "--yes",
        ],
    );
    assert!(added.status.success(), "{}", said(&added));
    commit(&project, "installed Jarvis N");
    (catalog, project, said(&added))
}

fn user_files(project: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut before = BTreeMap::new();
    for (path, text) in [
        ("AGENTS.md", "# My instructions\nAsk before a payment.\n"),
        (
            "skills/own/my-task/SKILL.md",
            "---\nname: my-task\ndescription: my task\n---\nUse my task procedure.\n",
        ),
        ("memory/preferences.md", "# Preferences\nUse plain text.\n"),
        ("state/handoff.md", "# Handoff\nThe invoice is pending.\n"),
        (
            "state/archive/previous.md",
            "# Previous handoff\nThe booking is complete.\n",
        ),
    ] {
        write(&project.join(path), text);
        before.insert(PathBuf::from(path), text.as_bytes().to_vec());
    }
    before
}

#[allow(clippy::unwrap_used)]
fn assert_user_files(project: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) {
    for (path, bytes) in before {
        assert!(
            fs::read(project.join(path)).unwrap() == *bytes,
            "user file changed: {}",
            path.display()
        );
    }
}

#[allow(clippy::unwrap_used)]
/// The tree a copy installs from the catalog: its rendered files, with
/// SKILL.md as the install wrote it, `skill_file`, since a copy's SKILL.md
/// carries the installed key set rather than the catalog's frontmatter.
fn catalog_render(catalog: &Path, skill_file: &[u8]) -> Vec<(String, Vec<u8>)> {
    tree(&catalog.join("skills/jarvis"))
        .into_iter()
        .filter(|(entry, _)| {
            let (_, relative) = entry.split_once(':').unwrap();
            !NOT_RENDERED
                .iter()
                .any(|name| Path::new(relative).starts_with(name))
        })
        .map(|(entry, bytes)| match entry == "file:SKILL.md" {
            true => (entry, skill_file.to_vec()),
            false => (entry, bytes),
        })
        .collect()
}

/// The installed SKILL.md, which carries the catalog's own body after its
/// frontmatter.
#[allow(clippy::unwrap_used)]
fn installed_skill_file(catalog: &Path, render: &Path) -> Vec<u8> {
    let installed = fs::read_to_string(render.join("SKILL.md")).unwrap();
    let authored = fs::read_to_string(catalog.join("skills/jarvis/SKILL.md")).unwrap();
    let (_, body) = kendex_core::frontmatter::split(&authored).unwrap();
    let (_, installed_body) = kendex_core::frontmatter::split(&installed).unwrap();
    assert_eq!(installed_body, body);
    installed.into_bytes()
}

#[allow(clippy::unwrap_used)]
fn release(catalog: &Path) {
    let jarvis = catalog.join("skills/jarvis");
    let text = fs::read_to_string(jarvis.join(EDITED)).unwrap();
    write(
        &jarvis.join(EDITED),
        &format!("{text}\nKeep personal notes in memory/.\n"),
    );
    write(
        &jarvis.join("references/update.md"),
        "# Update\nRead the release notes.\n",
    );
    fs::remove_file(jarvis.join(RETIRED)).unwrap();
    commit(catalog, "Jarvis N+1");
}

#[test]
#[allow(clippy::unwrap_used)]
fn the_fixture_copy_leaves_out_what_git_ignores() {
    let tmp = tempfile::tempdir().unwrap();
    let root = rooted(&tmp);
    let checkout = root.join("checkout");
    write(&checkout.join(".gitignore"), "__pycache__/\n");
    write(&checkout.join("skills/jarvis/SKILL.md"), "# Jarvis\n");
    repository(&checkout);
    commit(&checkout, "Jarvis");
    write(
        &checkout.join("skills/jarvis/scripts/added"),
        "new in the change under test\n",
    );
    write(
        &checkout.join("skills/jarvis/scripts/__pycache__/x.pyc"),
        "bytecode\n",
    );
    // The whole-directory read this copy replaces reaches the cache.
    assert!(
        tree(&checkout.join("skills/jarvis"))
            .iter()
            .any(|(entry, _)| entry == "file:scripts/__pycache__/x.pyc")
    );
    let catalog = root.join("catalog");
    let jarvis = checkout.join("skills/jarvis");
    copy_unignored(&jarvis, &catalog.join("skills/jarvis"));
    assert_eq!(
        tree(&catalog.join("skills/jarvis")),
        vec![
            ("dir:scripts".to_owned(), Vec::new()),
            ("file:SKILL.md".to_owned(), b"# Jarvis\n".to_vec()),
            (
                "file:scripts/added".to_owned(),
                b"new in the change under test\n".to_vec()
            ),
        ]
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn refresh_updates_jarvis_and_preserves_the_assistant_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let (catalog, project, install_output) = installed(&home);
    println!("Install with private operator:\n{install_output}");
    let before = user_files(&project);
    let render = project.join(".agents/skills/jarvis");
    let skill_file = installed_skill_file(&catalog, &render);
    assert_eq!(tree(&render), catalog_render(&catalog, &skill_file));
    release(&catalog);
    let refreshed = kendex(
        &home,
        &project,
        &["refresh", "--yes", "--leave", "--verbose"],
    );
    assert!(refreshed.status.success(), "{}", said(&refreshed));
    println!("Jarvis refresh:\n{}", said(&refreshed));
    // The release leaves SKILL.md as it was, so its installed form is too.
    assert_eq!(tree(&render), catalog_render(&catalog, &skill_file));
    assert!(!project.join("skills/base").exists());
    assert_user_files(&project, &before);
    let verified = kendex(&home, &project, &["verify"]);
    assert!(verified.status.success(), "{}", said(&verified));
    let record = kendex_core::lock::load(&project.join(".kendex-lock.json")).unwrap();
    assert_eq!(record.entries["agent:operator:codex"].source_repo, ".");
    assert!(
        fs::read_to_string(project.join(".codex/agents/operator.toml"))
            .unwrap()
            .contains("Use my private account procedure.")
    );

    // The same byte check must reject a refresh that rewrites user instructions.
    write(
        &project.join("AGENTS.md"),
        "Rewritten by a defective refresh.\n",
    );
    assert!(std::panic::catch_unwind(|| assert_user_files(&project, &before)).is_err());
    fs::write(project.join("AGENTS.md"), &before[Path::new("AGENTS.md")]).unwrap();
}

#[test]
#[allow(clippy::unwrap_used)]
fn refresh_holds_and_names_an_edited_jarvis_render() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let (catalog, project, install_output) = installed(&home);
    println!("Install with private operator:\n{install_output}");
    let before = user_files(&project);
    let render = project.join(".agents/skills/jarvis");
    write(&render.join(EDITED), "My edited Jarvis instructions.\n");
    let edited = tree(&render);
    let record = fs::read(project.join(".kendex-lock.json")).unwrap();
    release(&catalog);
    let refreshed = kendex(&home, &project, &["refresh", "--yes", "--leave"]);
    assert!(refreshed.status.success(), "{}", said(&refreshed));
    let output = said(&refreshed);
    println!("Edited Jarvis refresh:\n{output}");
    assert!(output.contains("jarvis"), "the held package is named");
    assert_eq!(tree(&render), edited);
    assert_eq!(fs::read(project.join(".kendex-lock.json")).unwrap(), record);
    assert_user_files(&project, &before);
    assert!(!project.join("skills/base").exists());
}
