//! Whose item an accepted finding is honoured for, on every path that
//! scores: the preview of a catalog, the plan, and the audit over what is
//! installed. One kendex package with an accepted finding, served from
//! kendex's own repository and from a fork holding the same bytes.

use crate::test_util;
use test_util::rooted;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use kendex_core::apply;
use kendex_core::engine::{audit, observed_rows};
use kendex_core::env::{Env, FakeOs};
use kendex_core::manifest;
use kendex_core::model::{ItemKind, Scope};
use kendex_core::process::Hardened;
use kendex_core::quality::Finding;
use kendex_core::remote;
use kendex_core::source::browse::{Catalog, package_safety};

/// The kendex package with one accepted finding, which requires no other
/// package, so the plan installs it alone.
const PACKAGE: &str = "agent-runtime";
const ACCEPTED_AT: &str = "runtime/src/harness.rs";
const RULE: &str = "safety-bypass";

const KENDEX: &str = kendex_core::manifest::DEFAULT_SOURCE_REPO;
const FORK: &str = "someone/kendex";

struct World {
    _tmp: tempfile::TempDir,
    env: Env,
    home: PathBuf,
}

#[allow(clippy::unwrap_used)]
fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = Hardened::git(args, Some(dir)).run().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[allow(clippy::unwrap_used)]
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_tree(&entry.path(), &target),
            false => {
                fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
}

/// A repository at `repo` under the fake git base, holding this
/// package's tracked files, read from the working tree.
#[allow(clippy::unwrap_used)]
fn publish(source: &Path, home: &Path, repo: &str) {
    let upstream = home.join("git").join(repo);
    let package = upstream.join("skills").join(PACKAGE);
    let tracked = git(source, &["ls-files", "-z", "--", "."]);
    assert!(
        !tracked.is_empty(),
        "{} has no tracked files",
        source.display()
    );
    for entry in tracked.strip_suffix(&[0]).unwrap().split(|byte| *byte == 0) {
        let path = Path::new(OsStr::from_bytes(entry));
        let target = package.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(source.join(path), target).unwrap();
    }
    fs::write(upstream.join("kendex.toml"), "is_source_catalog = true\n").unwrap();
    git(&upstream, &["init", "--quiet", "-b", "main"]);
    git(&upstream, &["add", "-A"]);
    git(
        &upstream,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "--quiet",
            "-m",
            "one",
        ],
    );
}

/// A home whose fake git base serves the package from kendex's own
/// repository and from a fork, byte for byte the same.
#[allow(clippy::unwrap_used)]
fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/agent-runtime");
    publish(&source, &home, KENDEX);
    publish(&source, &home, FORK);
    fs::create_dir_all(home.join(".claude")).unwrap();
    let base = format!("file://{}", home.join("git").display());
    World {
        env: Env::fake(&home, FakeOs::Linux).with_var("KENDEX_GIT_BASE", &base),
        home,
        _tmp: tmp,
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn published_repositories_exclude_untracked_build_output() {
    let tmp = tempfile::tempdir().unwrap();
    let home = rooted(&tmp);
    let checkout = home.join("checkout");
    let package = PathBuf::from("skills").join(PACKAGE);
    let skill = package.join("SKILL.md");
    fs::create_dir_all(checkout.join(&package)).unwrap();
    fs::write(checkout.join(&skill), b"tracked skill\n").unwrap();
    git(&checkout, &["init", "--quiet"]);
    git(&checkout, &["add", "--", "."]);

    let artifact = package.join("runtime/target/debug/local-build");
    fs::create_dir_all(checkout.join(artifact.parent().unwrap())).unwrap();
    fs::File::create(checkout.join(&artifact))
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();

    for repo in [KENDEX, FORK] {
        publish(&checkout.join(&package), &home, repo);
        let published = home.join("git").join(repo);
        assert_eq!(
            fs::read(published.join(&skill)).unwrap(),
            b"tracked skill\n"
        );
        assert!(
            !published.join(&artifact).try_exists().unwrap(),
            "{repo} copied local build output"
        );
    }
}

/// A project declaring the package from `repo` for Claude Code, synced.
fn project(w: &World, dir: &str, repo: &str) -> Scope {
    project_for(w, dir, repo, "claude")
}

/// A project declaring the package from `repo` for one tool, synced.
#[allow(clippy::unwrap_used)]
fn project_for(w: &World, dir: &str, repo: &str, harness: &str) -> Scope {
    let root = w.home.join(dir);
    fs::create_dir_all(root.join(format!(".{harness}"))).unwrap();
    fs::write(
        root.join("kendex.toml"),
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{repo}\"\n\n[install]\nharnesses = [\"{harness}\"]\nmethod = \"copy\"\n\n[skills.{PACKAGE}]\nsource = \"cat\"\n"
        ),
    )
    .unwrap();
    let scope = Scope::Project { root };
    let loaded = manifest::load_for_mutation(&manifest::manifest_path(&w.env, &scope))
        .unwrap()
        .unwrap();
    remote::sync_sources(&w.env, &loaded).unwrap();
    scope
}

