//! Reading a catalog through the sealed door: what it lets through, what
//! it refuses, and where the bounds fall.

use super::*;

#[cfg(unix)]
#[test]
fn a_project_below_a_search_only_ancestor_can_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = crate::paths::canonical(tmp.path()).unwrap();
    let ancestor = root.join("ancestor");
    let project = ancestor.join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("SKILL.md"), b"installed").unwrap();
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o100)).unwrap();
    let captured =
        HeldDirectory::open(&project).and_then(|directory| directory.read(Path::new("SKILL.md")));
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(captured.unwrap().unwrap(), b"installed");
}

#[test]
fn a_replaced_package_path_cannot_redirect_a_held_read() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = crate::paths::canonical(tmp.path()).expect("canonical tempdir");
    std::fs::create_dir(root.join("package")).expect("package directory");
    std::fs::write(root.join("package/SKILL.md"), "original").expect("original declaration");
    let project = HeldDirectory::open(&root).expect("project");
    let package = project.directory(Path::new("package")).unwrap().unwrap();

    let renamed = std::fs::rename(root.join("package"), root.join("old-package"));
    #[cfg(windows)]
    if let Err(error) = &renamed {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
        assert!(
            matches!(error.raw_os_error(), Some(code) if code == ERROR_ACCESS_DENIED as i32 || code == ERROR_SHARING_VIOLATION as i32)
        );
        assert_eq!(
            package.read(Path::new("SKILL.md")).unwrap().unwrap(),
            b"original"
        );
        return;
    }
    renamed.expect("replace package path");
    std::fs::create_dir(root.join("package")).expect("replacement package");
    std::fs::write(root.join("package/SKILL.md"), "replacement").expect("replacement declaration");
    assert_eq!(
        package.read(Path::new("SKILL.md")).unwrap().unwrap(),
        b"original"
    );
}

#[cfg(any(unix, windows))]
#[test]
fn a_held_reader_refuses_links_instead_of_treating_them_as_absent() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = crate::paths::canonical(tmp.path()).expect("canonical tempdir");
    std::fs::create_dir(root.join("package")).unwrap();
    std::fs::create_dir(root.join("outside")).unwrap();
    std::fs::write(root.join("outside/SKILL.md"), "outside bytes").unwrap();
    let linked_file = root.join("package/SKILL.md");
    let linked_dir = root.join("package/schemas");
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(root.join("outside/SKILL.md"), &linked_file).unwrap();
        symlink(root.join("outside"), &linked_dir).unwrap();
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        use windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;
        if let Err(error) = symlink_file(root.join("outside/SKILL.md"), &linked_file) {
            assert_eq!(error.raw_os_error(), Some(ERROR_PRIVILEGE_NOT_HELD as i32));
            return;
        }
        symlink_dir(root.join("outside"), &linked_dir).unwrap();
    }
    let project = HeldDirectory::open(&root).unwrap();
    let package = project.directory(Path::new("package")).unwrap().unwrap();
    for (relative, link) in [("SKILL.md", linked_file), ("schemas/SKILL.md", linked_dir)] {
        assert!(matches!(
            package.read(Path::new(relative)),
            Err(CoreError::SourceEscape { path, .. } | CoreError::Io { path, .. }) if path == link
        ));
    }
}

fn fixture() -> (tempfile::TempDir, SealedSource) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("catalog");
    std::fs::create_dir_all(root.join("skills/gh")).expect("mkdir");
    std::fs::write(root.join("skills/gh/SKILL.md"), "---\nname: gh\n---\n").expect("write");
    std::fs::write(tmp.path().join("secret.txt"), "host secret").expect("write");
    let sealed = SealedSource::open(&root).expect("open");
    (tmp, sealed)
}

#[test]
fn reads_inside_the_root() {
    let (_tmp, sealed) = fixture();
    let inside = sealed.root().join("skills/gh/SKILL.md");
    assert!(sealed.is_file(&inside));
    assert_eq!(
        sealed.read_to_string(&inside).unwrap(),
        "---\nname: gh\n---\n"
    );
}

