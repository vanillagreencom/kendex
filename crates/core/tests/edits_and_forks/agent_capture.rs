use std::fs;

use super::*;

type InstructionCase = (
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    bool,
);

const INSTRUCTION_CASES: [InstructionCase; 10] = [
    (
        "specific additional newline",
        "rev = \"Specific rule.\\n\"\n",
        None,
        Some("Specific rule.\n"),
        false,
    ),
    (
        "specific launch newline",
        "rev = \"Specific rule.\\n\"\n",
        Some("Specific rule.\n"),
        None,
        false,
    ),
    (
        "specific launch newline with editor CRLF",
        "rev = \"Specific rule.\\n\"\n",
        Some("Specific rule.\n"),
        None,
        true,
    ),
    (
        "specific launch spaces tabs and carriage returns",
        "rev = \"Specific rule. \\t\\r\"\n",
        Some("Specific rule. \t\r"),
        None,
        false,
    ),
    (
        "shared all launch newline",
        "all = \"Shared rule.\\n\"\n",
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n\n<!-- kendex:shared-instructions:end -->",
        ),
        None,
        false,
    ),
    (
        "shared star additional newline",
        "\"*\" = \"Shared rule.\\n\"\n",
        None,
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n\n<!-- kendex:shared-instructions:end -->",
        ),
        false,
    ),
    (
        "shared all precedes star",
        "all = \"Shared rule.\\n\"\n\"*\" = \"Unused shared rule.\\n\"\n",
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n\n<!-- kendex:shared-instructions:end -->",
        ),
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n\n<!-- kendex:shared-instructions:end -->",
        ),
        false,
    ),
    (
        "shared and specific spaces tabs carriage returns and newlines",
        "all = \"Shared rule. \\t\\r\\n\"\nrev = \"Specific rule. \\t\\r\\n\"\n",
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule. \t\r\n\n<!-- kendex:shared-instructions:end -->\n\nSpecific rule. \t\r\n",
        ),
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule. \t\r\n\n<!-- kendex:shared-instructions:end -->\n\nSpecific rule. \t\r\n",
        ),
        false,
    ),
    (
        "current normalized shared and specific instructions",
        "all = \"Shared rule. \\t\\r\\n\"\nrev = \"Specific rule. \\t\\r\\n\"\n",
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n<!-- kendex:shared-instructions:end -->\n\nSpecific rule.",
        ),
        Some(
            "<!-- kendex:shared-instructions:start -->\nShared rule.\n<!-- kendex:shared-instructions:end -->\n\nSpecific rule.",
        ),
        false,
    ),
    (
        "leading whitespace and editor CRLF",
        "\"*\" = \"\\n  Shared rule.\\n\"\nrev = \"\\n  Specific rule.\\n\"\n",
        Some(
            "<!-- kendex:shared-instructions:start -->\n\n  Shared rule.\n\n<!-- kendex:shared-instructions:end -->\n\n\n  Specific rule.\n",
        ),
        Some(
            "<!-- kendex:shared-instructions:start -->\n\n  Shared rule.\n\n<!-- kendex:shared-instructions:end -->\n\n\n  Specific rule.\n",
        ),
        true,
    ),
];

/// The shipped renderers accepted instruction strings with their original
/// trailing whitespace. Forking those files must not turn project rules
/// into source text that survives removal of the manifest's instructions.
#[test]
fn historical_instruction_whitespace_is_not_captured_by_either_fork_route() {
    for case in INSTRUCTION_CASES {
        for harness in [HarnessId::Claude, HarnessId::Gemini, HarnessId::Pi] {
            for beside in [false, true] {
                for disabled in [false, true] {
                    assert_instruction_capture(case, harness, beside, disabled);
                }
            }
        }
    }
}

fn instruction_file(w: &World, harness: HarnessId, name: &str, disabled: bool) -> PathBuf {
    let path = rendered(w, harness, name);
    if disabled {
        path.with_extension("md.disabled")
    } else {
        path
    }
}

