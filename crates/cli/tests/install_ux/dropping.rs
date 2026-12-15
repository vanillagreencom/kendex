//! Dropping a tool from a project's list releases its install records.
//! Gemini's context setting stays because the shim record does not prove
//! ownership of the value.

use kendex_core::lock::{self, KeyedShim};

use super::{World, git, read, write};

/// A project installing a skill for Claude Code and Gemini CLI, with the
/// root `AGENTS.md` both tools read. One tool then leaves the list.
/// Dropping Gemini releases the keyed record and preserves the settings
/// bytes, including when kendex created the file. Claude Code keeps any
/// instruction file the person wrote. Another pass has no work.
#[test]
#[allow(clippy::unwrap_used)]
fn dropping_a_tool_releases_its_records_and_preserves_settings() {
    const GEMINI: &str = ".gemini/settings.json";
    const CLAUDE: &str = "CLAUDE.md";
    struct Row {
        what: &'static str,
        dropped: &'static str,
        /// A file of the person's, written and committed before the first
        /// apply, and what it holds.
        theirs: Option<(&'static str, &'static str)>,
    }
    for row in [
        Row {
            what: "Gemini, nothing of the person's",
            dropped: "gemini",
            theirs: None,
        },
        Row {
            what: "Gemini, a setting of the person's",
            dropped: "gemini",
            theirs: Some((GEMINI, "{\n  \"ui\": {\n    \"theme\": \"Dark\"\n  }\n}\n")),
        },
        Row {
            what: "Claude Code, no instruction shim",
            dropped: "claude",
            theirs: None,
        },
        Row {
            what: "Claude Code, a CLAUDE.md the person wrote",
            dropped: "claude",
            theirs: Some((CLAUDE, "# mine\n@AGENTS.md\n")),
        },
    ] {
        let world = World::new(&["claude"]);
        write(&world.at("AGENTS.md"), "# app\n");
        if let Some((path, theirs)) = row.theirs {
            write(&world.at(path), theirs);
        }
        git(&world.project, &["add", "-A"]);
        git(&world.project, &["commit", "--quiet", "-m", "agents"]);
        let declare = |harnesses: &[&str]| {
            world.declare_no_items(harnesses);
            let mut manifest: toml::Table = world.manifest().parse().unwrap();
            manifest
                .get_mut("install")
                .unwrap()
                .as_table_mut()
                .unwrap()
                .insert(
                    "gemini-agents-context".to_owned(),
                    toml::Value::Boolean(true),
                );
            let manifest = toml::to_string(&manifest).unwrap();
            write(
                &world.at("kendex.toml"),
                &format!("{manifest}\n[skills.deploy]\nsource = \"cat\"\n"),
            );
        };

        let what = row.what;
        declare(&["claude", "gemini"]);
        world.run(&["apply", "-y", "--leave"]);
        if row.theirs.is_none() {
            assert!(!world.at(CLAUDE).exists(), "{what}");
        }
        let settings_path = world.at(GEMINI);
        let settings = read(&settings_path);
        let installed: serde_json::Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(
            installed["context"]["fileName"],
            serde_json::json!(["GEMINI.md", "AGENTS.md"]),
            "{what}"
        );
        if let Some((GEMINI, theirs)) = row.theirs {
            let theirs: serde_json::Value = serde_json::from_str(theirs).unwrap();
            assert_eq!(installed["ui"], theirs["ui"], "{what}");
        }
        let lock_path = world.at(".kendex-lock.json");
        let records_gemini_context = || {
            lock::load(&lock_path)
                .unwrap()
                .shims
                .contains(&KeyedShim::GeminiContextFile)
        };
        assert!(records_gemini_context(), "{what}");

        let kept: Vec<&str> = ["claude", "gemini"]
            .into_iter()
            .filter(|harness| *harness != row.dropped)
            .collect();
        declare(&kept);
        let said = world.run(&["apply", "-y", "--leave"]);
        assert!(
            world.at(".agents/skills/deploy/SKILL.md").exists(),
            "{what}"
        );
        assert_eq!(read(&settings_path), settings, "{what}:\n{said}");
        assert_eq!(records_gemini_context(), row.dropped != "gemini", "{what}");
        if let Some((CLAUDE, theirs)) = row.theirs {
            assert_eq!(read(&world.at(CLAUDE)), theirs, "{what}");
        } else {
            assert!(!world.at(CLAUDE).exists(), "{what}:\n{said}");
        }

        // Settled: the next pass names neither file and writes nothing,
        // and a verify finds nothing left over of the dropped tool's.
        let again = world.run(&["apply", "-y", "--leave"]);
        for named in [GEMINI, CLAUDE] {
            assert!(
                !again.contains(named),
                "{what}: {named} named again:\n{again}"
            );
        }
        assert!(
            again.contains("nothing to do"),
            "{what}: a pass planned:\n{again}"
        );
        let verified = world.try_run(&["verify"]);
        let checked = super::said(&verified);
        assert!(verified.status.success(), "{what}:\n{checked}");
        let gone = match row.dropped {
            "gemini" => GEMINI,
            _ => CLAUDE,
        };
        assert!(!checked.contains(gone), "{what}:\n{checked}");
    }
}