#[test]
fn directory_identity_keeps_canonical_directories_and_refuses_non_directories() {
    let (_tmp, sealed) = fixture();
    for relative in ["", "skills/gh"] {
        let path = sealed.root().join(relative);
        assert_eq!(sealed.directory_identity(&path).expect("identity"), path);
    }
    let file = sealed.root().join("skills/gh/SKILL.md");
    assert!(
        matches!(sealed.directory_identity(&file), Err(CoreError::SourceEscape { path, .. }) if path == file)
    );
    let missing = sealed.root().join("missing");
    assert!(
        matches!(sealed.directory_identity(&missing), Err(CoreError::Io { path, .. }) if path == missing)
    );
    #[cfg(unix)]
    {
        let link = sealed.root().join("linked");
        std::os::unix::fs::symlink(sealed.root().join("skills/gh"), &link).expect("symlink");
        assert!(
            matches!(sealed.directory_identity(&link), Err(CoreError::SourceEscape { path, .. }) if path == link)
        );
    }
}

/// The bound is a ceiling, not a wall one short of it: a directory
/// holding exactly the limit is inside it and must still read. The entry
/// after that is the row below.
#[test]
fn the_directory_bound_admits_exactly_the_limit() {
    let (_tmp, sealed) = fixture();
    let dir = sealed.root().join("many");
    std::fs::create_dir_all(&dir).expect("mkdir");
    for n in 0..MAX_DIR_ENTRIES {
        std::fs::write(dir.join(format!("f{n}")), "x").expect("write");
    }
    assert_eq!(sealed.entries(&dir).expect("list").len(), MAX_DIR_ENTRIES);
}

/// One row per read the sealed door refuses, each a `SourceEscape` naming
/// the path it stopped at and the reason only that arm gives. A path
/// outside the root and a dotted path climbing out of it; a link, through
/// every read path (a file read, a collected tree, a hashed tree) and as a
/// directory that would recurse forever; a tree nesting past the depth
/// bound; and a directory one entry past the entry bound, which is a
/// refusal to do the work — the whole answer, not one row a listing can
/// go on without. Where the refused path is a file the collapsed reading
/// answers no for it too. The link rows run where a test can make a link
/// without a privilege.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one table: eight escapes refused by one seal, each row a read of its own"
)]
fn every_escape_is_refused_naming_the_path_and_the_reason() {
    /// The refused call, the path the refusal names, and its reason.
    type Act = fn(&Path, &SealedSource) -> (Result<()>, PathBuf, String);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut rows: Vec<(&str, bool, Act)> = vec![
        ("a path outside the root", true, |tmp, sealed| {
            let outside = tmp.join("secret.txt");
            (
                sealed.read(&outside).map(drop),
                outside,
                "outside the source root".to_owned(),
            )
        }),
        ("a dotted path climbing out", true, |_, sealed| {
            let dotted = sealed.root().join("skills/../../secret.txt");
            (
                sealed.read(&dotted).map(drop),
                dotted,
                "path traversal in a catalog path".to_owned(),
            )
        }),
        ("a tree deeper than the bound", false, |_, sealed| {
            let deep = sealed.root().join("skills/deep");
            let mut nested = deep.clone();
            let mut past = deep.clone();
            for level in 0..(MAX_TREE_DEPTH + 2) {
                nested = nested.join("d");
                if level <= MAX_TREE_DEPTH {
                    past = past.join("d");
                }
            }
            std::fs::create_dir_all(&nested).expect("mkdir");
            std::fs::write(nested.join("f"), "x").expect("write");
            (
                sealed.collect_tree(&deep, &[]).map(drop),
                past,
                format!("catalog tree nests deeper than {MAX_TREE_DEPTH} levels"),
            )
        }),
        (
            "a directory one entry past the bound",
            false,
            |_, sealed| {
                let dir = sealed.root().join("many");
                std::fs::create_dir_all(&dir).expect("mkdir");
                for n in 0..=MAX_DIR_ENTRIES {
                    std::fs::write(dir.join(format!("f{n}")), "x").expect("write");
                }
                (
                    sealed.entries(&dir).map(drop),
                    dir,
                    format!("more than {MAX_DIR_ENTRIES} entries in one catalog directory"),
                )
            },
        ),
    ];
    #[cfg(unix)]
    {
        rows.extend([
            (
                "a link read as a file",
                true,
                (|tmp, sealed| {
                    let leak = sealed.root().join("skills/gh/leak.md");
                    std::os::unix::fs::symlink(tmp.join("secret.txt"), &leak).expect("symlink");
                    (
                        sealed.read(&leak).map(drop),
                        leak,
                        "symlink in a catalog — refusing to read through it".to_owned(),
                    )
                }) as Act,
            ),
            ("a link inside a collected tree", false, |tmp, sealed| {
                let leak = sealed.root().join("skills/gh/leak.md");
                std::os::unix::fs::symlink(tmp.join("secret.txt"), &leak).expect("symlink");
                (
                    sealed
                        .collect_tree(&sealed.root().join("skills/gh"), &[])
                        .map(drop),
                    leak,
                    "symlink in a catalog — refusing to read through it".to_owned(),
                )
            }),
            ("a link inside a hashed tree", false, |tmp, sealed| {
                let leak = sealed.root().join("skills/gh/leak.md");
                std::os::unix::fs::symlink(tmp.join("secret.txt"), &leak).expect("symlink");
                (
                    sealed.hash_tree(&sealed.root().join("skills/gh")).map(drop),
                    leak,
                    "symlink in a catalog — refusing to read through it".to_owned(),
                )
            }),
            ("a link that would recurse forever", false, |_, sealed| {
                let looped = sealed.root().join("skills/gh/loop");
                std::os::unix::fs::symlink(sealed.root(), &looped).expect("symlink");
                (
                    sealed.collect_tree(sealed.root(), &[]).map(drop),
                    looped,
                    "symlink in a catalog — refusing to read through it".to_owned(),
                )
            }),
        ]);
    }

    for (label, not_a_file, act) in rows {
        let (tmp, sealed) = fixture();
        let (refused, at, why) = act(tmp.path(), &sealed);
        match refused {
            Err(CoreError::SourceEscape { path, reason }) => {
                assert_eq!(path, at, "{label}");
                assert_eq!(reason, why, "{label}");
            }
            other => panic!("{label}: expected a refused read, got {other:?}"),
        }
        if not_a_file {
            assert!(!sealed.is_file(&at), "{label}");
        }
    }
}

