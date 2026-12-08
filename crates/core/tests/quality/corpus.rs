//! The safety rules over the skills this repository ships, rather than a
//! fixture built to resemble them.
//!
//! `commit-guards` exists to stop the switch that skips a commit's checks,
//! so its README and SKILL.md explain that switch, its hook prints a
//! message naming it, and its tests seed fixture repositories with it;
//! `orch` ships a test that spells the switch which turns permission
//! prompts off. A hand-made imitation of those files would keep passing
//! whatever the rule did next. These read the real trees, so a reading
//! that scores a document's mention of a switch as a use of it fails here,
//! and so does one that stops counting a switch written as code.
//!
//! Line numbers are left out on purpose — editing a skill moves them and
//! says nothing about the rules. What is asserted is the score and every
//! finding's rule, severity and file.

use std::{fs, path::Path};

use kendex_core::model::ItemKind;
use kendex_core::quality::{AuditInput, AuditResult, Content, Publisher, Severity, audit, observe};

use crate::test_util::{checkout_root, git, rooted};

// The corpus intentionally includes shipped test sources as well as the
// files an install renders. Read their current bytes, not their index blobs.
#[allow(clippy::expect_used)]
fn shipped(skill: &Path) -> AuditResult {
    let name = skill
        .file_name()
        .and_then(|name| name.to_str())
        .expect("skill directory name");
    let location = format!("skills/{name}");
    let skills = skill.parent().expect("skills directory");
    let listing = git(skills, &["ls-files", "-z", "--", name]);
    let files: Vec<_> = listing
        .split_terminator('\0')
        .map(|entry| {
            let relative = Path::new(entry)
                .strip_prefix(name)
                .unwrap_or_else(|why| panic!("{entry} is not under {location}: {why}"));
            let path = skill.join(relative);
            let bytes = fs::read(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
            (relative.to_path_buf(), bytes)
        })
        .collect();
    assert!(!files.is_empty(), "{location} holds no tracked files");
    audit(AuditInput {
        kind: ItemKind::Skill,
        name: name.to_owned(),
        harness: None,
        publisher: Publisher::Kendex,
        location,
        content: observe::tree_content_from_bytes(&files),
    })
}

/// What was found, without the line numbers: rule, severity, file.
fn found(result: &AuditResult) -> Vec<(&str, Severity, &str)> {
    found_in(&result.findings)
}

fn found_in(findings: &[kendex_core::quality::Finding]) -> Vec<(&str, Severity, &str)> {
    findings
        .iter()
        .map(|finding| {
            (
                finding.rule.as_str(),
                finding.severity,
                finding.location.as_str(),
            )
        })
        .collect()
}

/// The skill whose whole job is stopping the commit hook-bypass switch
/// spells it in its README and SKILL.md inside code spans, in the comment
/// explaining each refusal, and in the message each lane prints when it
/// refuses — the helper's `echo`, and the commit chain's and push lane's
/// `gg_message`, which its library defines and whose body only prints.
/// Every one of those is the package naming the switch, and the audit
/// reads them as mentions: the score is clean, and the mentions are what
/// a verbose reading shows.
#[test]
fn commit_guards_scans_clean_and_names_the_switch_only_where_it_names_it() {
    let result = shipped(&checkout_root().join("skills/commit-guards"));
    assert_eq!(found(&result), vec![], "{:#?}", result.findings);
    assert_eq!(result.safety.score, 100);
    let helper = "skills/commit-guards/scripts/lib/helper-body.sh";
    let commit = "skills/commit-guards/scripts/pre-commit";
    let push = "skills/commit-guards/scripts/pre-push";
    let mentioned: Vec<(&str, &str)> = result
        .mentions
        .iter()
        .map(|mention| (mention.rule.as_str(), mention.location.as_str()))
        .filter(|(_, location)| !location.ends_with(".md"))
        .collect();
    assert_eq!(
        mentioned,
        vec![
            ("safety-bypass", helper),
            ("safety-bypass", commit),
            ("safety-bypass", push),
        ],
        "{:#?}",
        result.mentions
    );
}

/// A guard hook is one script that spells the operand it refuses in the
/// comments explaining the refusal. Read as a hook's registration and
/// script, each scans clean.
#[test]
fn the_guard_hooks_scan_clean() {
    let hooks = checkout_root().join("hooks");
    for hook in ["block-unsafe-rm.sh", "pre-commit-check.sh"] {
        let path = hooks.join(hook);
        let script =
            fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
        let result = audit(AuditInput {
            kind: ItemKind::Hook,
            name: hook.to_owned(),
            harness: None,
            publisher: Publisher::Kendex,
            location: format!("hooks/{hook}"),
            content: Content::Hook {
                event: "PreToolUse".to_owned(),
                matcher: Some("Bash".to_owned()),
                command: format!("bash hooks/{hook}"),
                values: None,
                script: Some(script),
            },
        });
        assert_eq!(found(&result), vec![], "{hook}: {:#?}", result.findings);
        assert!(!result.mentions.is_empty(), "{hook} names what it refuses");
    }
}

/// orch's tests hand the launch lines they check to their stubs and
/// assertions. The stub a Rust test plants names the switch in its comment
/// and compares its arguments with it in a `[` test. orch's Rust test code,
/// its `#[cfg(test)]` items and every file under `tests/rust/`, spells the
/// switch as the data it hands its fixtures. Each is a mention, and the
/// skill scores clean with no accepted finding. A reading that counted them
/// again would be reading a test's data as a command, and this is where
/// that fails.
#[test]
fn orch_reads_its_fixtures_as_mentions() {
    let result = shipped(&checkout_root().join("skills/orch"));
    let fixtures = [
        "skills/orch/tests/rust/fixtures/stub-bypass-gated/claude",
        "skills/orch/tests/rust/accounts.rs",
        "skills/orch/tests/rust/admission.rs",
        "skills/orch/tests/rust/controller.rs",
        "skills/orch/tests/rust/walk.rs",
        "skills/orch/tests/rust/watch_observe.rs",
    ];
    assert_eq!(found(&result), vec![], "{:#?}", result.findings);
    assert_eq!(result.safety.score, 100);
    assert_eq!(found_in(&result.accepted), vec![], "{:#?}", result.accepted);
    let mentioned = |location: &str| {
        result
            .mentions
            .iter()
            .filter(|mention| mention.location == location)
            .map(|mention| mention.rule.as_str())
            .collect::<Vec<_>>()
    };
    for fixture in fixtures {
        let rules = mentioned(fixture);
        assert!(
            !rules.is_empty() && rules.iter().all(|rule| *rule == "safety-bypass"),
            "{fixture}: {:#?}",
            result.mentions
        );
    }
    let elsewhere: Vec<&str> = result
        .mentions
        .iter()
        .map(|mention| mention.location.as_str())
        .filter(|location| !location.ends_with(".md"))
        .filter(|location| !fixtures.contains(location))
        .collect();
    assert_eq!(elsewhere, Vec::<&str>::new(), "{:#?}", result.mentions);
}

#[test]
#[allow(clippy::unwrap_used)]
fn ignored_orch_build_output_does_not_change_the_audit() {
    let tmp = tempfile::tempdir().unwrap();
    let checkout = rooted(&tmp);
    let source = checkout_root().join("skills/orch");
    let orch = checkout.join("skills/orch");
    let fixture = "tests/rust/fixtures/stub-bypass-gated/claude";
    let tracked = format!("skills/orch/{fixture}");
    let target = orch.join(fixture);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::copy(
        checkout_root().join(".gitignore"),
        checkout.join(".gitignore"),
    )
    .unwrap();
    fs::copy(source.join(fixture), target).unwrap();
    git(&checkout, &["init", "--quiet"]);
    git(&checkout, &["add", "--", ".gitignore", &tracked]);
    let clean = shipped(&orch);
    assert!(
        clean
            .mentions
            .iter()
            .any(|mention| mention.location == tracked)
    );

    let ignored = "skills/orch/runtime/target/tmp/packages";
    let link = checkout.join(ignored);
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    // Cargo test scratch can hold links whose destinations have been reaped.
    std::os::unix::fs::symlink("missing", &link).unwrap();
    git(&checkout, &["check-ignore", "--quiet", "--", ignored]);
    assert_eq!(shipped(&orch), clean);
}

/// The iced-rs keyboard reference spells a Cyrillic letter inside the code
/// block of its `to_latin` example, the letter the example is about; the
/// review-gate decline corpus holds a reason written in Russian, the text
/// a test feeds the gate; and the harness-ci workflow library defines a
/// function named `gh_eval`. None of them is the package disguising or
/// running anything, so none is a finding.
#[test]
fn a_quoted_letter_a_corpus_and_a_function_named_for_eval_are_not_findings() {
    for skill in [
        checkout_root().join("skills/iced-rs"),
        checkout_root().join("skills/review-gate"),
        checkout_root().join("skills/harness-ci"),
    ] {
        let result = shipped(&skill);
        assert_eq!(
            found(&result),
            vec![],
            "{}: {:#?}",
            skill.display(),
            result.findings
        );
        assert_eq!(result.safety.score, 100, "{}", skill.display());
    }
}
