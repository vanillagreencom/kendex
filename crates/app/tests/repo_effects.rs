//! The desktop's account of what a package does to the repository, and
//! the yes that is separate from installing it.
//!
//! An install from the window is one command that plans and writes. The
//! effect a package declares must come back out of it unrun, with what a
//! person needs in order to decide — and arming is a second command, so
//! a window that closes the dialog leaves the repository as it was.
//!
//! What either half of the module does to a third party's own output is
//! `repo_effects_escaping.rs`.
#![cfg(unix)]

pub mod fixture;
use fixture::*;

mod owner_transfer;

/// Installing writes the package and hands back its account — what
/// changes, where it writes, which companions are here, how to undo it —
/// with the repository untouched. The separate yes is what arms it.
#[test]
#[allow(clippy::unwrap_used)]
fn the_effect_comes_back_unrun_and_a_separate_yes_arms_it() {
    let f = fixture();
    let installed = install_skills(&f, &["commit-guards"], None);

    assert!(
        f.project
            .join(".agents/skills/commit-guards/scripts/install-git-hooks")
            .is_file(),
        "the package did not install"
    );
    assert!(
        !f.project.join(".git/hooks/kendex-guards").exists(),
        "the install armed the hooks with nobody asked"
    );
    assert!(
        installed.repo_effects.withheld.is_empty(),
        "{:?}",
        installed.repo_effects.withheld
    );
    let [offer] = installed.repo_effects.shown.as_slice() else {
        panic!("one offer: {:?}", installed.repo_effects);
    };
    assert_eq!(offer.name, "commit-guards");
    let hooks = f.project.join(".git/hooks");
    let written: Vec<&str> = offer.writes.iter().map(|w| w.path.as_str()).collect();
    assert!(
        written.contains(&kendex_core::paths::slashed(&hooks.join("pre-commit")).as_str()),
        "{written:?}"
    );
    assert!(offer.writes.iter().all(|w| w.shared), "{:?}", offer.writes);
    assert!(!companion(offer, "doc-limits").installed);
    // The declared uninstaller, resolved where it really sits and quoted
    // as a command — not the package's removal prose, which says to run it.
    assert_eq!(
        offer.undo.as_deref(),
        Some(
            "run `'.agents/skills/commit-guards/scripts/install-git-hooks' '--uninstall'` \
             from the repository root"
        )
    );

    let said = kendex_app::repo_effects::apply(&f.env, &f.scope, &offer.declared).unwrap();
    assert!(
        f.project.join(".git/hooks/kendex-guards").is_file(),
        "the yes did not arm the hooks"
    );
    assert_eq!(
        said.stdout.first(),
        Some(&format!(
            "commit-guards git hooks: installed={}",
            hooks.display()
        )),
        "{said:?}"
    );
}

/// A clean exit is not a silent one. An installer that skipped its work
/// says why on stderr, and stdout alone is the half of that account which
/// does not say what to do about it.
#[test]
#[allow(clippy::unwrap_used)]
fn a_clean_exit_carries_both_channels() {
    let f = fixture();
    let installed = install_skills(&f, &["noisy"], None);
    let [offer] = installed.repo_effects.shown.as_slice() else {
        panic!("one offer: {:?}", installed.repo_effects);
    };

    let said = kendex_app::repo_effects::apply(&f.env, &f.scope, &offer.declared).unwrap();
    assert_eq!(said.stdout, vec!["hooks: skipped".to_owned()]);
    assert_eq!(
        said.stderr,
        vec!["core.hooksPath is set; unset it and run this again".to_owned()]
    );
}

/// The document check installs its shared reader, while arming remains
/// a separate choice for the repository owner.
#[test]
fn doc_limits_installs_its_reader_without_arming_the_repository() {
    let f = fixture();
    let installed = install_skills(&f, &["doc-limits"], None);
    let [offer] = installed.repo_effects.shown.as_slice() else {
        panic!("one dependency offer: {:?}", installed.repo_effects);
    };
    assert_eq!(offer.name, "commit-guards");
    assert!(
        f.project
            .join(".agents/skills/commit-guards/scripts/lib/generated-paths.sh")
            .is_file()
    );
    assert!(!f.project.join(".git/hooks/kendex-guards").exists());
    assert!(companion(offer, "doc-limits").installed);
    assert!(!companion(offer, "preflight").installed);
    assert!(!offer.notes.is_empty());
}

/// A set that carries a declaring package brings the same offer an
/// install of the package by name does.
#[test]
fn a_bundle_carrying_the_package_brings_its_offer() {
    let f = fixture();
    let installed = install_skills(&f, &[], Some("guards"));
    assert_eq!(
        installed.repo_effects.shown.len(),
        1,
        "{:?}",
        installed.repo_effects
    );
    assert_eq!(installed.repo_effects.shown[0].name, "commit-guards");
    assert!(
        !f.project.join(".git/hooks/kendex-guards").exists(),
        "the bundle install armed the hooks with nobody asked"
    );
}