/// A skill that is the whole repository excludes VCS internals and
/// dependency dirs — the same bytes render, browse safety, and catalog
/// check must all agree on. A `.git/config` carrying credentials must
/// never reach the installed tree.
#[test]
fn a_repo_root_skill_excludes_vcs_and_dependency_dirs() {
    let (_tmp, sealed) = fixture();
    std::fs::create_dir_all(sealed.root().join(".git")).expect("mkdir");
    std::fs::write(sealed.root().join(".git/config"), "token").expect("write");
    std::fs::create_dir_all(sealed.root().join("node_modules/dep")).expect("mkdir");
    std::fs::write(sealed.root().join("node_modules/dep/i.js"), "x").expect("write");
    std::fs::write(sealed.root().join("SKILL.md"), "# skill").expect("write");

    let files = sealed.collect_skill_tree(sealed.root()).expect("tree");
    let names: Vec<_> = files
        .iter()
        .map(|(p, _)| p.to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"SKILL.md".to_owned()));
    assert!(!names.iter().any(|n| n.starts_with(".git/")));
    assert!(!names.iter().any(|n| n.starts_with("node_modules/")));
}

#[test]
fn a_nested_skill_excludes_tool_caches_but_keeps_authored_build_dirs() {
    let (_tmp, sealed) = fixture();
    let dir = sealed.root().join("skills/gh");
    let helper = PathBuf::from("build/dist/target/helper.py");
    std::fs::create_dir_all(dir.join(helper.parent().unwrap())).expect("mkdir");
    std::fs::write(dir.join(&helper), "pass").expect("write");
    std::fs::write(dir.join("SKILL.md"), "# gh").expect("write");

    let files = sealed.collect_skill_tree(&dir).expect("tree");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0], (PathBuf::from("SKILL.md"), b"# gh".to_vec()));
    assert_eq!(files[1], (helper, b"pass".to_vec()));
    for cache in ["scripts/__pycache__", "scripts/.pytest_cache"] {
        std::fs::create_dir_all(dir.join(cache)).expect("mkdir");
        std::fs::write(dir.join(cache).join("x.pyc"), "cache").expect("write");
        assert_eq!(sealed.collect_skill_tree(&dir).expect("tree"), files);
    }
}

