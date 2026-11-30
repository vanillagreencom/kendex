//! `kendex project settings set KEY VALUE`: the JSON answer an app reads,
//! the declared values it admits, and the layer the read-back names.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::test_util::{fixture_env, git, rooted};

const TEMPLATE: &str = "[env]\n# How replies read.\n# values: plain | technical\nREPLY_STYLE = \"plain\"\n\n# A line under every reply.\nSIGNATURE = \"\"\n";

/// The project's settings before a set: the key at its default, with a
/// comment, an undeclared key and a legacy agent label around it that the
/// write must keep. Any pass but a single set renames that label.
const SETTINGS: &str = "# Ours.\n[env]\n# How replies read.\nREPLY_STYLE = \"plain\"\nOTHER = \"kept\"\nLINEAR_AGENT_LABELS = \"agent:generalist\"\n";

/// A second package in the catalog and the project, private to a row.
struct Sibling {
    name: &'static str,
    template: Option<&'static str>,
    enabled: bool,
}

/// A project declaring `replies`, whose template lists the values its key
/// takes, and each sibling, all from kendex's own catalog served from the
/// fixture home: its agent labels are the ones a pass renames. The
/// catalog is fetched, and nothing is installed, so the plan a set makes
/// carries every other write of the scope too.
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn project(home: &Path, siblings: &[Sibling]) -> PathBuf {
    let catalog = home
        .join("git")
        .join(kendex_core::manifest::DEFAULT_SOURCE_REPO);
    let skill = |name: &str, template: Option<&str>| {
        let dir = catalog.join("skills").join(name);
        fs::create_dir_all(&dir).expect("skill folder");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: a skill\n---\nBody.\n"),
        )
        .expect("skill");
        if let Some(template) = template {
            fs::write(dir.join("kendex.settings.toml.example"), template).expect("template");
        }
    };
    skill("replies", Some(TEMPLATE));
    let mut manifest = format!(
        "schema = 8\n\n[sources.cat]\nrepo = \"{}\"\n\n[install]\nharnesses = [\"claude\"]\nmethod = \"symlink\"\n\n[skills.replies]\nsource = \"cat\"\n",
        kendex_core::manifest::DEFAULT_SOURCE_REPO
    );
    for sibling in siblings {
        skill(sibling.name, sibling.template);
        manifest.push_str(&format!(
            "\n[skills.{}]\nsource = \"cat\"\nenabled = {}\n",
            sibling.name, sibling.enabled
        ));
    }
    fs::write(catalog.join("kendex.toml"), "is_source_catalog = true\n").expect("catalog");
    git(&catalog, &["init", "--quiet", "-b", "main"]);
    git(&catalog, &["add", "-A"]);
    git(
        &catalog,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "one",
        ],
    );
    // Joined by component: the answer's `file` is compared as text, and a
    // `/` inside one component stays a `/` on Windows.
    let project = home.join("dev").join("app");
    fs::create_dir_all(project.join(".claude")).expect("project folder");
    fs::write(project.join("kendex.toml"), manifest).expect("manifest");
    let fetched = kendex(home, &project, &["source", "refresh"]);
    assert!(fetched.status.success(), "{fetched:?}");
    fs::write(project.join("kendex.settings.toml"), SETTINGS).expect("settings");
    project
}

#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn kendex(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kendex"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(fixture_env(home))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("KENDEX_BACKGROUND_REFRESH", "off")
        .env("KENDEX_UI", "plain")
        .env(
            "KENDEX_GIT_BASE",
            format!("file://{}", home.join("git").display()),
        )
        .output()
        .expect("kendex runs")
}

fn set(home: &Path, project: &Path, key: &str, value: &str) -> Output {
    let path = project.display().to_string();
    kendex(
        home,
        home,
        &[
            "project",
            "settings",
            "set",
            key,
            value,
            "--project-path",
            &path,
        ],
    )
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

/// The write lands on the key alone, whatever else the scope's plan holds
/// and whatever else is installed beside the declaring package.
#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn an_allowed_value_is_written_under_env_and_read_back() {
    let rows: [(&str, &[Sibling]); 2] = [
        ("alone", &[]),
        (
            "beside a switched-off skill",
            &[Sibling {
                name: "other",
                template: None,
                enabled: false,
            }],
        ),
    ];
    for (case, siblings) in rows {
        let tmp = tempfile::tempdir().expect("fixture home");
        let home = rooted(&tmp);
        let project = project(&home, siblings);
        let file = project.join("kendex.settings.toml");
        let mut before = snapshot(&project);

        let said = answer(&set(&home, &project, "REPLY_STYLE", "technical"));

        let mut after = snapshot(&project);
        assert_eq!(
            after.remove(&file),
            Some(
                SETTINGS
                    .replace("REPLY_STYLE = \"plain\"", "REPLY_STYLE = \"technical\"")
                    .into_bytes()
            ),
            "{case}"
        );
        before.remove(&file);
        assert_eq!(after, before, "{case}: wrote outside the settings file");
        assert_eq!(said["key"], "REPLY_STYLE", "{case}");
        assert_eq!(said["written"], "technical", "{case}");
        assert_eq!(said["file"], file.display().to_string(), "{case}");
        assert_eq!(said["read"]["value"], "technical", "{case}");
        assert_eq!(said["read"]["layer"], "root-settings", "{case}");
        assert_eq!(said["read"]["file"], "kendex.settings.toml", "{case}");

        // A save of the value the file already holds plans no write, and
        // still answers as a set.
        let written = snapshot(&project);
        let again = answer(&set(&home, &project, "REPLY_STYLE", "technical"));
        assert_eq!(snapshot(&project), written, "{case}: a repeated set wrote");
        assert_eq!(again["read"], said["read"], "{case}");
    }
}

