//! `kendex project settings set KEY VALUE`: the JSON answer an app reads,
//! the declared values it admits, and the layer the read-back names.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::test_util::{fixture_env, rooted, source_path};

const TEMPLATE: &str =
    "[env]\n# How replies read.\n# values: plain | technical\nREPLY_STYLE = \"plain\"\n";

/// The project's settings before a set: the key at its default, with a
/// comment and an undeclared key around it that the write must keep.
const SETTINGS: &str =
    "# Ours.\n[env]\n# How replies read.\nREPLY_STYLE = \"plain\"\nOTHER = \"kept\"\n";

/// A project declaring one skill whose template lists the values its key
/// takes.
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn project(home: &Path) -> PathBuf {
    let skill = home.join("catalog/skills/replies");
    fs::create_dir_all(&skill).expect("skill folder");
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: replies\ndescription: writes replies\n---\nBody.\n",
    )
    .expect("skill");
    fs::write(skill.join("kendex.settings.toml.example"), TEMPLATE).expect("template");
    let project = home.join("dev/app");
    fs::create_dir_all(project.join(".claude")).expect("project folder");
    fs::write(
        project.join("kendex.toml"),
        format!(
            "schema = 8\n\n[sources.cat]\n{}\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"symlink\"\n\n[skills.replies]\nsource = \"cat\"\n",
            source_path(&home.join("catalog"))
        ),
    )
    .expect("manifest");
    fs::write(project.join("kendex.settings.toml"), SETTINGS).expect("settings");
    project
}

#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn set(home: &Path, project: &Path, key: &str, value: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kendex"))
        .args(["project", "settings", "set", key, value, "--project-path"])
        .arg(project)
        .current_dir(home)
        .env_clear()
        .envs(fixture_env(home))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("KENDEX_BACKGROUND_REFRESH", "off")
        .output()
        .expect("kendex runs")
}

#[allow(clippy::expect_used, reason = "the answer is the command's contract")]
fn answer(output: &Output) -> serde_json::Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("stdout is one JSON object")
}

/// Every file under `root` and its bytes, by path.
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("folder reads") {
            let path = entry.expect("entry reads").path();
            match path.is_dir() {
                true => pending.push(path),
                false => {
                    let bytes = fs::read(&path).expect("file reads");
                    out.insert(path, bytes);
                }
            }
        }
    }
    out
}

#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn an_allowed_value_is_written_under_env_and_read_back() {
    let tmp = tempfile::tempdir().expect("fixture home");
    let home = rooted(&tmp);
    let project = project(&home);

    let said = answer(&set(&home, &project, "REPLY_STYLE", "technical"));

    let written = fs::read_to_string(project.join("kendex.settings.toml")).expect("settings");
    assert_eq!(
        written,
        SETTINGS.replace("REPLY_STYLE = \"plain\"", "REPLY_STYLE = \"technical\"")
    );
    assert_eq!(said["key"], "REPLY_STYLE");
    assert_eq!(said["written"], "technical");
    assert_eq!(
        said["file"],
        project.join("kendex.settings.toml").display().to_string()
    );
    assert_eq!(said["read"]["value"], "technical");
    assert_eq!(said["read"]["layer"], "root-settings");
    assert_eq!(said["read"]["file"], "kendex.settings.toml");
}

/// The refusal line's leading key is what a calling app reads, so it is
/// asserted; the explanation after it is not.
#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn an_undeclared_key_and_a_value_outside_the_declaration_are_refused_writing_nothing() {
    for (key, value, reason) in [
        ("REPLY_STYLE", "loud", "not-allowed"),
        ("UNDECLARED", "x", "not-declared"),
    ] {
        let tmp = tempfile::tempdir().expect("fixture home");
        let home = rooted(&tmp);
        let project = project(&home);
        let before = snapshot(&project);

        let output = set(&home, &project, key, value);

        assert!(!output.status.success(), "{key}: {output:?}");
        assert!(output.stdout.is_empty(), "{key}: {output:?}");
        let stable = format!("settings-set: refused={reason} key={key};");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&stable),
            "{key}: {output:?}"
        );
        assert_eq!(snapshot(&project), before, "{key} wrote");
    }
}

#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn a_higher_layer_holding_the_key_is_named_in_the_read_back() {
    let tmp = tempfile::tempdir().expect("fixture home");
    let home = rooted(&tmp);
    let project = project(&home);
    fs::write(project.join(".env.local"), "REPLY_STYLE='plain'\n").expect("private file");

    let said = answer(&set(&home, &project, "REPLY_STYLE", "technical"));

    assert_eq!(said["written"], "technical");
    assert_eq!(said["read"]["value"], "plain");
    assert_eq!(said["read"]["layer"], "private-file");
    assert_eq!(said["read"]["file"], ".env.local");
}
