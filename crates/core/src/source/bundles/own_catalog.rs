//! This repository's own catalog, read through the same reader every
//! consumer install reads it through.
//!
//! A set is only as real as what [`super::declared`] reads from it. A list
//! key that points nowhere reads back empty, so each declared set must read
//! back with its members.

use crate::model::ItemKind;
use crate::source::{SourceConfig, find_item, source_config};
use crate::source_read::SealedSource;

/// The set that is orchestration, code-review and commit-guards plus
/// deep-research and GitHub repository settings in one install. A partial set leans on dependency
/// expansion to complete itself; this one promises to carry what it
/// needs.
const WHOLE: &str = "workflow";

/// One member per kind these sets carry, each of which has to read back.
/// [`super::declared`] refuses a body key it does not know, so a `hooks`
/// list misspelt `hook` is reported — but a `hooks` list this catalog
/// offers nothing under is not, and it leaves the set carrying its other
/// kinds and nothing said. That is what naming one member per kind buys.
const A_MEMBER: [(&str, ItemKind, &str); 3] = [
    ("workflow", ItemKind::Agent, "reviewer-arch"),
    ("workflow", ItemKind::Skill, "github-repository-settings"),
    ("commit-guards", ItemKind::Hook, "block-bare-cd"),
];

/// One requirement per edge kind the walk below must observe. The read answers
/// an unreadable file with nothing rather than an error, so a renamed
/// frontmatter key would otherwise leave every closure assertion for that
/// kind unreached and the whole test green.
const REQUIREMENTS: [(&str, &str); 4] = [
    ("orch", "dev"),
    ("lane-mail-deliver", "lane-mail-check"),
    ("docs-writing-note", "docs-writing"),
    ("docs-writing", "docs-writing-note"),
];

fn open() -> (SealedSource, SourceConfig) {
    let sealed = SealedSource::open(&crate::test_util::checkout_root())
        .unwrap_or_else(|error| panic!("the checkout does not open as a catalog: {error}"));
    let config = source_config(&sealed, "kendex").unwrap_or_else(|error| {
        panic!(
            "{}/kendex.toml does not read: {error}",
            sealed.root().display()
        )
    });
    (sealed, config)
}

fn set(sealed: &SealedSource, config: &SourceConfig, name: &str) -> super::CatalogBundle {
    super::find(sealed, config, name)
        .expect("its sets read")
        .unwrap_or_else(|| panic!("kendex.toml offers no set called '{name}'"))
}

fn carries(bundle: &super::CatalogBundle, kind: ItemKind, name: &str) -> bool {
    bundle
        .members
        .iter()
        .any(|member| member.kind == kind && member.name == name)
}

/// Every set this catalog offers carries members, each member is an item
/// this same catalog offers, and [`A_MEMBER`] names one of every kind that
/// has to read back. A set whose body will not read is dropped by
/// [`super::declared`], and what catches that is the per-name lookup in
/// [`A_MEMBER`], which panics on it: a set it does not name — `research`
/// — is not covered here.
#[test]
fn every_bundle_carries_members_this_catalog_offers() {
    let (sealed, config) = open();
    let bundles = super::offered(&sealed, &config).expect("its sets read");
    assert!(!bundles.is_empty(), "kendex.toml declares no sets at all");

    for (name, kind, member) in A_MEMBER {
        assert!(
            carries(&set(&sealed, &config, name), kind, member),
            "the set '{name}' does not read back {} '{member}' — check that its \
             kendex.toml entry still lists that name, and that this catalog \
             still offers it under that kind",
            kind.name()
        );
    }

    for bundle in &bundles {
        assert!(
            !bundle.members.is_empty(),
            "the set '{}' carries no members — list them under `agents`, `skills`, \
             `commands`, `hooks` or `mcp-servers`, the keys the reader looks at",
            bundle.name
        );
        for member in &bundle.members {
            assert!(
                find_item(&sealed, &config, member.kind, &member.name).is_some(),
                "the set '{}' carries {} '{}', which this catalog does not offer",
                bundle.name,
                member.kind.name(),
                member.name
            );
        }
    }
}

/// The whole-workflow set carries everything its members require, so
/// installing it alone is the whole loop rather than a set plus whatever
/// dependency expansion happened to drag along.
#[test]
fn the_whole_workflow_set_carries_what_its_members_require() {
    let (sealed, config) = open();
    let bundle = set(&sealed, &config, WHOLE);
    let mut seen: Vec<(String, String)> = Vec::new();

    for member in &bundle.members {
        let dir = find_item(&sealed, &config, member.kind, &member.name).unwrap_or_else(|| {
            panic!(
                "the catalog offers {} '{}'",
                member.kind.name(),
                member.name
            )
        });
        let declared = crate::engine::deps::declared_dependencies(&sealed, member.kind, &dir)
            .expect("a member's frontmatter reads")
            .expect("a member's frontmatter parses");
        for (kind, required) in declared
            .required
            .iter()
            .map(|name| (member.kind, name))
            .chain(
                declared
                    .required_skills
                    .iter()
                    .map(|name| (ItemKind::Skill, name)),
            )
            .chain(
                declared
                    .required_hooks
                    .iter()
                    .map(|name| (ItemKind::Hook, name)),
            )
        {
            seen.push((member.name.clone(), required.clone()));
            assert!(
                carries(&bundle, kind, required),
                "the set '{WHOLE}' carries {} '{}', which requires \
                 '{required}' — add '{required}' to the set",
                member.kind.name(),
                member.name
            );
        }
    }

    for (member, required) in REQUIREMENTS {
        assert!(
            seen.contains(&(member.to_owned(), required.to_owned())),
            "the walk never saw '{member}' require '{required}', so the frontmatter read \
             for its kind is answering with nothing and the assertions above were never reached"
        );
    }
}

/// orch's mail hook requires the session row hooks, so every install that
/// takes the mail hook, a lone `add` of it or an orch install's dependency
/// walk, also writes the rows the fleet overseer reads instead of the pane.
#[test]
fn the_mail_hook_requires_the_session_row_hooks() {
    let (sealed, config) = open();
    let hook = find_item(&sealed, &config, ItemKind::Hook, "lane-mail-check")
        .unwrap_or_else(|| panic!("the catalog offers hook 'lane-mail-check'"));
    let declared = crate::engine::deps::declared_dependencies(&sealed, ItemKind::Hook, &hook)
        .expect("the mail hook's header reads")
        .expect("the mail hook's header parses");
    for row in ["session-start-row", "session-end-row", "stop-failure-row"] {
        assert!(
            declared.required.iter().any(|name| name == row),
            "hook 'lane-mail-check' does not require '{row}': its `requires:` line reads {:?}",
            declared.required
        );
    }
}
