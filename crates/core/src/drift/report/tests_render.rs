//! Rendering: budgets that count their own overflow lines, identifiers
//! validated at the command position, and foreign text scrubbed.

use super::tests::{
    env_in, manifest_with_remote, package, project_scope, snapshot_with, write_manifest,
};
use super::text::{FOREIGN_CHARS, RELAYED_CHARS, shown};
use super::*;
use crate::drift::snapshot::PackageSnapshot;

#[test]
fn a_notice_only_report_ends_with_its_outcome() {
    for (count, outcome) in [
        (1, "1 item has a command notice."),
        (2, "2 items have command notices."),
    ] {
        let mut report = check_report();
        for _ in 0..count {
            fold(
                &mut report,
                "commands",
                Class::Notice,
                Text::Own("command 'gh' is missing".to_owned().into()),
            );
        }
        for verbosity in [Verbosity::Default, Verbosity::Verbose] {
            let text = render_plain(&report, verbosity);
            assert_eq!(text.lines().last(), Some(outcome), "{text}");
            assert!(!text.ends_with("\n\n"), "{text}");
            assert_eq!(report.status, CheckStatus::Clean);
        }
    }
}

#[test]
fn pending_rows_keep_each_scopes_age_in_verbose_and_the_report_labels_the_oldest() {
    let tmp = tempfile::tempdir().unwrap();
    let env = env_in(tmp.path());
    let scopes = [Scope::Global, project_scope(tmp.path())];
    let now = crate::clock::unix_now();
    for (scope, age) in scopes.iter().zip([7 * 3600, 2 * 3600]) {
        write_manifest(&env, scope, &manifest_with_remote());
        super::tests::snapshot_aged(&env, scope, vec![package("pending-fixture")], now - age);
    }
    super::tests::record_refs(&env, "owner/repo", Some("new-refs"));
    let report = check(&env, &scopes, crate::drift::copies::CheckMode::Settle);
    assert_eq!(report.status, CheckStatus::Drift);
    for verbosity in [Verbosity::Default, Verbosity::Verbose] {
        let page = page(&report, verbosity);
        let items: Vec<_> = page
            .sections
            .iter()
            .flat_map(|section| &section.items)
            .collect();
        let verbose = verbosity == Verbosity::Verbose;
        if verbose {
            assert_eq!(items.len(), 2);
            assert!(
                items
                    .iter()
                    .all(|item| item.class == Class::Settling && item.fix.is_none())
            );
            assert!(items[0].text.contains("7h"));
            assert!(items[1].text.contains("2h"));
        } else {
            assert!(items.is_empty());
        }
        assert_eq!(
            page.age.as_deref(),
            Some("(oldest package evaluation: 7h ago)")
        );
        assert!(page.next.is_none());
        let text = render_plain(&report, verbosity);
        assert_eq!(text.contains("pending-fixture"), verbose, "{text}");
        assert!(text.ends_with("2 items will be evaluated during the next refresh.\n"));
    }
}

#[test]
fn section_budget_counts_its_overflow_line_inside_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let env = env_in(tmp.path());
    let scope = project_scope(tmp.path());
    write_manifest(&env, &scope, &manifest_with_remote());
    let packages: Vec<PackageSnapshot> = (0..14)
        .map(|i| PackageSnapshot {
            update_available: true,
            ..package(&format!("pkg-{i:02}"))
        })
        .collect();
    snapshot_with(&env, &scope, packages);

    let report = check(
        &env,
        std::slice::from_ref(&scope),
        crate::drift::copies::CheckMode::Settle,
    );
    let section_lines = |text: &str| -> Vec<String> {
        text.lines()
            .skip_while(|line| *line != "stale: 14")
            .skip(1)
            .take_while(|line| line.starts_with("  "))
            .map(str::to_owned)
            .collect()
    };
    let text = render_plain(&report, Verbosity::Verbose);
    let verbose = section_lines(&text);
    assert_eq!(verbose.len(), SECTION_ITEMS, "{text}");
    assert_eq!(verbose.last().unwrap(), "  … 5 more — see: kendex check");
    // The session report names one example and counts the rest.
    let text = render_plain(&report, Verbosity::Default);
    assert_eq!(
        section_lines(&text),
        [
            "  skill 'pkg-00' has a newer version on its source — fix: kendex refresh",
            "  … 13 more — see: kendex check",
        ],
        "{text}"
    );
}