/// The project a refusal row runs in, beyond the declaring package alone.
enum World {
    Alone,
    Beside(Sibling),
    /// The private env file holds this text.
    Private(&'static str),
    /// A harness folder and no `kendex.toml`: a project nothing declares
    /// anything in.
    HarnessOnly,
}

/// An app parses the refusal line the help promises, so its start is
/// asserted exactly; the explanation after it is not.
#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn a_refused_set_names_its_reason_and_writes_nothing() {
    let rows: [(&str, &str, &str, World); 10] = [
        ("REPLY_STYLE", "loud", "not-allowed", World::Alone),
        ("SIGNATURE", "two\nlines", "not-allowed", World::Alone),
        ("UNDECLARED", "x", "not-declared", World::Alone),
        (
            "REPLY_STYLE",
            "technical",
            "not-allowed",
            World::Beside(Sibling {
                name: "summaries",
                template: Some(
                    "[env]\n# How summaries read.\n# values: plain | brief\nREPLY_STYLE = \"plain\"\n",
                ),
                enabled: true,
            }),
        ),
        (
            "API_TOKEN",
            "x",
            "credential",
            World::Beside(Sibling {
                name: "vault",
                template: Some("[secrets]\n# The token.\nAPI_TOKEN = \"\"\n"),
                enabled: true,
            }),
        ),
        (
            "REPLY_STYLE",
            "technical",
            "contested",
            World::Beside(Sibling {
                name: "vault",
                template: Some("[secrets]\n# The style, as a secret.\nREPLY_STYLE = \"\"\n"),
                enabled: true,
            }),
        ),
        // The shared loader fails the whole file on a line it cannot read
        // as an assignment, so no script loads the override above it.
        (
            "REPLY_STYLE",
            "technical",
            "unread",
            World::Private("REPLY_STYLE=plain\nthis is not an assignment\n"),
        ),
        // A value the shared loader refuses only when a script asks for
        // this key fails that script's load the same way.
        (
            "REPLY_STYLE",
            "technical",
            "unread",
            World::Private("REPLY_STYLE=\"$HOME/plain\"\n"),
        ),
        ("UNDECLARED", "x", "not-declared", World::HarnessOnly),
        (
            "KENDEX_USER_EMAIL",
            "a@example.com",
            "credential",
            World::HarnessOnly,
        ),
    ];
    for (key, value, reason, world) in rows {
        let tmp = tempfile::tempdir().expect("fixture home");
        let home = rooted(&tmp);
        let project = match world {
            World::Alone => project(&home, &[]),
            World::Beside(sibling) => project(&home, &[sibling]),
            World::Private(text) => {
                let project = project(&home, &[]);
                fs::write(project.join(".env.local"), text).expect("private file");
                project
            }
            World::HarnessOnly => {
                let project = home.join("dev").join("app");
                fs::create_dir_all(project.join(".claude")).expect("project folder");
                project
            }
        };
        let before = snapshot(&project);

        let output = set(&home, &project, key, value);

        assert!(!output.status.success(), "{key}: {output:?}");
        assert!(output.stdout.is_empty(), "{key}: {output:?}");
        let stable = format!("Error: settings-set: refused={reason} key={key};");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line.starts_with(&stable)),
            "{key}: {output:?}"
        );
        assert_eq!(snapshot(&project), before, "{key} wrote");
    }
}

/// A private file that assigns the key keeps answering for it, in any
/// shape the shared loader reads.
#[test]
#[allow(clippy::expect_used, reason = "fixture preconditions")]
fn a_higher_layer_holding_the_key_is_named_in_the_read_back() {
    for private in ["REPLY_STYLE='plain'\n", "REPLY_STYLE=plain\n"] {
        let tmp = tempfile::tempdir().expect("fixture home");
        let home = rooted(&tmp);
        let project = project(&home, &[]);
        fs::write(project.join(".env.local"), private).expect("private file");

        let said = answer(&set(&home, &project, "REPLY_STYLE", "technical"));

        assert_eq!(said["written"], "technical", "{private:?}");
        assert_eq!(said["read"]["value"], "plain", "{private:?}");
        assert_eq!(said["read"]["layer"], "private-file", "{private:?}");
        assert_eq!(said["read"]["file"], ".env.local", "{private:?}");
    }
}
