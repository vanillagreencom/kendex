//! The name a fork or a rename lands under, against every harness the
//! declaration targets. Tool restrictions travel with the agent's
//! declarations when it is forked or renamed.

use std::collections::BTreeSet;
use std::fs;

use kendex_core::error::CoreError;

use super::*;

/// The question tool and a second deny in each native format. Checking
/// the second deny shows the fixture reached the agent's permission map.
const ROLE_KEYED: [(HarnessId, &str, &str); 3] = [
    (HarnessId::Claude, "AskUserQuestion", "Agent"),
    (HarnessId::Pi, "question", "delegate_subagent"),
    (HarnessId::Opencode, "question", "task"),
];

const ALL_THREE: &str = "\"claude\", \"pi\", \"opencode\"";

/// What one harness's rendering denies, as the set of tool names it
/// states — the identifying state, not the bytes around it. Every harness
/// spells the deny its own way: Claude and Pi write one comma list, and
/// OpenCode a `permission:` block of `<name>: deny` lines.
#[allow(clippy::unwrap_used)]
fn denied(w: &World, harness: HarnessId, name: &str) -> BTreeSet<String> {
    let text = fs::read_to_string(rendered(w, harness, name)).unwrap();
    let listed = |key: &str| {
        deny_line(&text, key)
            .trim_start_matches(key)
            .split(',')
            .map(|tool| tool.trim().to_owned())
            .filter(|tool| !tool.is_empty())
            .collect()
    };
    match harness {
        HarnessId::Claude => listed("disallowedTools:"),
        HarnessId::Pi => listed("deny-tools:"),
        HarnessId::Opencode => text
            .lines()
            .skip_while(|line| *line != "permission:")
            .skip(1)
            .map_while(|line| line.strip_prefix("  ")?.strip_suffix(": deny"))
            .map(str::to_owned)
            .collect(),
        other => unreachable!("no deny reader for {other:?}"),
    }
}

/// A multi-harness agent forked in place, ready to be renamed. The fork is
/// captured from Claude; the point of every test here is what happens to
/// the harnesses it was not captured from.
#[allow(clippy::unwrap_used)]
fn forked_world(agent: &str) -> World {
    let w = agent_world(
        ALL_THREE,
        agent,
        "[agent-frontmatter.claude.rev]\nrole-deny-tools = ['AskUserQuestion']\n[agent-frontmatter.pi.rev]\nrole-deny-tools = ['question']\n[agent-frontmatter.opencode.rev]\nrole-deny-tools = ['task', 'question']\n",
        "",
    );
    edit_body(&rendered(&w, HarnessId::Claude, "rev"));
    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    w
}

const ROLELESS: &str = "---\nname: rev\ndescription: agent rev\n---\nUpstream body.\n";
const PLANNER: &str =
    "---\nname: rev\ndescription: agent rev\nrole: planner\n---\nUpstream body.\n";

/// A rename must carry name-keyed denies in both directions. `planner` is
/// a name like any other: an agent whose author declared
/// no role keeps every harness's deny through a move onto it, and through
/// the move back off it.
#[test]
#[allow(clippy::unwrap_used)]
fn renaming_a_fork_onto_planner_and_off_it_keeps_every_harnesss_deny() {
    let w = forked_world(ROLELESS);
    for (harness, tool, _) in ROLE_KEYED {
        assert!(
            denied(&w, harness, "rev").contains(tool),
            "the fixture has to start with the deny the rename must not drop on {harness:?}"
        );
    }

    let plan = fork::rename_fork(&w.env, &w.scope, ItemKind::Agent, "rev", "planner").unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    for (harness, tool, _) in ROLE_KEYED {
        assert!(
            denied(&w, harness, "planner").contains(tool),
            "the deny is the role's, so it survives the move onto that name on {harness:?}"
        );
    }
    assert!(
        manifest_of(&w).agents.contains_key("planner"),
        "the declaration moved"
    );

    let plan = fork::rename_fork(&w.env, &w.scope, ItemKind::Agent, "planner", "my-rev").unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    for (harness, tool, _) in ROLE_KEYED {
        assert!(
            denied(&w, harness, "my-rev").contains(tool),
            "and it survives the move back off that name on {harness:?}"
        );
    }
}