/// A skill that ships a crate built in place is read without the build
/// tool's output, found by the tag the tool left at its top, wherever in
/// the tree it sits: a binary past the file bound there no longer makes
/// the skill unreadable. The rule reads the tag, not the name: a sibling
/// directory without one is content, and so is one whose `CACHEDIR.TAG`
/// lacks the specification's signature, that file included.
#[test]
fn a_nested_skill_leaves_out_tagged_build_output_and_keeps_untagged_siblings() {
    let (_tmp, sealed) = fixture();
    let dir = sealed.root().join("skills/gh");
    for rel in [
        "x/target/debug",
        "x/notes/target",
        "x/out",
        "x/target/debug/deps",
    ] {
        std::fs::create_dir_all(dir.join(rel)).expect("mkdir");
    }
    std::fs::write(dir.join("SKILL.md"), "# gh").expect("write");
    std::fs::write(dir.join("x/notes/target/plan.md"), "authored").expect("write");
    std::fs::write(dir.join("x/out/CACHEDIR.TAG"), "a file by that name").expect("write");
    std::fs::write(dir.join("x/out/data.txt"), "kept").expect("write");
    std::fs::write(dir.join("x/target/debug/deps/lib.rlib"), "built").expect("write");
    std::fs::File::create(dir.join("x/target/debug/gh"))
        .expect("create")
        .set_len(MAX_FILE_BYTES + 1)
        .expect("oversized build output");
    let content = |files: Vec<(PathBuf, Vec<u8>)>| -> Vec<String> {
        files
            .into_iter()
            .map(|(p, _)| crate::paths::slashed(&p))
            .collect()
    };

    // The bound the untagged tree reaches: the oversized binary refuses
    // the whole skill.
    assert!(matches!(
        sealed.collect_skill_tree(&dir),
        Err(CoreError::SourceEscape { path, .. }) if path == dir.join("x/target/debug/gh")
    ));

    std::fs::write(
        dir.join("x/target").join(CACHE_TAG),
        format!(
            "{}\n# This file is a cache directory tag created by cargo.\n",
            String::from_utf8_lossy(CACHE_TAG_SIGNATURE)
        ),
    )
    .expect("write");
    let whole = content(sealed.collect_skill_tree(&dir).expect("tree"));
    assert_eq!(
        whole,
        [
            "SKILL.md",
            "x/notes/target/plan.md",
            "x/out/CACHEDIR.TAG",
            "x/out/data.txt",
        ]
    );
    match sealed.rendered_item(ItemKind::Skill, &dir).expect("render") {
        ItemBytes::Tree(files) => assert_eq!(content(files), whole),
        ItemBytes::File(_) => panic!("a directory read as one file"),
    }
}

/// A render leaves out the package's own tests, evaluation sets and
/// maintainer notes, and only at the skill's top level: a template or an
/// example that carries one of those names deeper in the tree is content.
/// The whole tree, which a copy of the package keeps, still holds them, and
/// so does an install of any directory that is not a skill.
#[test]
fn a_rendered_skill_tree_leaves_out_top_level_tests_evals_and_development_notes() {
    let (_tmp, sealed) = fixture();
    let dir = sealed.root().join("skills/gh");
    let paths = [
        "DEVELOPMENT.md",
        "evals/cases.json",
        "examples/app/tests/case.ice",
        "scripts/run.sh",
        "templates/DEVELOPMENT.md",
        "tests/lib/fixture.sh",
        "tests/run.test.sh",
    ];
    for rel in paths {
        std::fs::create_dir_all(dir.join(rel).parent().unwrap()).expect("mkdir");
        std::fs::write(dir.join(rel), rel).expect("write");
    }
    let names = |files: Vec<(PathBuf, Vec<u8>)>| -> Vec<String> {
        files
            .into_iter()
            .map(|(p, _)| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .collect()
    };

    let installed = |kind: ItemKind| match sealed.rendered_item(kind, &dir).expect("tree") {
        ItemBytes::Tree(files) => names(files),
        ItemBytes::File(_) => panic!("a directory read as one file"),
    };

    assert_eq!(
        installed(ItemKind::Skill),
        [
            "SKILL.md",
            "examples/app/tests/case.ice",
            "scripts/run.sh",
            "templates/DEVELOPMENT.md",
        ]
    );
    let whole = names(sealed.collect_skill_tree(&dir).expect("tree"));
    assert_eq!(whole.len(), paths.len() + 1);
    for rel in paths {
        assert!(whole.contains(&rel.to_owned()), "{rel} left the whole tree");
    }
    assert_eq!(installed(ItemKind::PiExtension), whole);
    let file = dir.join("SKILL.md");
    assert_eq!(
        sealed.rendered_item(ItemKind::Skill, &file).expect("file"),
        ItemBytes::File(b"---\nname: gh\n---\n".to_vec())
    );
}

#[test]
fn skipped_names_are_pruned_from_trees() {
    let (_tmp, sealed) = fixture();
    let pkg = sealed.root().join("pkg");
    std::fs::create_dir_all(pkg.join("node_modules/dep")).expect("mkdir");
    std::fs::write(pkg.join("node_modules/dep/i.js"), "x").expect("write");
    std::fs::write(pkg.join("index.js"), "y").expect("write");
    let files = sealed.collect_tree(&pkg, &["node_modules"]).expect("tree");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, PathBuf::from("index.js"));
}