#[allow(clippy::unwrap_used)]
fn instruction_capture_world(case: InstructionCase, harness: HarnessId, disabled: bool) -> World {
    use kendex_core::manifest::FrontmatterOverrides;
    use kendex_core::render::agent::{EffectiveAgent, generate, parse_source_agent};
    use kendex_core::render::permission::PermissionIntent;

    let (_, entries, launch, additional, crlf) = case;
    let mut project = format!("enabled = {}\n\n", !disabled);
    if launch.is_some() {
        project.push_str(&format!("[agent-launch-instructions]\n{entries}\n"));
    }
    if additional.is_some() {
        project.push_str(&format!("[agent-additional-instructions]\n{entries}\n"));
    }
    let w = local_agent_world(
        &format!("\"{}\"", harness.name()),
        "---\nname: rev\ndescription: agent rev\n---\nUpstream body.\n",
        "",
        &project,
    );
    let source =
        parse_source_agent("---\nname: rev\ndescription: agent rev\n---\nMy body.\n").unwrap();
    // Drive the unchanged renderer with the exact merged strings
    // from the release that wrote this installation.
    let effective = EffectiveAgent {
        source: &source,
        harness,
        scope: &w.scope,
        skills: vec![],
        overrides: FrontmatterOverrides::default(),
        model_classes: Default::default(),
        model_bindings: Default::default(),
        permissions: PermissionIntent::Unspecified,
        launch_instructions: launch.map(str::to_owned),
        additional_instructions: additional.map(str::to_owned),
        custom_hooks: vec![],
        role_policy: None,
    };
    let legacy = generate(&effective, None).unwrap().text;
    let legacy = if crlf {
        legacy.replace('\n', "\r\n")
    } else {
        legacy
    };
    fs::write(instruction_file(&w, harness, "rev", disabled), legacy).unwrap();
    w
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_fork_keeps_relative_link_targets_after_capture_and_apply() {
    for harness in [HarnessId::Claude, HarnessId::Gemini, HarnessId::Pi] {
        for (name, source_prefix) in [
            ("rev", "../"),
            ("rev-mine", "../"),
            ("plugin/rev-mine", "../../"),
        ] {
            let w = agent_world(
                &format!("\"{}\"", harness.name()),
                "---\nname: rev\ndescription: Agent\n---\nUpstream body.\n\n[skill](../.agents/skills/s/workflows/w.md#part)\n`../.agents/skills/s/workflows/w.md § Part`\n",
                "",
                "",
            );
            let file = rendered(&w, harness, "rev");
            let before = fs::read_to_string(&file).unwrap();
            assert!(before.contains("[skill](../../.agents/skills/s/workflows/w.md#part)"));
            assert!(before.contains("`../../.agents/skills/s/workflows/w.md § Part`"));
            edit_body(&file);
            let edited = fs::read_to_string(&file).unwrap();
            let plan = if name != "rev" {
                fork::fork_beside(
                    &w.env,
                    &w.scope,
                    ItemKind::Agent,
                    "rev",
                    harness,
                    name,
                    None,
                )
            } else {
                fork::fork(&w.env, &w.scope, ItemKind::Agent, name, harness)
            }
            .unwrap();
            apply::execute(&w.env, &plan).unwrap();
            resettle(&w);
            let source = fs::read_to_string(captured(&w, name)).unwrap();
            assert!(
                source.contains(&format!(
                    "[skill]({source_prefix}.agents/skills/s/workflows/w.md#part)"
                )),
                "{source}"
            );
            assert!(
                source.contains(&format!(
                    "`{source_prefix}.agents/skills/s/workflows/w.md § Part`"
                )),
                "{source}"
            );
            let after = fs::read_to_string(rendered(
                &w,
                harness,
                &kendex_core::harness::rendered_name(harness, name),
            ))
            .unwrap();
            assert!(
                after.contains("[skill](../../.agents/skills/s/workflows/w.md#part)"),
                "{after}"
            );
            assert!(
                after.contains("`../../.agents/skills/s/workflows/w.md § Part`"),
                "{after}"
            );
            if name == "rev" {
                assert_eq!(after, edited);
            }
        }
    }
}

#[allow(clippy::unwrap_used)]
fn assert_instruction_capture(
    case: InstructionCase,
    harness: HarnessId,
    beside: bool,
    disabled: bool,
) {
    use kendex_core::render::agent::parse_source_agent;

    let (label, _, _, _, _) = case;
    let w = instruction_capture_world(case, harness, disabled);
    let name = if beside { "rev-mine" } else { "rev" };
    let plan = if beside {
        fork::fork_beside(
            &w.env,
            &w.scope,
            ItemKind::Agent,
            "rev",
            harness,
            name,
            None,
        )
    } else {
        fork::fork(&w.env, &w.scope, ItemKind::Agent, name, harness)
    }
    .unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    let local = fs::read_to_string(captured(&w, name)).unwrap();
    let local = parse_source_agent(&local).unwrap();
    assert_eq!(
        local.body, "My body.\n",
        "{label}: {harness:?}, beside={beside}, disabled={disabled}"
    );

    let mut manifest = manifest_of(&w);
    manifest.agent_launch_instructions.clear();
    manifest.agent_additional_instructions.clear();
    fs::write(
        manifest::manifest_path(&w.env, &w.scope),
        toml::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    resettle(&w);
    let after = fs::read_to_string(instruction_file(&w, harness, name, disabled)).unwrap();
    for rule in ["Shared rule.", "Specific rule."] {
        assert!(!after.contains(rule), "{label}: {after}");
    }
    assert!(after.ends_with("My body.\n"), "{label}: {after:?}");
}

/// The rendered body is the fork's source. A Gemini tool name therefore
/// stays a Gemini tool name when Claude renders the fork, while generated
/// sections still come from the manifest exactly once.
#[test]
#[allow(clippy::unwrap_used)]
fn a_gemini_fork_keeps_its_words_and_one_copy_of_each_generated_section() {
    let w = world();
    write_skill(&w.upstream, "recon", "Recon.");
    write_agent(&w.upstream, "rev", "Use the Read tool.\n\nUpstream body.");
    fs::write(
        w.upstream.join("kendex.toml"),
        format!("agent-prompt-prefix = {BANNER:?}\n[agent-skills]\nrev = [\"recon\"]\n"),
    )
    .unwrap();
    commit(&w.upstream, "one");

    let path = manifest::manifest_path(&w.env, &w.scope);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{REPO}\"\n\n[install]\nharnesses = [\"claude\", \"gemini\"]\nmethod = \"symlink\"\n\n[agents.rev]\nsource = \"cat\"\n\n[skills.recon]\nsource = \"cat\"\n\n[agent-launch-instructions]\nrev = \"Read the brief first.\"\n\n[agent-additional-instructions]\nrev = \"Say what you changed.\"\n\n[[custom-hooks]]\nname = \"check\"\nevent = \"PreToolUse\"\ncommand = \"./scripts/check.sh\"\nagents = [\"rev\"]\n"
        ),
    )
    .unwrap();
    sync_and_apply(&w);

    let gemini_path = rendered(&w, HarnessId::Gemini, "rev");
    let before = fs::read_to_string(&gemini_path).unwrap();
    assert!(before.contains("Use the read_file tool."), "{before}");
    edit_body(&gemini_path);

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Gemini).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert!(source.contains("Use the read_file tool."), "{source}");
    assert!(!source.contains("Use the Read tool."), "{source}");
    for section in [
        "## Launch Instructions",
        "## Additional Instructions",
        "## Required Skills",
        "## Safety: PreToolUse on every match",
    ] {
        assert_eq!(times(&source, section), 0, "{section}: {source}");
    }

    let gemini = fs::read_to_string(&gemini_path).unwrap();
    for section in [
        "## Launch Instructions",
        "## Additional Instructions",
        "## Required Skills",
        "## Safety: PreToolUse on every match",
    ] {
        assert_eq!(times(&gemini, section), 1, "{section}: {gemini}");
    }

    let claude = fs::read_to_string(rendered(&w, HarnessId::Claude, "rev")).unwrap();
    assert!(claude.contains("Use the read_file tool."), "{claude}");
    for text in [&gemini, &claude] {
        assert_eq!(banners(text), 1, "{text}");
        assert_eq!(times(text, "My body."), 1, "{text}");
    }
}