/// The other direction, and the case only `role:` can answer: an author
/// who declared `role: planner` keeps the tool under whatever name the
/// fork lands on, on every harness the declaration targets — including the
/// two the fork was not captured from.
#[test]
#[allow(clippy::unwrap_used)]
fn a_forked_planner_keeps_its_questions_under_a_new_name() {
    let w = agent_world(
        ALL_THREE,
        PLANNER,
        "[role-policy.opencode.planner]\ndeny-tools = ['task']\n",
        "",
    );
    for (harness, tool, baseline) in ROLE_KEYED {
        let denies = denied(&w, harness, "rev");
        assert!(
            denies.contains(baseline),
            "a rendering stating no deny line would pass every assertion below on {harness:?}: {denies:?}"
        );
        assert!(
            !denies.contains(tool),
            "the fixture starts with the planner's own {tool} on {harness:?}"
        );
    }

    edit_body(&rendered(&w, HarnessId::Claude, "rev"));
    let plan = fork::fork_beside(
        &w.env,
        &w.scope,
        ItemKind::Agent,
        "rev",
        HarnessId::Claude,
        "rev-mine",
        None,
    )
    .unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    for (harness, tool, baseline) in ROLE_KEYED {
        let denies = denied(&w, harness, "rev-mine");
        assert!(
            denies.contains(baseline),
            "the copy has to state a deny list at all before it can be read on {harness:?}: {denies:?}"
        );
        assert!(
            !denies.contains(tool),
            "the copy declares the role, so it keeps {tool} on {harness:?} under its new name"
        );
        assert_eq!(
            denies,
            denied(&w, harness, "rev"),
            "and denies exactly what the original denies on {harness:?}"
        );
    }
    assert!(
        fs::read_to_string(captured(&w, "rev-mine"))
            .unwrap()
            .contains("role: planner"),
        "the captured source form carries the role the deny is read from"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn opencode_primary_role_policy_and_prompt_prefix_survive_detach() {
    let w = agent_world(
        "\"opencode\"",
        "---\nname: rev\ndescription: agent rev\nrole: reviewer\n---\nUpstream body.\n",
        "agent-prompt-prefix = 'Publisher prefix.'\n[role-policy.opencode.reviewer]\ndeny-tools = ['bash']\n[agent-frontmatter.opencode.rev]\nmode = 'primary'\nrole-deny-tools = ['question']\n",
        "[agent-frontmatter.opencode.rev]\ndeny-tools = ['write']\n",
    );
    let expected = BTreeSet::from(["bash".to_owned(), "edit".to_owned()]);
    let check = || {
        assert_eq!(denied(&w, HarnessId::Opencode, "rev"), expected);
        let text = fs::read_to_string(rendered(&w, HarnessId::Opencode, "rev")).unwrap();
        let (_, body) = kendex_core::frontmatter::split(&text).unwrap();
        assert!(
            body.trim_start()
                .starts_with("Publisher prefix.\n\nUpstream body.")
        );
    };
    check();
    let plan = kendex_core::engine::detach::source(&w.env, &w.scope, "cat").unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    check();
}

/// A catalog's own per-harness defaults are part of what the original
/// renders with, and they reach the copy through the carry — read from the
/// catalog once, by the capture, because the fork stops reading it. A
/// default that retires a generated deny — Pi's `allowed-subagents`, which
/// retires the `delegate_subagent` deny — has to land on the copy too.
#[test]
#[allow(clippy::unwrap_used)]
fn a_catalog_default_that_retires_a_generated_deny_reaches_the_copy() {
    let w = agent_world_with_delegates(
        "\"claude\", \"pi\"",
        ROLELESS,
        "[agent-frontmatter.pi]\nrev = { allowed-subagents = [\"scout\"] }\n",
        "",
        &["scout"],
    );
    // The fixture only bites while the catalog default is doing something:
    // an agent that never lost the deny cannot show it coming back.
    let was = denied(&w, HarnessId::Pi, "rev");
    assert!(
        !was.contains("delegate_subagent"),
        "the catalog default has to have retired the deny for this to be about carrying it: {was:?}"
    );

    edit_body(&rendered(&w, HarnessId::Claude, "rev"));
    let plan = fork::fork_beside(
        &w.env,
        &w.scope,
        ItemKind::Agent,
        "rev",
        HarnessId::Claude,
        "rev-mine",
        None,
    )
    .unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    assert_eq!(
        denied(&w, HarnessId::Pi, "rev-mine"),
        was,
        "the copy denies what the original denied, no more and no less"
    );
    assert_eq!(
        denied(&w, HarnessId::Claude, "rev-mine"),
        denied(&w, HarnessId::Claude, "rev"),
        "and the harness the fork was captured from is unchanged too"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_missing_pi_delegate_cannot_replace_the_authored_fork_list() {
    for deliberate_edit in [false, true] {
        let w = local_agent_world_with_delegates(
            "\"pi\"",
            ROLELESS,
            "[agent-frontmatter.pi.rev]\nallowed-subagents = ['scout', 'helper', 'future']\n",
            "[agents.future]\nsource = 'cat'\nenabled = false\n",
            &["scout", "helper"],
        );
        write_agent(&w.upstream, "future", "Future delegate.");
        resettle(&w);
        let caller = rendered(&w, HarnessId::Pi, "rev");
        let state = "allowed-subagents: scout, helper";
        assert_eq!(
            deny_line(&fs::read_to_string(&caller).unwrap(), "allowed-subagents:"),
            state
        );
        assert!(caller.with_file_name("future.md.disabled").is_file());
        fs::remove_file(rendered(&w, HarnessId::Pi, "scout")).unwrap();
        edit_body(&caller);
        let try_fork = || fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi);
        let (expected, native) = if deliberate_edit {
            edit_line(&caller, state, "allowed-subagents: scout");
            let edited = fs::read(&caller).unwrap();
            let error = try_fork().unwrap_err().to_string();
            assert!(
                error.contains("recorded Pi delegation") && error.contains("scout"),
                "{error}"
            );
            assert!(error.contains("kendex apply"), "{error}");
            assert_eq!(fs::read(&caller).unwrap(), edited);
            assert!(!captured(&w, "rev").exists());

            resettle(&w);
            (vec!["scout"], "allowed-subagents: scout")
        } else {
            (vec!["scout", "helper", "future"], state)
        };
        apply::execute(&w.env, &try_fork().unwrap()).unwrap();
        resettle(&w);
        assert_eq!(
            manifest_of(&w).agent_frontmatter["pi"]["rev"].allowed_subagents,
            Some(expected.into_iter().map(str::to_owned).collect())
        );
        let settled = fs::read_to_string(&caller).unwrap();
        assert!(settled.contains("My body."));
        assert_eq!(deny_line(&settled, "allowed-subagents:"), native);
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_held_pi_caller_keeps_authored_delegates_after_availability_changes() {
    for change in ["pane", "disable", "enable"] {
        let w = local_agent_world_with_delegates(
            "\"pi\"",
            ROLELESS,
            "[agent-frontmatter.pi.rev]\nallowed-subagents = ['scout', 'future']\n",
            "[agents.future]\nsource = 'cat'\nenabled = false\n",
            &["scout"],
        );
        write_agent(&w.upstream, "future", "Future delegate.");
        resettle(&w);
        let caller = rendered(&w, HarnessId::Pi, "rev");
        let scout = rendered(&w, HarnessId::Pi, "scout");
        let future = rendered(&w, HarnessId::Pi, "future");
        edit_body(&caller);
        let edited = fs::read_to_string(&caller).unwrap();
        assert_eq!(
            deny_line(&edited, "allowed-subagents:"),
            "allowed-subagents: scout"
        );
        let manifest = manifest_text(&w);
        let changed = match change {
            "disable" => manifest.replace(
                "[agents.scout]\nsource = 'cat'",
                "[agents.scout]\nenabled = false\nsource = 'cat'",
            ),
            "enable" => manifest.replace(
                "[agents.future]\nsource = 'cat'\nenabled = false",
                "[agents.future]\nsource = 'cat'\nenabled = true",
            ),
            _ => format!("{manifest}\n[agent-frontmatter.pi.scout]\npane = true\n"),
        };
        fs::write(manifest::manifest_path(&w.env, &w.scope), changed).unwrap();
        resettle(&w);
        assert_eq!(fs::read_to_string(&caller).unwrap(), edited);
        match change {
            "disable" => {
                assert!(!scout.exists());
                assert!(scout.with_file_name("scout.md.disabled").exists());
            }
            "enable" => {
                assert!(future.is_file());
                edit_line(
                    &caller,
                    "allowed-subagents: scout",
                    "allowed-subagents: other",
                );
                let error = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi)
                    .unwrap_err()
                    .to_string();
                assert!(
                    error.contains("Restore the previous Pi delegate settings"),
                    "{error}"
                );
                fs::write(&caller, &edited).unwrap();
            }
            _ => assert!(fs::read_to_string(&scout).unwrap().contains("pane: true")),
        }
        let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi).unwrap();
        apply::execute(&w.env, &plan).unwrap();
        resettle(&w);
        assert_eq!(
            manifest_of(&w).agent_frontmatter["pi"]["rev"]
                .allowed_subagents
                .as_deref(),
            Some(&["scout".to_owned(), "future".to_owned()][..])
        );
        let settled = fs::read_to_string(&caller).unwrap();
        assert!(settled.contains("My body."));
        let expected = if change == "enable" {
            "allowed-subagents: scout, future"
        } else {
            ""
        };
        assert_eq!(deny_line(&settled, "allowed-subagents:"), expected);
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_held_pi_caller_can_fork_after_its_only_delegate_is_enabled() {
    let w = local_agent_world_with_delegates(
        "\"pi\"",
        ROLELESS,
        "[agent-frontmatter.pi.rev]\nallowed-subagents = ['scout']\ndeny-tools = ['bash']\n",
        "[agents.scout]\nsource = 'cat'\nenabled = false\n",
        &[],
    );
    write_agent(&w.upstream, "scout", "Delegate body.");
    resettle(&w);
    let caller = rendered(&w, HarnessId::Pi, "rev");
    let scout = rendered(&w, HarnessId::Pi, "scout");
    assert!(scout.with_file_name("scout.md.disabled").is_file());
    edit_body(&caller);
    let edited = fs::read_to_string(&caller).unwrap();
    let previous = deny_line(&edited, "deny-tools:");
    assert_eq!(
        denied(&w, HarnessId::Pi, "rev"),
        BTreeSet::from(["bash".to_owned(), "delegate_subagent".to_owned()])
    );
    assert_eq!(deny_line(&edited, "allowed-subagents:"), "");
    let manifest = manifest_text(&w).replace("enabled = false", "enabled = true");
    fs::write(manifest::manifest_path(&w.env, &w.scope), manifest).unwrap();
    resettle(&w);
    assert!(scout.is_file());
    assert_eq!(fs::read_to_string(&caller).unwrap(), edited);

    let try_fork = || fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi);
    edit_line(&caller, &previous, &format!("{previous}, read"));
    assert!(matches!(
        try_fork(),
        Err(CoreError::ForkWidensAccess { .. })
    ));
    fs::write(&caller, edited).unwrap();

    apply::execute(&w.env, &try_fork().unwrap()).unwrap();
    resettle(&w);
    let settled = fs::read_to_string(&caller).unwrap();
    assert_eq!(deny_line(&settled, "deny-tools:"), "deny-tools: bash");
    assert_eq!(
        deny_line(&settled, "allowed-subagents:"),
        "allowed-subagents: scout"
    );
    assert!(settled.contains("My body."));
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_claude_fork_distinguishes_the_recorded_role_deny_from_authored_denies() {
    for (catalog, kept) in [
        ("", None),
        (
            "[role-policy.claude.reviewer]\ndeny-tools = ['AskUserQuestion']\n",
            Some("disallowedTools: Agent, AskUserQuestion"),
        ),
        (
            "[agent-frontmatter.claude.rev]\ndeny-tools = ['question']\n",
            Some("disallowedTools: Agent, AskUserQuestion"),
        ),
    ] {
        let harness = HarnessId::Claude;
        let w = agent_world(
            "'claude'",
            "---\nname: rev\ndescription: agent rev\nmodel: inherit\nrole: reviewer\n---\nUpstream body.\n",
            catalog,
            "[agent-launch-instructions]\nrev = 'Read the brief first.'\n",
        );
        let file = rendered(&w, harness, "rev");
        let old_deny = "disallowedTools: Agent, AskUserQuestion";
        let legacy = format!(
            "---\nname: rev\ndescription: \"agent rev\"\nmodel: inherit\nbackground: true\n{old_deny}\n---\n\n{BANNER}\n\n## Launch Instructions\n\nRead the brief first.\n\nUpstream body.\n"
        );
        fs::write(&file, legacy).unwrap();
        record_previous_agent_render(&w, &file, harness);
        edit_body(&file);
        let edited = fs::read_to_string(&file).unwrap();

        let try_fork = || fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness);
        edit_line(&file, old_deny, &format!("{old_deny}, Bash"));
        assert!(matches!(
            try_fork(),
            Err(CoreError::ForkWidensAccess { .. })
        ));
        fs::write(&file, edited).unwrap();
        let Some(kept) = kept else {
            let saved = fs::read_to_string(&file).unwrap();
            let refused = try_fork().unwrap_err();
            assert!(matches!(refused, CoreError::ForkWidensAccess { name, .. } if name == "rev"));
            assert_eq!(fs::read_to_string(&file).unwrap(), saved);
            assert!(!captured(&w, "rev").exists());
            continue;
        };
        apply::execute(&w.env, &try_fork().unwrap()).unwrap();
        resettle(&w);
        edit_line(
            &manifest::manifest_path(&w.env, &w.scope),
            "Read the brief first.",
            "Read the update.",
        );
        resettle(&w);

        let settled = fs::read_to_string(&file).unwrap();
        assert_eq!(deny_line(&settled, "disallowedTools:"), kept);
        assert!(settled.contains("My body."), "{settled}");
        assert!(settled.contains("Read the update."), "{settled}");
        assert!(!settled.contains(BANNER), "{settled}");
        assert!(!settled.contains("Read the brief first."), "{settled}");
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_pi_fork_keeps_authored_legacy_denies_and_carries_delegate_edits() {
    for remove_delegates in [false, true] {
        assert_legacy_pi_fork(remove_delegates);
    }
}

#[allow(clippy::unwrap_used)]
fn assert_legacy_pi_fork(remove_delegates: bool) {
    let w = agent_world_with_delegates(
        "\"pi\"",
        "---\nname: rev\ndescription: agent rev\nmodel: standard\nrole: planner\n---\nUpstream body.\n",
        "[role-policy]\n[agent-frontmatter.pi.rev]\nallowed-subagents = ['scout', 'absent']\ndeny-tools = ['subagent', 'get_subagent_result', 'steer_subagent', 'stop-subagent', 'bash']\n",
        "[agent-launch-instructions]\nrev = 'Read the brief first.'\n",
        &["scout"],
    );
    let caller = rendered(&w, HarnessId::Pi, "rev");
    let rendered = fs::read_to_string(&caller).unwrap();
    let current = "deny-tools: subagent, get_subagent_result, steer_subagent, stop-subagent, bash";
    let previous = "deny-tools: subagent, get_subagent_result, steer_subagent, stop_subagent, bash";
    assert_eq!(deny_line(&rendered, "deny-tools:"), current);
    assert_eq!(deny_line(&rendered, "pane:"), "");
    let legacy = rendered
        .replace(current, previous)
        .replace(
            "allowed-subagents: scout\n",
            "allowed-subagents: scout, absent\n",
        )
        .replace("\n---\n\n", &format!("\npane: true\n---\n\n{BANNER}\n\n"));
    fs::write(&caller, legacy).unwrap();
    record_previous_agent_render(&w, &caller, HarnessId::Pi);
    edit_body(&caller);
    if remove_delegates {
        edit_line(&caller, "allowed-subagents: scout, absent\n", "");
        edit_line(&caller, "pane: true\n", "");
    }
    let edited = fs::read_to_string(&caller).unwrap();
    resettle(&w);
    assert_eq!(fs::read_to_string(&caller).unwrap(), edited);

    let try_fork = || fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi);
    edit_line(&caller, previous, &format!("{previous}, read"));
    assert!(matches!(
        try_fork(),
        Err(CoreError::ForkWidensAccess { .. })
    ));
    fs::write(&caller, edited).unwrap();
    apply::execute(&w.env, &try_fork().unwrap()).unwrap();
    resettle(&w);
    edit_line(
        &manifest::manifest_path(&w.env, &w.scope),
        "Read the brief first.",
        "Read the update.",
    );
    resettle(&w);

    let settled = fs::read_to_string(&caller).unwrap();
    assert_eq!(deny_line(&settled, "pane:"), "");
    let frontmatter = manifest_of(&w).agent_frontmatter["pi"]["rev"].clone();
    if remove_delegates {
        assert_eq!(frontmatter.allowed_subagents, Some(Vec::new()));
        assert_eq!(frontmatter.pane, Some(false));
        assert_eq!(deny_line(&settled, "allowed-subagents:"), "");
        assert_eq!(
            deny_line(&settled, "deny-tools:"),
            "deny-tools: delegate_subagent, subagent, get_subagent_result, steer_subagent, stop-subagent, bash"
        );
    } else {
        assert_eq!(
            frontmatter.allowed_subagents,
            Some(vec!["scout".to_owned(), "absent".to_owned()])
        );
        assert_eq!(frontmatter.pane, None);
        assert_eq!(
            deny_line(&settled, "allowed-subagents:"),
            "allowed-subagents: scout"
        );
        assert_eq!(deny_line(&settled, "deny-tools:"), current);
    }
    assert!(settled.contains("My body."));
    assert!(!settled.contains(BANNER));
    assert!(settled.contains("Read the update."), "{settled}");
    assert!(!settled.contains("Read the brief first."), "{settled}");
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_pi_fork_keeps_the_declared_pane_when_the_old_render_cannot_be_verified() {
    let harness = HarnessId::Pi;
    let w = local_agent_world(
        "'pi'",
        "---\nname: rev\ndescription: agent rev\nmodel: standard\n---\nUpstream body.\n",
        "",
        "",
    );
    let file = rendered(&w, harness, "rev");
    edit_body(&file);
    fs::write(
        manifest::manifest_path(&w.env, &w.scope),
        format!(
            "{}\n[agent-frontmatter.pi.rev]\npane = true\n",
            manifest_text(&w)
        ),
    )
    .unwrap();

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    let settled = fs::read_to_string(&file).unwrap();
    assert!(settled.contains("My body."), "{settled}");
    assert_eq!(deny_line(&settled, "pane:"), "pane: true");
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_pi_fork_refuses_to_drop_an_unverified_native_pane() {
    let harness = HarnessId::Pi;
    let w = local_agent_world(
        "'pi'",
        ROLELESS,
        "",
        "[agent-launch-instructions]\nrev = 'Read the old instructions.'\n",
    );
    let file = rendered(&w, harness, "rev");
    let installed = fs::read_to_string(&file).unwrap();
    assert_eq!(deny_line(&installed, "pane:"), "");
    edit_line(&file, "\n---\n\n", "\npane: true\n---\n\n");
    edit_body(&file);
    let manifest_path = manifest::manifest_path(&w.env, &w.scope);
    edit_line(
        &manifest_path,
        "Read the old instructions.",
        "Read the new instructions.",
    );
    let edited = fs::read_to_string(&file).unwrap();
    let manifest = fs::read(&manifest_path).unwrap();
    let record_path = lock_path(&w.env, &w.scope);
    let record = fs::read(&record_path).unwrap();

    let error = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness).unwrap_err();
    assert!(matches!(error, CoreError::ForkWidensAccess { name, .. } if name == "rev"));
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    assert_eq!(fs::read(&manifest_path).unwrap(), manifest);
    assert_eq!(fs::read(&record_path).unwrap(), record);
    assert!(!captured(&w, "rev").exists());
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_legacy_fork_keeps_a_deny_whose_mutable_catalog_provenance_is_unproved() {
    for (harness, before, after, source, header) in [
        (
            HarnessId::Claude,
            "[role-policy.claude.reviewer]\ndeny-tools = ['AskUserQuestion']\n",
            "",
            "---\nname: rev\ndescription: agent rev\nrole: reviewer\nmodel: inherit\n---\nUpstream body.\n",
            "model: inherit\nbackground: true\ndisallowedTools: Agent, AskUserQuestion\n",
        ),
        (
            HarnessId::Pi,
            "[role-policy]\n[agent-frontmatter.pi.rev]\ndeny-tools = ['stop-subagent']\n",
            "[role-policy]\n",
            "---\nname: rev\ndescription: agent rev\nrole: planner\nmodel: standard\n---\nUpstream body.\n",
            "deny-tools: subagent, get_subagent_result, steer_subagent, stop_subagent, delegate_subagent\nmodel: standard\npane: true\n",
        ),
    ] {
        let w = local_agent_world(&format!("'{}'", harness.name()), source, before, "");
        let file = rendered(&w, harness, "rev");
        fs::write(&file, format!("---\nname: rev\ndescription: \"agent rev\"\n{header}---\n\n{BANNER}\n\nUpstream body.\n")).unwrap();
        record_previous_agent_render(&w, &file, harness);
        edit_body(&file);
        fs::write(w.upstream.join("kendex.toml"), after).unwrap();
        let edited = fs::read_to_string(&file).unwrap();
        let manifest = manifest_text(&w);
        let refused = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness).unwrap_err();
        assert!(
            matches!(refused, CoreError::ForkWidensAccess { .. }),
            "{refused:?}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), edited);
        assert_eq!(manifest_text(&w), manifest);
        assert!(!captured(&w, "rev").exists());
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_pi_fork_preserves_the_meaning_of_a_native_pane_edit() {
    let harness = HarnessId::Pi;
    for (spelling, representable) in [
        ("pane: \"yes\"", true),
        ("persistentPane: true", true),
        ("pane: 1", false),
    ] {
        let w = local_agent_world(
            "'pi'",
            ROLELESS,
            "",
            "[agent-frontmatter.pi.rev]\npane = true\n",
        );
        let file = rendered(&w, harness, "rev");
        edit_body(&file);
        edit_line(&file, "pane: true", spelling);
        let edited = fs::read_to_string(&file).unwrap();
        let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness);
        if representable {
            apply::execute(&w.env, &plan.unwrap()).unwrap();
            resettle(&w);
            let settled = fs::read_to_string(&file).unwrap();
            assert!(settled.contains("My body."), "{settled}");
            assert_eq!(deny_line(&settled, "pane:"), "pane: true");
        } else {
            assert!(matches!(plan, Err(CoreError::ForkWidensAccess { .. })));
            assert_eq!(fs::read_to_string(&file).unwrap(), edited);
            assert!(!captured(&w, "rev").exists());
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_pi_fork_keeps_color_and_delegate_removals_after_updates() {
    #[derive(PartialEq)]
    enum Change {
        None,
        Disable,
        Description,
        Unverified,
        ExplicitEmpty,
    }
    for change in [
        Change::None,
        Change::Disable,
        Change::Description,
        Change::Unverified,
        Change::ExplicitEmpty,
    ] {
        let declared = if change == Change::Unverified {
            "['scout', 'future']"
        } else {
            "['scout']"
        };
        let w = local_agent_world_with_delegates(
            "\"pi\"",
            "---\nname: rev\ndescription: agent rev\ncolor: orange\n---\nUpstream body.\n",
            &format!(
                "[agent-frontmatter.pi.rev]\nallowed-subagents = {declared}\ncolor = 'green'\n"
            ),
            "",
            &["scout"],
        );
        let caller = rendered(&w, HarnessId::Pi, "rev");
        let scout = rendered(&w, HarnessId::Pi, "scout");
        assert!(scout.is_file());
        let installed = fs::read_to_string(&caller).unwrap();
        assert_eq!(deny_line(&installed, "deny-tools:"), "");
        assert_eq!(deny_line(&installed, "color:"), "color: green");
        assert_eq!(
            deny_line(&installed, "allowed-subagents:"),
            "allowed-subagents: scout"
        );

        let mut edited = installed
            .replace("color: green\n", "")
            .replace("allowed-subagents: scout\n", "");
        if change == Change::Description {
            edited = edited.replace(
                &deny_line(&installed, "description:"),
                "description: 'Locally edited description'",
            );
        }
        fs::write(&caller, &edited).unwrap();
        let disabled = matches!(change, Change::Disable | Change::Unverified);
        let path = manifest::manifest_path(&w.env, &w.scope);
        if disabled {
            edit_line(&path, "[agents.scout]", "[agents.scout]\nenabled = false");
            resettle(&w);
            assert!(!scout.exists());
            assert!(scout.with_file_name("scout.md.disabled").exists());
            assert_eq!(fs::read_to_string(&caller).unwrap(), edited);
        }
        if change == Change::ExplicitEmpty {
            let manifest = manifest_text(&w);
            fs::write(
                &path,
                format!("{manifest}\n[agent-frontmatter.pi.rev]\nallowed-subagents = []\n"),
            )
            .unwrap();
            resettle(&w);
            assert!(scout.is_file());
            assert_eq!(fs::read_to_string(&caller).unwrap(), edited);
        }
        let try_fork = || fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Pi);
        if matches!(change, Change::Unverified | Change::ExplicitEmpty) {
            let manifest_before = fs::read(&path).unwrap();
            assert!(matches!(
                try_fork(),
                Err(CoreError::ForkWidensAccess { .. })
            ));
            assert_eq!(fs::read(&path).unwrap(), manifest_before);
            assert_eq!(fs::read_to_string(&caller).unwrap(), edited);
            assert!(!captured(&w, "rev").exists());
            continue;
        }

        fs::write(
            &caller,
            edited.replacen("---\n", "---\ndeny-tools: read\n", 1),
        )
        .unwrap();
        assert!(matches!(
            try_fork(),
            Err(CoreError::ForkWidensAccess { .. })
        ));

        fs::write(&caller, edited).unwrap();
        apply::execute(&w.env, &try_fork().unwrap()).unwrap();
        resettle(&w);
        if disabled {
            edit_line(
                &path,
                "[agents.scout]\nenabled = false",
                "[agents.scout]\nenabled = true",
            );
            resettle(&w);
        }
        let assert_removals = |rendering: &str| {
            assert_eq!(deny_line(rendering, "allowed-subagents:"), "");
            assert_eq!(deny_line(rendering, "color:"), "");
            assert!(scout.is_file());
        };
        assert_removals(&fs::read_to_string(&caller).unwrap());

        let source = captured(&w, "rev");
        edit_line(&source, "color: orange", "color: red");
        edit_line(&source, "Upstream body.", "Updated fork body.");
        resettle(&w);
        let updated = fs::read_to_string(&caller).unwrap();
        assert!(updated.contains("Updated fork body."));
        assert_removals(&updated);
    }
}