/// The boolean reading a listing draws rows from: a directory it cannot
/// traverse answers no, because it cannot draw what it cannot read either
/// way. Anything deciding what a write would destroy asks
/// [`crate::fs::entry`], where that refusal survives.
#[test]
fn the_collapsed_reading_answers_no_where_it_cannot_tell() {
    let (_tmp, sealed) = fixture();
    let file = sealed.root().join("skills/gh/SKILL.md");
    let dir = sealed.root().join("skills/gh");
    assert!(sealed.is_file(&file));
    assert!(!sealed.is_dir(&file));
    assert!(sealed.is_dir(&dir));
    assert!(!sealed.is_file(&dir));
    assert!(!sealed.is_file(&dir.join("nowhere")));

    // Absent said the other way, which only the three-valued reading can
    // tell from a refusal: a name built under a plain file, which is what
    // a probe for `<entry>/SKILL.md` reads whenever the entry beside an
    // item is an ordinary file.
    assert!(
        crate::fs::entry(&file.join("SKILL.md"))
            .expect("probe")
            .is_none()
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        // Root traverses any directory whatever its mode, so there the
        // denial under test does not exist and the file is simply there.
        let denied = std::fs::metadata(&file).is_err();
        let collapsed = sealed.is_file(&file);
        let kept = crate::fs::entry(&file);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        match denied {
            true => {
                assert!(!collapsed, "the tolerant reading answers no");
                assert!(matches!(kept, Err(CoreError::Io { .. })), "{kept:?}");
            }
            false => {
                assert!(collapsed);
                assert!(kept.expect("probe").is_some());
            }
        }
    }
}

/// The two spellings of one root reach one citation.
///
/// A source opened through a symlinked parent — which is every standard
/// temp location on macOS, through `/var` — canonicalizes its root while
/// callers keep building paths from the spelling they were handed. Both
/// have to name the same catalog file, or a plan preview cites an
/// absolute host path where it means `skills/gh/SKILL.md`.
#[cfg(unix)]
#[test]
fn a_catalog_path_is_the_same_under_either_root_spelling() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let real = tmp.path().join("real");
    std::fs::create_dir_all(real.join("skills/gh")).expect("mkdir");
    std::fs::write(real.join("skills/gh/SKILL.md"), "---\nname: gh\n---\n").expect("write");
    let linked = tmp.path().join("linked");
    std::os::unix::fs::symlink(&real, &linked).expect("symlink");

    let sealed = SealedSource::open(&linked).expect("open");
    assert_eq!(
        sealed.catalog_path(&linked.join("skills/gh/SKILL.md")),
        "skills/gh/SKILL.md",
        "the spelling the caller was handed"
    );
    assert_eq!(
        sealed.catalog_path(&sealed.root().join("skills/gh/SKILL.md")),
        "skills/gh/SKILL.md",
        "the canonical spelling open() resolved to"
    );
}

/// `tools/guard`'s render rule owes no render for the top-level entries a
/// render leaves out; its copy of the list is held to [`NOT_RENDERED`] both
/// ways, so a name added on one side alone reds here.
#[test]
fn guard_not_rendered_is_the_render_list() {
    let guard =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/guard"))
            .expect("tools/guard is readable");
    let listed = guard
        .lines()
        .find_map(|line| line.strip_prefix("not_rendered='"))
        .and_then(|rest| rest.strip_suffix('\''))
        .expect("tools/guard declares not_rendered as one quoted line");
    let guard_names: std::collections::BTreeSet<&str> = listed.split(' ').collect();
    assert!(
        guard_names.len() >= 2,
        "the not_rendered reader found {guard_names:?}; the reader is broken"
    );
    assert_eq!(guard_names, NOT_RENDERED.into_iter().collect());
}