/// The other half of the ruling: an edited Claude rendering forks and
/// renders again byte for byte. The wrapper the render put around the
/// prose comes off whole and goes back on whole, so nothing about the
/// person's edit shifts and no generated section doubles.
#[test]
#[allow(clippy::unwrap_used)]
fn a_claude_fork_renders_back_the_bytes_it_was_captured_from() {
    let w = world();
    write_skill(&w.upstream, "recon", "Recon.");
    write_agent(&w.upstream, "rev", "Upstream body.");
    fs::write(
        w.upstream.join("kendex.toml"),
        "[agent-skills]\nrev = [\"recon\"]\n",
    )
    .unwrap();
    commit(&w.upstream, "one");
    let path = manifest::manifest_path(&w.env, &w.scope);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{REPO}\"\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"symlink\"\n\n[agents.rev]\nsource = \"cat\"\n\n[skills.recon]\nsource = \"cat\"\n\n[agent-launch-instructions]\nrev = \"Read the brief first.\"\n"
        ),
    )
    .unwrap();
    sync_and_apply(&w);

    let file = rendered(&w, HarnessId::Claude, "rev");
    let before = fs::read_to_string(&file).unwrap();
    assert!(before.contains("Read the brief first."), "{before}");
    assert_eq!(times(&before, "## Launch Instructions"), 1, "{before}");
    edit_body(&file);
    let edited = fs::read_to_string(&file).unwrap();

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    assert!(audit(&w.env, &w.scope).unwrap().drift.is_empty());
}