#[test]
fn report_budget_counts_its_truncation_line_and_never_cuts_a_line() {
    let tmp = tempfile::tempdir().unwrap();
    let env = env_in(tmp.path());
    let scope = project_scope(tmp.path());
    write_manifest(&env, &scope, &manifest_with_remote());
    // Every section overflowing plus long names pushes past both caps.
    let mut packages = Vec::new();
    for i in 0..14 {
        let long = format!("very-long-package-name-{i:02}-{}", "x".repeat(150));
        packages.push(PackageSnapshot {
            update_available: true,
            ..package(&long)
        });
        packages.push(PackageSnapshot {
            edited: true,
            ..package(&format!("edited-{long}"))
        });
        packages.push(PackageSnapshot {
            mixed: true,
            ..package(&format!("mixed-{long}"))
        });
    }
    snapshot_with(&env, &scope, packages);

    let text = render_plain(
        &check(
            &env,
            std::slice::from_ref(&scope),
            crate::drift::copies::CheckMode::Settle,
        ),
        Verbosity::Verbose,
    );
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() <= REPORT_LINES, "{} lines", lines.len());
    assert!(text.len() <= REPORT_BYTES, "{} bytes", text.len());
    assert!(
        lines[lines.len() - 3].starts_with("… report truncated ("),
        "{text}"
    );
    assert_eq!(lines[lines.len() - 2], "42 items need attention.", "{text}");
    assert!(lines.last().unwrap().starts_with("Next: "), "{text}");
    // No line was cut mid-way: every remedy that rendered is complete.
    for line in &lines {
        if line.contains("fix: kendex fork") {
            assert!(
                line.trim_end()
                    .ends_with(|c: char| c == 'x' || c.is_ascii_digit()),
                "truncated command arguments in {line:?}"
            );
        }
    }
}