fn at_accepted(findings: &[Finding]) -> Vec<&str> {
    findings
        .iter()
        .filter(|finding| finding.location.ends_with(ACCEPTED_AT))
        .map(|finding| finding.rule.as_str())
        .collect()
}

/// Where the package's one accepted finding stands in a result: the rules
/// that fired on it among the findings, and among the accepted.
type Standing<'a> = (Vec<&'a str>, Vec<&'a str>);

fn standing(advisory: &kendex_core::quality::AuditResult) -> Standing<'_> {
    (
        at_accepted(&advisory.findings),
        at_accepted(&advisory.accepted),
    )
}

/// The preview, the plan and the installed audit all set the finding
/// aside for kendex's own copy, and all keep it for the fork's: the bytes
/// are the same, and the table is honoured by source, never by content.
#[test]
#[allow(clippy::unwrap_used)]
fn every_path_honours_the_table_for_kendex_and_for_nobody_else() {
    let w = world();
    let rows: [(&str, &str, Standing<'_>); 2] = [
        ("kendex", KENDEX, (vec![], vec![RULE])),
        ("fork", FORK, (vec![RULE], vec![])),
    ];
    for (dir, repo, expected) in rows {
        let scope = project(&w, dir, repo);
        let preview = package_safety(
            &w.env,
            &Catalog::Subscription {
                scope: scope.clone(),
                source: "cat".to_owned(),
            },
            ItemKind::Skill,
            PACKAGE,
            None,
        )
        .unwrap();
        assert_eq!(standing(&preview.advisory), expected, "{dir}: preview");

        let report = audit(&w.env, &scope).unwrap();
        let planned = report
            .safety
            .iter()
            .find(|row| row.name == PACKAGE)
            .unwrap_or_else(|| panic!("{dir}: no plan row for {PACKAGE}"));
        assert_eq!(standing(&planned.advisory), expected, "{dir}: plan");

        apply::execute(&w.env, &report.plan).unwrap();
        let installed = observed_rows(&w.env, &scope).unwrap();
        let row = installed.iter().find(|row| row.name == PACKAGE).unwrap();
        assert_eq!(standing(&row.advisory), expected, "{dir}: installed");
    }
}

/// A copy nothing declared is nobody's: the same tree kendex's install
/// wrote, placed by hand in a project with no record, keeps its finding.
#[test]
#[allow(clippy::unwrap_used)]
fn a_hand_placed_copy_of_kendexs_own_install_keeps_its_finding() {
    let w = world();
    let scope = project(&w, "app", KENDEX);
    let report = audit(&w.env, &scope).unwrap();
    apply::execute(&w.env, &report.plan).unwrap();
    let Scope::Project { root } = &scope else {
        unreachable!("a project scope");
    };
    let installed = root.join(".claude/skills").join(PACKAGE);
    assert!(
        installed.join("SKILL.md").exists(),
        "{}",
        installed.display()
    );

    let elsewhere = w.home.join("elsewhere");
    copy_tree(&installed, &elsewhere.join(".claude/skills").join(PACKAGE));
    let rows = observed_rows(
        &w.env,
        &Scope::Project {
            root: elsewhere.clone(),
        },
    )
    .unwrap();
    let row = rows
        .iter()
        .find(|row| row.name == PACKAGE)
        .unwrap_or_else(|| panic!("no row for the copy: {rows:#?}"));
    assert_eq!(
        standing(&row.advisory),
        (vec![RULE], vec![]),
        "{:#?}",
        row.advisory
    );
}

/// A skill installed for one tool that reads the shared skills directory
/// is observed once per adapter that reads that directory, and the record
/// holds a row for the declaring tool alone. Every observation of the one
/// path reads as the recorded source: set aside for kendex's copy, kept
/// for the fork's, on every row alike.
#[test]
#[allow(clippy::unwrap_used)]
fn every_observation_of_a_shared_tree_reads_as_its_recorded_source() {
    let w = world();
    let rows: [(&str, &str, Standing<'_>); 2] = [
        ("kendex", KENDEX, (vec![], vec![RULE])),
        ("fork", FORK, (vec![RULE], vec![])),
    ];
    for (dir, repo, expected) in rows {
        let scope = project_for(&w, dir, repo, "codex");
        let report = audit(&w.env, &scope).unwrap();
        apply::execute(&w.env, &report.plan).unwrap();
        let observed = observed_rows(&w.env, &scope).unwrap();
        let rows: Vec<&kendex_core::engine::ItemSafety> =
            observed.iter().filter(|row| row.name == PACKAGE).collect();
        let paths: std::collections::BTreeSet<&str> = rows
            .iter()
            .flat_map(|row| row.targets.iter().map(|target| target.location.as_str()))
            .collect();
        assert_eq!(paths.len(), 1, "{dir}: one shared tree: {paths:?}");
        assert!(
            rows.len() > 1,
            "{dir}: the shared tree is observed by more than one adapter: {rows:#?}"
        );
        for row in rows {
            assert_eq!(
                standing(&row.advisory),
                expected,
                "{dir}: {}",
                row.targets[0].harness.name()
            );
        }
    }
}

/// A tool that reads two skill surfaces observes a hand copy at the one
/// kendex did not write under the same name and tool as the recorded
/// install. The recorded row wrote elsewhere, so it accounts for nothing
/// at the copy's path: every observation of the copy keeps the finding,
/// on the declaring tool's row like every other, while the tree kendex
/// wrote reads as kendex's.
#[test]
#[allow(clippy::unwrap_used)]
fn a_copy_at_a_surface_no_row_wrote_is_nobodys_on_every_row() {
    let w = world();
    let scope = project_for(&w, "app", KENDEX, "cursor");
    let report = audit(&w.env, &scope).unwrap();
    apply::execute(&w.env, &report.plan).unwrap();
    let Scope::Project { root } = &scope else {
        unreachable!("a project scope");
    };
    let written = root.join(".cursor/skills").join(PACKAGE);
    assert!(written.join("SKILL.md").exists(), "{}", written.display());
    let copy = root.join(".agents/skills").join(PACKAGE);
    copy_tree(&written, &copy);

    let observed = observed_rows(&w.env, &scope).unwrap();
    let at = |path: &Path| -> Vec<&kendex_core::engine::ItemSafety> {
        let location = kendex_core::paths::slashed(path);
        observed
            .iter()
            .filter(|row| {
                row.name == PACKAGE && row.targets.iter().any(|target| target.location == location)
            })
            .collect()
    };
    let (kendexs, copies) = (at(&written), at(&copy));
    assert!(!kendexs.is_empty(), "{observed:#?}");
    assert!(
        copies.len() > 1,
        "the copy is observed by the declaring tool and others: {observed:#?}"
    );
    for row in kendexs {
        assert_eq!(
            standing(&row.advisory),
            (vec![], vec![RULE]),
            "written: {}",
            row.targets[0].harness.name()
        );
    }
    for row in copies {
        assert_eq!(
            standing(&row.advisory),
            (vec![RULE], vec![]),
            "copy: {}",
            row.targets[0].harness.name()
        );
    }
}