/// A body can quote the catalog's declared prompt prefix in a code block.
/// Capture takes off the wrapper and keeps the example in the source.
#[test]
#[allow(clippy::unwrap_used)]
fn a_banner_line_the_body_spells_as_an_example_is_kept() {
    let example = format!("    {BANNER}");
    let w = agent_world(
        "\"claude\"",
        &format!(
            "---\nname: rev\ndescription: agent rev\n---\nUpstream body. Every rendering opens with:\n\n{example}\n"
        ),
        &format!("agent-prompt-prefix = {BANNER:?}\n"),
        "",
    );
    let file = rendered(&w, HarnessId::Claude, "rev");
    let text = fs::read_to_string(&file).unwrap();
    // The generated banner, and the person's example of one.
    assert_eq!(banners(&text), 2, "{text}");
    edit_body(&file);

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert_eq!(
        banners(&source),
        1,
        "the example is the person's own line and the capture took it for the renderer's: {source}"
    );
    assert!(
        source.contains(&example),
        "the example keeps the indent that makes it a code block: {source}"
    );

    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(banners(&text), 2, "{text}");
    assert_eq!(
        times(&text, "My body. Every rendering opens with:"),
        1,
        "{text}"
    );
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_gemini_fork_strips_the_recorded_legacy_banner_and_launch_wrapper() {
    let example = format!("    {BANNER}");
    let w = agent_world(
        "\"gemini\"",
        &format!("---\nname: rev\ndescription: agent rev\n---\nUpstream body.\n\n{example}\n"),
        "",
        "[agent-launch-instructions]\nrev = 'Read the brief first.'\n",
    );
    let file = rendered(&w, HarnessId::Gemini, "rev");
    let current = fs::read_to_string(&file).unwrap();
    let legacy = current.replace(
        "## Launch Instructions",
        &format!("{BANNER}\n\n## Launch Instructions"),
    );
    fs::write(&file, &legacy).unwrap();
    record_previous_agent_render(&w, &file, HarnessId::Gemini);
    edit_body(&file);

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Gemini).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    replace_launch(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert!(!source.contains("## Launch Instructions"));
    assert_eq!(banners(&source), 1);
    assert!(source.contains(&example));
    let final_render = fs::read_to_string(&file).unwrap();
    assert!(final_render.contains("My body."));
    assert_eq!(times(&final_render, "## Launch Instructions"), 1);
    assert_eq!(banners(&final_render), 1);
    assert!(final_render.contains("Read the update."), "{final_render}");
    assert!(
        !final_render.contains("Read the brief first."),
        "{final_render}"
    );
}

#[allow(clippy::unwrap_used)]
fn replace_launch(w: &World) {
    let mut manifest = manifest_of(w);
    manifest
        .agent_launch_instructions
        .insert("rev".to_owned(), "Read the update.".to_owned());
    fs::write(
        manifest::manifest_path(&w.env, &w.scope),
        toml::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    resettle(w);
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_claude_fork_strips_the_recorded_legacy_banner_and_launch_wrapper() {
    let launch = "[agent-launch-instructions]\nrev = \"\"\"\nRead the brief first.\n\"\"\"\n";
    for recorded_ending in ["", "\n"] {
        assert_legacy_claude_wrapper(launch, recorded_ending, false, false, false, 1);
    }
    assert_legacy_claude_wrapper(launch, "", true, false, false, 1);
}

#[test]
fn a_claude_fork_keeps_an_authored_banner_at_the_start_of_the_body() {
    for authored_banners in [1, 2] {
        assert_legacy_claude_wrapper("", "", false, false, false, authored_banners);
        assert_legacy_claude_wrapper("", "", false, true, true, authored_banners);
        for launch in [
            "",
            "[agent-launch-instructions]\nrev = 'Read the brief first.'\n",
        ] {
            assert_legacy_claude_wrapper(launch, "", false, true, false, authored_banners);
        }
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_claude_fork_keeps_an_authored_footer_at_the_end_of_the_body() {
    for authored_footers in [1, 2] {
        assert_legacy_claude_footer(authored_footers);
    }
}

#[allow(clippy::unwrap_used)]
fn assert_legacy_claude_footer(authored_footers: usize) {
    let footer = "\n\n## Additional Instructions\n\nAuthored ending.";
    let authored = footer.repeat(authored_footers);
    let w = local_agent_world(
        "'claude'",
        &format!(
            "---\nname: rev\ndescription: agent rev\nrole: planner\nmodel: inherit\n---\nUpstream body.{authored}\n"
        ),
        "",
        "[agent-additional-instructions]\nrev = 'Authored ending.'\n",
    );
    let file = rendered(&w, HarnessId::Claude, "rev");
    let legacy = format!(
        "---\nname: rev\ndescription: \"agent rev\"\nmodel: inherit\nbackground: false\ndisallowedTools: Agent\n---\n\n{BANNER}\n\nUpstream body.{authored}{footer}\n"
    );
    fs::write(&file, &legacy).unwrap();
    record_previous_agent_render(&w, &file, HarnessId::Claude);
    let generated = format!("{footer}\n");
    fs::write(
        &file,
        format!("{}\n", legacy.strip_suffix(&generated).unwrap()),
    )
    .unwrap();
    edit_body(&file);
    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    edit_line(
        &manifest::manifest_path(&w.env, &w.scope),
        "Authored ending.",
        "Updated instruction.",
    );
    resettle(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert!(source.contains(footer), "{source}");
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(times(&text, "Authored ending."), authored_footers, "{text}");
    assert_eq!(times(&text, "Updated instruction."), 1, "{text}");
}

#[allow(clippy::unwrap_used)]
fn assert_legacy_claude_wrapper(
    launch: &str,
    recorded_ending: &str,
    edited_settings: bool,
    removed_wrapper: bool,
    crlf_body: bool,
    authored_banners: usize,
) {
    let authored = if removed_wrapper || launch.is_empty() {
        format!(
            "{}Upstream body.\n",
            format!("{BANNER}\n\n").repeat(authored_banners)
        )
    } else {
        format!("Upstream body.\n\n    {BANNER}\n")
    };
    let authored = if crlf_body {
        authored.replace('\n', "\r\n")
    } else {
        authored
    };
    let w = local_agent_world(
        "'claude'",
        &format!("---\nname: rev\ndescription: agent rev\nrole: planner\n---\n{authored}"),
        "",
        launch,
    );
    let file = rendered(&w, HarnessId::Claude, "rev");
    let mut wrapper = format!("{BANNER}\n\n");
    if !launch.is_empty() {
        wrapper.push_str(&format!(
            "## Launch Instructions\n\nRead the brief first.{recorded_ending}\n\n"
        ));
    }
    let legacy = format!(
        "---\nname: rev\ndescription: \"agent rev\"\nmodel: sonnet\nbackground: false\ndisallowedTools: Agent\n---\n\n{wrapper}{}\n",
        authored.trim_end(),
    );
    fs::write(&file, &legacy).unwrap();
    record_previous_agent_render(&w, &file, HarnessId::Claude);
    if removed_wrapper {
        let edited = legacy.replacen(&wrapper, "", 1);
        let edited = if crlf_body {
            edited.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            edited
        };
        fs::write(&file, edited).unwrap();
    }
    edit_body(&file);
    if edited_settings {
        edit_line(&file, "model: sonnet", "model: haiku");
        edit_line(&file, "background: false", "background: true");
        edit_line(&file, "Read the brief first.", "My own launch note.");
    }

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    replace_launch(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    let expected_banners = authored_banners + usize::from(edited_settings);
    assert_eq!(banners(&source), expected_banners, "{source}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("My body."), "{text}");
    assert!(text.contains("Read the update."), "{text}");
    assert_eq!(banners(&text), expected_banners, "{text}");
    assert!(!text.contains("Read the brief first."), "{text}");
    if edited_settings {
        assert_eq!(deny_line(&text, "model:"), "model: haiku");
        assert_eq!(deny_line(&text, "background:"), "background: true");
        assert!(
            source.contains(&format!(
                "{BANNER}\n\n## Launch Instructions\n\nMy own launch note."
            )),
            "{source}"
        );
    } else {
        assert_eq!(deny_line(&text, "model:"), "model: inherit");
        assert_eq!(deny_line(&text, "background:"), "");
        assert_eq!(times(&text, "## Launch Instructions"), 1, "{text}");
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_fork_does_not_capture_legacy_inferred_skills() {
    for harness in [HarnessId::Claude, HarnessId::Gemini, HarnessId::Pi] {
        for (inferred, assignment) in [
            ("github", "[agent-skills]\nrev = ['authored']\n"),
            ("rev-guide", "[role-skills]\nplanner = ['authored']\n"),
        ] {
            assert_legacy_skills_capture(harness, inferred, assignment);
        }
    }
}

#[allow(clippy::unwrap_used)]
fn assert_legacy_skills_capture(harness: HarnessId, inferred: &str, assignment: &str) {
    // An old explicit agent row suppressed prefix inference. An explicit
    // planner row supplied the authored skill alongside a prefix instead.
    let pi_denies = if harness == HarnessId::Pi {
        "[agent-frontmatter.pi.rev]\ndeny-tools = ['subagent', 'get_subagent_result', 'steer_subagent', 'stop_subagent', 'delegate_subagent']\n"
    } else {
        ""
    };
    let w = agent_world(
        &format!("'{}'", harness.name()),
        "---\nname: rev\ndescription: agent rev\nmodel: standard\nrole: planner\n---\nUpstream body.\n",
        &format!("{assignment}[role-policy]\n{pi_denies}"),
        "[agent-launch-instructions]\nrev = 'Read the brief first.'\n",
    );
    for skill in ["authored", inferred] {
        write_skill(&w.upstream, skill, "Skill body.");
    }
    commit(&w.upstream, "skills");
    sync_and_apply(&w);
    let file = rendered(&w, harness, "rev");
    let text = fs::read_to_string(&file).unwrap();
    let mut legacy = text.replacen(
        "## Launch Instructions",
        &format!("{BANNER}\n\n## Launch Instructions"),
        1,
    );
    if harness == HarnessId::Claude {
        let model = deny_line(&legacy, "model:");
        legacy = legacy.replacen(&model, &format!("{model}\nbackground: false"), 1);
        legacy = legacy.replacen(
            "skills: authored",
            &format!("skills: authored, {inferred}"),
            1,
        );
    } else {
        let skill = legacy
            .lines()
            .find(|line| line.starts_with("- authored:"))
            .unwrap();
        let row = skill.replace("authored", inferred);
        legacy = legacy.replacen(skill, &format!("{skill}\n{row}"), 1);
        if harness == HarnessId::Pi {
            legacy = legacy.replacen("\n---\n\n", "\npane: true\n---\n\n", 1);
        }
    }
    fs::write(&file, legacy).unwrap();
    record_previous_agent_render(&w, &file, harness);
    let path = lock_path(&w.env, &w.scope);
    let mut lock = load_lock(&path).unwrap();
    let key = kendex_core::lock::entry_key(ItemKind::Agent, "rev", harness);
    lock.entries.get_mut(&key).unwrap().upstream_skills =
        Some(vec!["authored".to_owned(), inferred.to_owned()]);
    kendex_core::lock::save(&path, &lock).unwrap();
    edit_body(&file);

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", harness).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);
    replace_launch(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert!(!source.contains("authored"), "{harness:?}: {source}");
    assert!(!source.contains(inferred), "{harness:?}: {source}");
    assert!(!source.contains(BANNER), "{harness:?}: {source}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("My body."), "{harness:?}: {text}");
    assert_eq!(times(&text, "Read the update."), 1, "{harness:?}: {text}");
    assert!(!text.contains(inferred), "{harness:?}: {text}");
    let authored_row = if harness == HarnessId::Claude {
        "skills: authored"
    } else {
        "- authored:"
    };
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with(authored_row))
            .count(),
        1,
        "{harness:?}: {text}"
    );
}

/// A rendering an editor saved with CRLF endings is still that rendering.
/// The wrapper comes off, so nothing it wrote stands twice after the next
/// render, and the lines the person kept still end the way they saved
/// them — the half that proves the cut came off their own text.
#[test]
#[allow(clippy::unwrap_used)]
fn a_crlf_rendering_forks_with_its_wrapper_off_and_its_endings_kept() {
    let w = world();
    write_agent(&w.upstream, "rev", "Upstream body.\n\nSecond line.");
    fs::write(
        w.upstream.join("kendex.toml"),
        format!("agent-prompt-prefix = {BANNER:?}\n"),
    )
    .unwrap();
    commit(&w.upstream, "one");
    let path = manifest::manifest_path(&w.env, &w.scope);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{REPO}\"\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"symlink\"\n\n[agents.rev]\nsource = \"cat\"\n\n[agent-launch-instructions]\nrev = \"Read the brief first.\"\n\n[agent-additional-instructions]\nrev = \"Say what you changed.\"\n"
        ),
    )
    .unwrap();
    sync_and_apply(&w);

    let file = rendered(&w, HarnessId::Claude, "rev");
    let text = fs::read_to_string(&file).unwrap();
    for (section, count) in [
        ("## Launch Instructions", 1),
        ("## Additional Instructions", 1),
    ] {
        assert_eq!(times(&text, section), count, "{section}: {text}");
    }
    assert_eq!(banners(&text), 1, "{text}");
    // What an editor that rewrites line endings leaves behind: every one
    // of them, frontmatter and body alike.
    let crlf = text
        .replace("Upstream body.", "My body.")
        .replace('\n', "\r\n");
    fs::write(&file, &crlf).unwrap();

    let plan = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
    apply::execute(&w.env, &plan).unwrap();
    resettle(&w);

    let source = fs::read_to_string(captured(&w, "rev")).unwrap();
    assert_eq!(
        banners(&source),
        0,
        "the wrapper has to come off a CRLF rendering too: {source:?}"
    );
    for section in ["## Launch Instructions", "## Additional Instructions"] {
        assert_eq!(times(&source, section), 0, "{section}: {source:?}");
    }
    assert!(
        source.contains("My body.\r\n"),
        "the kept line keeps the ending it was saved with: {source:?}"
    );

    let after = fs::read_to_string(&file).unwrap();
    assert_eq!(banners(&after), 1, "{after}");
    for section in ["## Launch Instructions", "## Additional Instructions"] {
        assert_eq!(times(&after, section), 1, "{section}: {after}");
    }
}

/// A fork reads the record of the install to place an agent's required
/// skills, so a record it cannot read is raised rather than treated as an
/// empty one. Falling back would rewrite every skill path in the captured
/// agent from the scope default — a guess, written over the person's file.
/// How a skill was delivered is this machine's half of the record, and a
/// clone or a cleared cache holds none. The fork refuses rather than read
/// the manifest's answer — a set member carries the set's delivery and no
/// `[skills.<name>]` table, so that answer is a guess written over the
/// person's file — and goes through once an apply here has recorded it.
#[test]
#[allow(clippy::unwrap_used)]
fn a_fork_refuses_an_unrecorded_delivery_rather_than_guessing_the_paths() {
    let w = world();
    write_skill(&w.upstream, "recon", "Recon.");
    write_agent(&w.upstream, "rev", "Upstream body.");
    fs::write(
        w.upstream.join("kendex.toml"),
        "[agent-skills]\nrev = [\"recon\"]\n",
    )
    .unwrap();
    commit(&w.upstream, "one");
    let path = manifest::manifest_path(&w.env, &w.scope);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{REPO}\"\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"symlink\"\n\n[agents.rev]\nsource = \"cat\"\n\n[skills.recon]\nsource = \"cat\"\n"
        ),
    )
    .unwrap();
    sync_and_apply(&w);
    edit_body(&rendered(&w, HarnessId::Claude, "rev"));

    let lock = lock_path(&w.env, &w.scope);
    fs::remove_file(kendex_core::lock::machine_path(&lock)).unwrap();
    let error = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude)
        .expect_err("a delivery this machine never recorded is refused");
    assert!(
        matches!(
            &error,
            kendex_core::error::CoreError::ForkDeliveryUnrecorded { name, skill }
                if name == "rev" && skill == "recon"
        ),
        "{error}"
    );

    // The apply the refusal names records the delivery, and the fork
    // settles on the record.
    let report = audit(&w.env, &w.scope).unwrap();
    apply::execute(&w.env, &report.plan).unwrap();
    fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Claude).unwrap();
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_fork_refuses_a_lock_it_cannot_read_rather_than_guessing_the_paths() {
    let w = world();
    write_skill(&w.upstream, "recon", "Recon.");
    write_agent(&w.upstream, "rev", "Upstream body.");
    fs::write(
        w.upstream.join("kendex.toml"),
        "[agent-skills]\nrev = [\"recon\"]\n",
    )
    .unwrap();
    commit(&w.upstream, "one");

    let path = manifest::manifest_path(&w.env, &w.scope);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "schema = 8\n\n[sources.cat]\nrepo = \"{REPO}\"\n\n[install]\nharnesses = [\"gemini\"]\nmethod = \"symlink\"\n\n[agents.rev]\nsource = \"cat\"\n\n[skills.recon]\nsource = \"cat\"\n"
        ),
    )
    .unwrap();
    sync_and_apply(&w);
    edit_body(&rendered(&w, HarnessId::Gemini, "rev"));

    // The same fork settles while the record is readable, so what the
    // corrupt one below changes is the record and nothing else.
    let lock = lock_path(&w.env, &w.scope);
    let good = fs::read_to_string(&lock).unwrap();
    fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Gemini).unwrap();

    fs::write(&lock, "{ not json").unwrap();
    let error = fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Gemini)
        .expect_err("a record this build cannot read is raised");
    assert!(
        matches!(error, kendex_core::error::CoreError::LockCorrupt { .. }),
        "{error}"
    );

    fs::write(&lock, good).unwrap();
    fork::fork(&w.env, &w.scope, ItemKind::Agent, "rev", HarnessId::Gemini).unwrap();
}