/// A package with no declaration adds nothing to the install: no offer,
/// no notice, and the window has nothing to open.
#[test]
fn an_inert_package_brings_no_offer() {
    let f = fixture();
    let installed = install_skills(&f, &["deploy"], None);
    assert!(
        installed.repo_effects.is_empty(),
        "{:?}",
        installed.repo_effects
    );
    let Some(listed) = installed.packages else {
        panic!("the subscription read back: {:?}", installed.unread);
    };
    assert!(listed.iter().any(|p| p.name == "deploy"));
}

/// Arm the repository from the window, the way an install's second yes
/// does, and prove the hooks are live.
#[allow(clippy::unwrap_used)]
fn arm(f: &Fixture) {
    let installed = install_skills(f, &["commit-guards"], None);
    let [offer] = installed.repo_effects.shown.as_slice() else {
        panic!("one offer: {:?}", installed.repo_effects);
    };
    kendex_app::repo_effects::apply(&f.env, &f.scope, &offer.declared).unwrap();
    assert!(
        f.project.join(".git/hooks/kendex-guards").is_file(),
        "the yes did not arm the hooks"
    );
}

/// A commit in the project, with no kendex in the picture — what a shim
/// pointing at a script that is gone costs.
fn commit(f: &Fixture, message: &str) -> std::process::Output {
    #[allow(clippy::unwrap_used)]
    {
        fs::write(f.project.join("late.txt"), message).unwrap();
        own_git(&["commit", "--quiet", "-a", "-m", message], &f.project)
            .output()
            .unwrap()
    }
}

/// Every door a package leaves by disarms the repository first, and the
/// action's own result says what ran: removing it from the window,
/// unsubscribing from the source that brought it, and a whole-scope apply
/// once the manifest stops declaring it (the shape a hand edit and the
/// built-in editor both arrive at). The repository commits afterwards with
/// no kendex in the picture.
///
/// The terminal does the same. A window that executed the plan and dropped
/// the report would take the scripts and leave the shims, and every commit
/// in that repository would fail closed until somebody found two files
/// under `.git/hooks` by hand.
#[test]
#[allow(clippy::unwrap_used)]
fn every_door_a_package_leaves_by_disarms_the_repository_first() {
    type Door = fn(&Fixture) -> Vec<String>;
    let rows: [(&str, Door); 3] = [
        ("removing the package from the window", |f| {
            kendex_app::audit::remove(&f.env, &f.scope, ItemKind::Skill, "commit-guards")
                .unwrap_or_else(|error| panic!("remove: {error}"))
                .undone
        }),
        ("unsubscribing from its source", |f| {
            kendex_app::unsubscribe::unsubscribe(&f.env, &f.scope, "cat", false, false)
                .unwrap_or_else(|error| panic!("unsubscribe: {error:?}"))
                .undone
        }),
        ("applying a manifest that stopped declaring it", |f| {
            let manifest = f.project.join("kendex.toml");
            let text = fs::read_to_string(&manifest).unwrap();
            assert!(text.contains("[skills.commit-guards]"), "{text}");
            fs::write(
                &manifest,
                text.replace("[skills.commit-guards]\nsource = \"cat\"\n", ""),
            )
            .unwrap();
            kendex_app::audit::apply_scope(&f.env, &f.scope, true)
                .unwrap_or_else(|error| panic!("apply_scope: {error}"))
                .undone
        }),
    ];
    for (door, leave) in rows {
        let f = fixture();
        arm(&f);
        git(&f.project, &["add", "."]);

        let undone = leave(&f);

        assert!(
            !f.project.join(".git/hooks/kendex-guards").exists(),
            "{door}: the shim was left behind"
        );
        // The account opens with what ran; what the uninstaller itself said
        // follows and is its own.
        assert_eq!(
            undone.first().map(String::as_str),
            Some("commit-guards: running scripts/install-git-hooks --uninstall"),
            "{door}: {undone:?}"
        );
        git(&f.project, &["add", "-A"]);
        let after = commit(&f, "after leaving");
        assert!(
            after.status.success(),
            "{door}: the repository could not commit: {}",
            String::from_utf8_lossy(&after.stderr)
        );
    }
}