/// Every remedy against a project the command has to name, as the main
/// checkout's and as the checked worktree's own, and the same remedies
/// against one it does not.
///
/// A project scope is ordinarily the directory a command is typed in, and
/// the command carries no destination at all. Where it is a linked git
/// worktree whose project is the main checkout's, the destination is in
/// the words for the verbs with a flag for it, and every write is marked
/// as its refresh owner's to run from the main checkout; the plan runs
/// here. A reader left with the drift line and no remedy has nothing to
/// act on. A worktree carrying its own manifest is written by every bare
/// verb typed in it, `update-pi` included, so no command names it and none
/// is marked.
#[test]
#[allow(clippy::too_many_lines)]
fn a_named_project_reaches_the_verbs_that_take_it_and_sends_the_rest_where_they_run() {
    let main = ProjectTarget::MainCheckout("/w/app".into());
    let own = ProjectTarget::Worktree("/w/lane".into());
    let here = |command: &str| Some(Fix::Here(command.to_owned()));
    let elsewhere = |command: &str| Some(Fix::Elsewhere(command.to_owned()));
    // The label, the remedy, and its rendering unnamed, against the main
    // checkout's project and against the checked worktree's own.
    type Row = (&'static str, Remedy, Option<Fix>, Option<Fix>, Option<Fix>);
    let rows: [Row; 13] = [
        (
            "apply",
            Remedy::Apply { global: false },
            here("kendex apply"),
            elsewhere("kendex apply --project-path '/w/app'"),
            here("kendex apply"),
        ),
        (
            "apply --replace-unmanaged",
            Remedy::ReplaceUnmanaged {
                global: false,
                allow_repo_effects: false,
            },
            here("kendex apply --replace-unmanaged"),
            elsewhere("kendex apply --replace-unmanaged --project-path '/w/app'"),
            here("kendex apply --replace-unmanaged"),
        ),
        (
            "apply --replace-unmanaged carrying the repository-effect permission",
            Remedy::ReplaceUnmanaged {
                global: false,
                allow_repo_effects: true,
            },
            here("kendex apply --replace-unmanaged --allow-repo-effects"),
            elsewhere(
                "kendex apply --replace-unmanaged --allow-repo-effects --project-path '/w/app'",
            ),
            here("kendex apply --replace-unmanaged --allow-repo-effects"),
        ),
        (
            "refresh",
            Remedy::Refresh { global: false },
            here("kendex refresh"),
            elsewhere("kendex refresh --project-path '/w/app'"),
            here("kendex refresh"),
        ),
        (
            "apply --plan",
            Remedy::Plan { global: false },
            here("kendex apply --plan"),
            here("kendex apply --plan --project-path '/w/app'"),
            here("kendex apply --plan"),
        ),
        (
            "updates, a listing whose snapshot lives outside the checkout",
            Remedy::Updates { global: false },
            here("kendex updates"),
            here("kendex updates --project-path '/w/app'"),
            here("kendex updates"),
        ),
        (
            "source refresh, a fetch that writes nothing in the checkout",
            Remedy::SourceRefresh { global: false },
            here("kendex source refresh"),
            here("kendex source refresh"),
            here("kendex source refresh"),
        ),
        (
            "pull, which moves the branch of the checkout it is typed in",
            Remedy::Pull,
            here("git pull --ff-only"),
            elsewhere("git pull --ff-only"),
            here("git pull --ff-only"),
        ),
        (
            "update-pi, a write that names the main checkout's project",
            Remedy::UpdatePi { global: false },
            here("kendex update-pi --scope project"),
            elsewhere("kendex update-pi --scope project --project-path '/w/app'"),
            here("kendex update-pi --scope project"),
        ),
        (
            "remove, which has none either and writes where it is typed",
            Remedy::Remove {
                kind: ItemKind::Skill,
                name: "gh".into(),
                global: false,
            },
            here("kendex remove --kind skill gh"),
            elsewhere("kendex remove --kind skill gh"),
            here("kendex remove --kind skill gh"),
        ),
        (
            "add, the same",
            Remedy::Add {
                kind: ItemKind::Skill,
                name: "gh".into(),
                global: false,
            },
            here("kendex add --skill gh"),
            elsewhere("kendex add --skill gh"),
            here("kendex add --skill gh"),
        ),
        (
            "fork, the same",
            Remedy::Fork {
                kind: ItemKind::Skill,
                name: "gh".into(),
                global: false,
            },
            here("kendex fork skill gh"),
            elsewhere("kendex fork skill gh"),
            here("kendex fork skill gh"),
        ),
        (
            "drift-hook, the same",
            Remedy::DriftHook { global: false },
            here("kendex drift-hook --yes --scope project"),
            elsewhere("kendex drift-hook --yes --scope project"),
            here("kendex drift-hook --yes --scope project"),
        ),
    ];
    for (label, remedy, unnamed, in_main, in_own) in rows {
        assert_eq!(remedy.render(None), unnamed, "{label}, unnamed");
        assert_eq!(
            remedy.render(Some(&main)),
            in_main,
            "{label}, main checkout"
        );
        assert_eq!(remedy.render(Some(&own)), in_own, "{label}, own worktree");
    }
    let target = &main;
    // The personal scope is one place on the machine and is never named by
    // path, so a target in hand changes nothing about it.
    assert_eq!(
        Remedy::Apply { global: true }.render(Some(target)),
        here("kendex apply --global")
    );
    // A path is whatever the filesystem allowed, and this is a command
    // position: the quoting is what keeps it one word.
    assert_eq!(
        Remedy::Refresh { global: false }
            .render(Some(&ProjectTarget::MainCheckout("/w/my lane".into()))),
        elsewhere("kendex refresh --project-path '/w/my lane'")
    );
}

#[cfg(unix)]
#[test]
fn a_non_utf8_project_target_keeps_the_row_and_omits_the_command() {
    use std::os::unix::ffi::OsStringExt;

    let target =
        std::path::PathBuf::from(std::ffi::OsString::from_vec(b"/w/non-utf8-\xff".to_vec()));
    let report = CheckReport {
        status: CheckStatus::Drift,
        sections: vec![Section {
            title: "stale".to_owned(),
            lines: vec![Line {
                class: Class::Drift,
                text: "'orch' does not match its source".to_owned().into(),
                remedy: Some(Remedy::Apply { global: false }),
                detail: None,
            }],
        }],
        project_target: Some(ProjectTarget::MainCheckout(target.clone())),
        ..check_report()
    };

    let text = render_plain(&report, Verbosity::Verbose);
    assert!(text.contains("'orch' does not match its source"), "{text}");
    assert!(!text.contains("fix:"), "{text}");
    assert!(!text.contains('\u{fffd}'), "{text}");
    // The worktree's own project never reaches the command, so its
    // spelling cannot cost the row its fix.
    let own = render_plain(
        &CheckReport {
            project_target: Some(ProjectTarget::Worktree(target.clone())),
            ..report.clone()
        },
        Verbosity::Verbose,
    );
    assert!(own.contains("— fix: kendex apply\n"), "{own}");
    let json = serde_json::to_string(&report).expect("the full report remains serializable");
    assert!(json.contains("'orch' does not match its source"), "{json}");
    assert!(!json.contains("projectTarget"), "{json}");
    assert!(!json.contains('\u{fffd}'), "{json}");

    // `kendex check --json` carries a target as its path alone, whichever
    // checkout's it is.
    for (target, spelled) in [
        (
            ProjectTarget::Worktree("/w/lane".into()),
            r#""projectTarget":"/w/lane""#,
        ),
        (
            ProjectTarget::MainCheckout("/w/app".into()),
            r#""projectTarget":"/w/app""#,
        ),
    ] {
        let json = serde_json::to_string(&CheckReport {
            project_target: Some(target),
            ..report.clone()
        })
        .expect("the report serializes");
        assert!(json.contains(spelled), "{json}");
    }

    let moved = Remedy::MoveAside {
        from: target.clone(),
        to: std::path::PathBuf::from("/w"),
        windows: false,
    };
    assert_eq!(moved.render(None), None);

    let tmp = tempfile::tempdir().unwrap();
    let env = env_in(tmp.path());
    assert_eq!(edit_command(&env, &target), None);
    assert_eq!(backup_command(&env, &target), None);
}

/// What the reader is handed, through the renderer rather than the
/// remedy: a verb that takes the name carries it, and one that does not
/// keeps its command — marked with why it will not run here where the
/// project is the main checkout's, and bare where it is the checked
/// worktree's own.
///
/// Asserted here and not only on `render`, because the reader never sees
/// `render`: a suppression the renderer swallowed would be a line with no
/// fix at all, which is what this shape exists to prevent.
#[test]
fn a_rendered_report_keeps_a_fix_on_every_line_that_had_one() {
    let line = |text: &str, remedy: Remedy| Line {
        class: Class::Drift,
        text: text.to_owned().into(),
        remedy: Some(remedy),
        detail: None,
    };
    let report = |target: ProjectTarget| CheckReport {
        status: CheckStatus::Drift,
        sections: vec![Section {
            title: "stale".to_owned(),
            lines: vec![
                line(
                    "'orch' does not match its source",
                    Remedy::Refresh { global: false },
                ),
                line(
                    "global 'dev' does not match its source",
                    Remedy::Refresh { global: true },
                ),
                line(
                    "'orch' was edited on disk",
                    Remedy::Fork {
                        kind: ItemKind::Skill,
                        name: "orch".into(),
                        global: false,
                    },
                ),
                line(
                    "'dev' is no longer offered by its source",
                    Remedy::Remove {
                        kind: ItemKind::Skill,
                        name: "dev".into(),
                        global: false,
                    },
                ),
                line(
                    "agent 'one' references skill 'gh' which is not declared",
                    Remedy::Add {
                        kind: ItemKind::Skill,
                        name: "gh".into(),
                        global: false,
                    },
                ),
            ],
        }],
        project_target: Some(target),
        ..check_report()
    };
    let commands = [
        "kendex fork skill orch",
        "kendex remove --kind skill dev",
        "kendex add --skill gh",
    ];

    let text = render_plain(
        &report(ProjectTarget::MainCheckout("/w/app".into())),
        Verbosity::Verbose,
    );
    assert!(
        text.contains("— fix: kendex refresh --project-path '/w/app' (the main checkout's project: its refresh owner runs this there)\n"),
        "{text}"
    );
    for command in commands {
        assert!(
            text.contains(&format!(
                "— fix: {command} (the main checkout's project: its refresh owner runs this there)\n"
            )),
            "{command} missing its marker: {text}"
        );
    }
    assert!(text.ends_with("Next: kendex check --global to list global packages; kendex refresh --global --yes for global packages; kendex refresh --scope project --project-path '/w/app' --yes from the main checkout, as its refresh owner, for project packages.\n"));

    let text = render_plain(
        &report(ProjectTarget::Worktree("/w/lane".into())),
        Verbosity::Verbose,
    );
    assert!(text.contains("— fix: kendex refresh\n"), "{text}");
    assert!(!text.contains("/w/lane"), "{text}");
    for command in commands {
        assert!(
            text.contains(&format!("— fix: {command}\n")),
            "{command} marked as running elsewhere in its own worktree: {text}"
        );
    }
    assert!(text.ends_with("Next: kendex check --global to list global packages; kendex refresh --global --yes for global packages; kendex refresh --scope project --yes in this checkout for project packages.\n"));
}

#[test]
fn an_unsafe_identifier_drops_the_remedy_not_the_line() {
    let remedy = Remedy::Remove {
        kind: ItemKind::Skill,
        name: "evil; rm -rf /".into(),
        global: false,
    };
    assert_eq!(remedy.render(None), None);
    let fine = Remedy::Remove {
        kind: ItemKind::Hook,
        name: "gh".into(),
        global: true,
    };
    assert_eq!(
        fine.render(None),
        Some(Fix::Here(
            "kendex remove --kind hook gh --global".to_owned()
        ))
    );
    assert_eq!(
        Remedy::Add {
            kind: ItemKind::Skill,
            name: "-flag".into(),
            global: false
        }
        .render(None),
        None,
        "a name shaped like an option never reaches a command position"
    );
}

#[test]
fn a_manual_move_quotes_paths_for_the_platform_shell() {
    let posix = Remedy::MoveAside {
        from: "/tmp/it's/extensions/pkg".into(),
        to: "/tmp/it's".into(),
        windows: false,
    };
    assert_eq!(
        posix.render(None),
        Some(Fix::Here(
            "mv -i '/tmp/it'\\''s/extensions/pkg' '/tmp/it'\\''s'".to_owned()
        ))
    );

    let powershell = Remedy::MoveAside {
        from: r"C:\Users\Pat's\extensions\pkg".into(),
        to: r"C:\Users\Pat's".into(),
        windows: true,
    };
    assert_eq!(
        powershell.render(None),
        Some(Fix::Here(
            "Move-Item -LiteralPath 'C:\\Users\\Pat''s\\extensions\\pkg' -Destination 'C:\\Users\\Pat''s' -Confirm"
                .to_owned()
        ))
    );

    let control = Remedy::MoveAside {
        from: "/tmp/bad\nname".into(),
        to: "/tmp".into(),
        windows: false,
    };
    assert_eq!(control.render(None), None);
}

#[test]
fn control_characters_and_secrets_never_reach_the_report() {
    let cleaned =
        shown("evil\x1b[2Jname with sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345 inside");
    assert!(!cleaned.contains('\x1b'), "{cleaned}");
    assert!(
        !cleaned.contains("sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345"),
        "{cleaned}"
    );
}

#[test]
fn a_manifest_this_build_cannot_read_reads_as_could_not_check() {
    let tmp = tempfile::tempdir().unwrap();
    let env = env_in(tmp.path());
    let scope = project_scope(tmp.path());
    let manifest_path = crate::manifest::manifest_path(&env, &scope);
    std::fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();
    // No schema key: the v1 shape.
    std::fs::write(&manifest_path, "[agents.orch]\nsource = \"kendex\"\n").unwrap();

    let report = check(
        &env,
        std::slice::from_ref(&scope),
        crate::drift::copies::CheckMode::Settle,
    );
    assert_eq!(report.status, CheckStatus::Unknown);
    let said = render_plain(&report, Verbosity::Verbose);
    assert!(said.contains("no schema"), "{said}");
    assert!(said.contains("install fresh"), "{said}");
}

/// A folded line kendex composed itself is spelled whole.
///
/// The `commit hooks` leftover line exists to name the hook files a person
/// must edit by hand. It ran past the foreign-text cut on macOS, where the
/// temp root resolves through `/private/var`, and named the first file and
/// half the second — advice about files it then declined to name. Length
/// is not what makes a line foreign, so a longer path must not bring the
/// cut back.
#[test]
fn a_line_kendex_composed_is_named_in_full() {
    let deep = format!("/private/var/folders/{}/proj/.git/hooks", "d".repeat(200));
    let text = format!(
        "commit-guards armed the commit hooks, so every commit fails until {deep}/pre-commit, {deep}/commit-msg are dealt with"
    );
    let mut report = check_report();
    fold(
        &mut report,
        "commit hooks",
        Class::Drift,
        Text::Own(text.into()),
    );

    let rendered = render_plain(&report, Verbosity::Verbose);
    assert!(
        rendered.contains(&format!("{deep}/commit-msg")),
        "the second file lost its name:\n{rendered}"
    );
    assert_eq!(report.status, CheckStatus::Drift);
}

/// What kendex composed still cannot carry a control character or a
/// credential: a path is read off a disk, and a newline in one would forge
/// a second report line.
#[test]
fn a_composed_line_is_scrubbed_even_though_it_is_not_cut() {
    let mut report = check_report();
    fold(
        &mut report,
        "commit hooks",
        Class::Drift,
        Text::Own(
            "hooks at /repo/\x1b[2J\nevil with sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345 inside"
                .to_owned()
                .into(),
        ),
    );

    let line = &report.sections[0].lines[0].text;
    assert!(!line.contains('\x1b') && !line.contains('\n'), "{line}");
    assert!(
        !line.contains("sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345"),
        "{line}"
    );
}

/// A foreign fragment keeps its cut. Nothing outside bounds how much an
/// error or a source's own name may say, so `shown` does.
///
/// Asked of `shown` directly rather than through a folded line: `scope`
/// composes lines around it, and nothing hands it a whole line.
///
/// The length is written out rather than taken from the constant. Compared
/// against `FOREIGN_CHARS` both sides moved together, so the cut could be
/// loosened to 1000 or tightened to 10 with this still green — the shape
/// this file has already been caught in once.
#[test]
fn a_foreign_fragment_is_still_cut_at_the_bound() {
    assert_eq!(shown(&"e".repeat(4000)).chars().count(), 300);
    assert_eq!(FOREIGN_CHARS, 300, "the bound moved; this test decides it");
}

/// A relayed line past the bound is REPLACED, never trimmed.
///
/// The distinction the third variant exists for. A fragment may be cut,
/// because a line is composed around it and turns on the prose; a relayed
/// verdict carries its remedy at its own end, so a trim hands the reader a
/// sentence that reads finished and is missing the half worth having. Past
/// the bound they get kendex saying so and naming who to ask.
///
/// The class and the status are the delegating caller's and are untouched:
/// this decides what a line SAYS, never what the run exited.
#[test]
fn a_relayed_line_past_the_bound_is_replaced_rather_than_cut() {
    let mut report = check_report();
    // A fixed length, not one derived from the constant: a payload sized
    // against `RELAYED_CHARS` grows with it, so raising the bound left this
    // green and the bound unproven. 4000 is the same absolute size the
    // fragment bound is pinned at below.
    let payload = "the commit-guards installer said something very long. ".repeat(75);
    assert_eq!(payload.chars().count(), 4050);
    assert!(
        payload.chars().count() > RELAYED_CHARS,
        "the bound is now looser than this fixture can reach: {RELAYED_CHARS}"
    );
    fold(
        &mut report,
        "commit hooks",
        Class::Drift,
        Text::Relayed {
            producer: "the commit-guards installer".to_owned(),
            line: payload.clone(),
        },
    );

    let line = &report.sections[0].lines[0].text;
    assert!(
        line.contains("too long to show here"),
        "the reader is not told what happened: {line}"
    );
    assert!(
        line.contains("the commit-guards installer"),
        "the reader is not told who to ask: {line}"
    );
    // Not one character of it, so no reader can act on a fragment of a
    // sentence that was never shown to them whole.
    assert!(
        !line.contains("said something very long"),
        "the payload was carried after all: {line}"
    );
    assert!(
        line.chars().count() < RELAYED_CHARS,
        "the replacement is a sentence, not a trim: {} characters",
        line.chars().count()
    );
    assert_eq!(report.status, CheckStatus::Drift);
    assert_eq!(report.status.exit_code(), 1);
    assert_eq!(report.sections[0].lines[0].class, Class::Drift);
}

/// And within the bound it is carried whole, which is the case the bound
/// exists to protect.
///
/// A verdict of the length a delegated script actually writes arrives
/// whole, remedy and all. A cap set low enough to catch one would trade
/// the defect this variant closed for the one it replaced.
#[test]
fn a_relayed_line_within_the_bound_keeps_its_every_word() {
    let mut report = check_report();
    let verdict = format!(
        "commit-guards git hooks: NOT armed — {} ({}); run 'kendex guard install' to re-arm",
        "helper kendex-guards was not written by this installer, ".repeat(4),
        "/a/path".repeat(20)
    );
    assert!(verdict.chars().count() > FOREIGN_CHARS, "past the cut");
    assert!(verdict.chars().count() < RELAYED_CHARS, "inside the bound");
    fold(
        &mut report,
        "commit hooks",
        Class::Unknown,
        Text::Relayed {
            producer: "the commit-guards installer".to_owned(),
            line: verdict.clone(),
        },
    );

    assert_eq!(report.sections[0].lines[0].text.as_str(), verdict);
    assert_eq!(report.status, CheckStatus::Unknown);
    assert_eq!(report.status.exit_code(), 2);
}

/// A clean report to fold a verdict into — what `check` returns for a
/// scope with nothing to say.
fn check_report() -> CheckReport {
    CheckReport {
        status: CheckStatus::Clean,
        sections: Vec::new(),
        snapshot_age_secs: None,
        project_target: None,
        deep_pass_owed: false,
    }
}