/// An uninstaller that refuses stops the removal with the package's files
/// still in place, and the refusal carries the package's own words.
///
/// The other order is the state this exists to prevent: files gone, shims
/// still delegating to them, and nobody able to commit.
#[test]
#[allow(clippy::unwrap_used)]
fn a_refusing_uninstaller_stops_the_removal() {
    let f = fixture();
    arm(&f);
    // The installed copy's script, wrapped: everything passes through
    // except the uninstall, which refuses.
    let installer = f
        .project
        .join(".agents/skills/commit-guards/scripts/install-git-hooks");
    let real = installer.with_file_name("install-git-hooks.real");
    fs::rename(&installer, &real).unwrap();
    fs::write(
        &installer,
        "#!/usr/bin/env bash\ncase \" $* \" in *\" --uninstall \"*) \
         echo 'refusing to disarm' >&2; exit 1;; esac\n\
         exec \"$(dirname \"$0\")/install-git-hooks.real\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&installer, fs::Permissions::from_mode(0o755)).unwrap();

    let error = match kendex_app::audit::remove(&f.env, &f.scope, ItemKind::Skill, "commit-guards")
    {
        Err(error) => error,
        Ok(_) => panic!("the removal went ahead"),
    };

    assert!(error.contains("refusing to disarm"), "{error}");
    assert!(
        installer.is_file(),
        "the package's files went despite the refusal"
    );
    assert!(
        f.project.join(".git/hooks/kendex-guards").is_file(),
        "the shim went with a removal that refused"
    );
}

/// A package uninstaller has already changed the repository when the
/// automatic bot render starts. A render that then fails leaves the removal
/// written: the answer is the written scope's standing with the uninstall
/// account and the render's failure beside it, never an error that reads
/// as a removal that did not happen.
#[test]
#[allow(clippy::unwrap_used)]
fn a_renderer_failure_after_removal_answers_with_the_written_removal() {
    let f = fixture();
    let installed = install_skills(&f, &["commit-guards", "github-repository-settings"], None);
    let guards = installed
        .repo_effects
        .shown
        .iter()
        .find(|offer| offer.name == "commit-guards")
        .expect("the hooks offer is present");
    kendex_app::repo_effects::apply(&f.env, &f.scope, &guards.declared).unwrap();
    let repo = kendex_core::guard::Repo::at(&f.project).unwrap();
    kendex_core::repo_effects::armed::arm(
        kendex_core::repo_effects::armed::record_dir(&repo, false),
        "github-repository-settings",
    )
    .unwrap();

    let manifest = f.project.join("kendex.toml");
    let existing = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!(
            "{existing}\n[bot-instructions]\nschema = 1\n[bot-instructions.bots]\ncopilot = true\n"
        ),
    )
    .unwrap();
    fs::write(
        f.project.join("kendex.settings.toml"),
        "[env]\nGITHUB_STANDARD_BOT_REVIEW = \"on\"\n",
    )
    .unwrap();

    let removed = kendex_app::audit::remove(&f.env, &f.scope, ItemKind::Skill, "commit-guards")
        .unwrap_or_else(|error| panic!("the written removal was reported as refused: {error}"));

    assert!(
        !f.project.join(".agents/skills/commit-guards").exists(),
        "the removal did not write"
    );
    assert!(removed.error.is_none(), "the written scope did not read");
    assert_eq!(
        removed.undone.first().map(String::as_str),
        Some("commit-guards: running scripts/install-git-hooks --uninstall"),
        "the render failure dropped what the uninstaller did: {:?}",
        removed.undone
    );
    let unfinished = removed
        .unfinished
        .expect("the render failure rides on the answer");
    assert!(
        unfinished.contains("github-repository-settings: render-failed="),
        "the render failure itself was lost: {unfinished}"
    );
}

/// A package that declares no uninstaller is removed with that said, and
/// nothing is run.
#[test]
#[allow(clippy::unwrap_used)]
fn a_package_with_no_uninstaller_is_removed_with_that_said() {
    let f = fixture();
    install_skills(&f, &["noisy"], None);

    let view = kendex_app::audit::remove(&f.env, &f.scope, ItemKind::Skill, "noisy")
        .unwrap_or_else(|error| panic!("remove: {error}"));

    let [line] = view.undone.as_slice() else {
        panic!("one line, the package's own: {:?}", view.undone);
    };
    assert!(line.starts_with("noisy: declares no uninstaller"), "{line}");
}

/// An inert package's removal has nothing to account for, so the window is
/// told nothing — a line per removal would bury the one that matters.
#[test]
#[allow(clippy::unwrap_used)]
fn removing_an_inert_package_says_nothing() {
    let f = fixture();
    install_skills(&f, &["deploy"], None);

    let view = kendex_app::audit::remove(&f.env, &f.scope, ItemKind::Skill, "deploy")
        .unwrap_or_else(|error| panic!("remove: {error}"));

    assert!(view.undone.is_empty(), "{:?}", view.undone);
}

/// A write that must take nothing away refuses when it would, rather than
/// running an uninstaller whose account nobody would see.
#[test]
#[allow(clippy::unwrap_used)]
fn a_write_that_must_remove_nothing_refuses_when_it_would() {
    let f = fixture();
    arm(&f);
    // The report a whole-scope apply builds once the manifest stops
    // declaring the package: a real removal, with the effect leaving.
    let manifest = f.project.join("kendex.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace("[skills.commit-guards]\nsource = \"cat\"\n", ""),
    )
    .unwrap();
    let report = kendex_core::engine::plan_apply(
        &f.env,
        &f.scope,
        &kendex_core::engine::PlanOptions {
            remove_orphans: true,
            ..kendex_core::engine::PlanOptions::current()
        },
    )
    .unwrap();
    assert!(
        !report.repo_effects_leaving.is_empty(),
        "the fixture built a report with nothing leaving"
    );

    let refused = kendex_app::repo_effects::write_nothing_leaving(&f.env, &report).unwrap_err();

    assert!(refused.contains("commit-guards"), "{refused}");
    assert!(
        f.project.join(".git/hooks/kendex-guards").is_file(),
        "the refusal ran the uninstaller anyway"
    );
}
