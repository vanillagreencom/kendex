#![allow(
    clippy::expect_used,
    reason = "fixture failures name the missing input"
)]

use super::{fixture, git, launch, run, said};
use crate::test_util::{fixture_env, rooted};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EXAMPLE: &str = "---\nname: orch\ndescription: Fixture orch runtime\n---\n";
const AGENT: &str = "agent-runtime";
const ORCH: &str = "orch";
const REFRESH: [&str; 4] = ["refresh", "--global", "--yes", "--leave"];
const WRAPPER: &str = "orch/scripts/orch-runtime";

struct RuntimeHome {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    catalog: PathBuf,
    cargo: PathBuf,
    tools: PathBuf,
    rustc: PathBuf,
}

impl RuntimeHome {
    fn new() -> Self {
        let tmp = fixture();
        let home = rooted(&tmp);
        let catalog = home.join("git/vanillagreencom/kendex");
        let sysroot = Command::new("rustc")
            .args(["--print", "sysroot"])
            .output()
            .expect("fixture toolchain answers");
        assert!(sysroot.status.success(), "rustc --print sysroot");
        let toolchain = Path::new(String::from_utf8_lossy(&sysroot.stdout).trim()).join("bin");

        let tools = home.join("tools");
        let with_cargo = home.join("with-cargo");
        fs::create_dir(&tools).expect("tool directory");
        fs::create_dir(&with_cargo).expect("cargo directory");
        let host_path = std::env::var_os("PATH").unwrap_or_default();
        for tool in [
            "awk",
            "bash",
            "cat",
            "chmod",
            "cp",
            "cut",
            "date",
            "dirname",
            "env",
            "find",
            "flock",
            "git",
            "grep",
            "head",
            "ln",
            "mkdir",
            "mktemp",
            "mv",
            "perl",
            "ps",
            "readlink",
            "rm",
            "rmdir",
            "sed",
            "sh",
            "sha256sum",
            "shasum",
            "sleep",
            "sort",
            "tr",
            "uname",
            "wc",
            "cc",
            "as",
            "ld",
            "xcrun",
        ] {
            if let Some(path) = std::env::split_paths(&host_path)
                .map(|directory| directory.join(tool))
                .find(|path| kendex_core::fs::is_executable(path))
            {
                symlink(path, tools.join(tool)).expect("tool symlink");
            }
        }
        let cargo = with_cargo.join("cargo");
        fs::write(
            &cargo,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FIXTURE_BUILDS\"\n\
             [ \"${FIXTURE_FAIL:-0}\" = 0 ] || exit 57\nexec \"$FIXTURE_CARGO\" \"$@\"\n",
        )
        .expect("cargo launcher");
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).expect("executable cargo");

        let world = Self {
            _tmp: tmp,
            home,
            catalog,
            cargo: toolchain.join("cargo"),
            tools,
            rustc: toolchain.join("rustc"),
        };
        world.seed();
        world
    }

    fn seed(&self) {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (package, bin, setup_files, manifest, lock) in [
            (AGENT, AGENT, &["setup", "lib/key.sh"][..], "", ""),
            (
                ORCH,
                "orch-runtime",
                &["setup", "orch-runtime"][..],
                "[dependencies]\nagent-runtime = { path = \"../../agent-runtime/runtime\" }\n",
                "dependencies = [\"agent-runtime\"]\n\n[[package]]\nname = \"agent-runtime\"\nversion = \"0.1.0\"\n",
            ),
        ] {
            let skill = self.catalog.join("skills").join(package);
            let runtime = skill.join("runtime");
            fs::create_dir_all(runtime.join("src")).expect("runtime fixture directory");
            for script in setup_files {
                let target = skill.join("scripts").join(script);
                fs::create_dir_all(target.parent().expect("script directory"))
                    .expect("fixture scripts directory");
                fs::copy(
                    checkout
                        .join("skills")
                        .join(package)
                        .join("scripts")
                        .join(script),
                    target,
                )
                .expect("shipped script");
            }
            let body = match package {
                ORCH => format!("{EXAMPLE}\nFixture orch skill.\n"),
                _ => {
                    "---\nname: agent-runtime\ndescription: Fixture agent runtime\n---\n".to_owned()
                }
            };
            fs::write(skill.join("SKILL.md"), body).expect("skill fixture");
            fs::write(
                runtime.join("Cargo.toml"),
                format!("[package]\nname = \"{bin}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n{manifest}"),
            )
            .expect("runtime manifest");
            fs::write(
                runtime.join("Cargo.lock"),
                format!(
                    "version = 4\n\n[[package]]\nname = \"{bin}\"\nversion = \"0.1.0\"\n{lock}"
                ),
            )
            .expect("runtime lock");
        }
        self.write_agent("agent1");
        self.write_orch("orch1");
        fs::write(
            self.catalog
                .join("skills/agent-runtime/runtime/src/main.rs"),
            "fn main() {}\n",
        )
        .expect("agent fixture binary");
        self.commit("runtime fixtures");
        self.manifest("vanillagreencom/kendex", false);
    }

    fn manifest(&self, repo: &str, project: bool) {
        let env = kendex_core::env::Env::host_rooted(&self.home);
        // fixture_env makes Unix discover its XDG config base. In both
        // layouts this is the manifest's parent under the fixture home.
        let file = if project {
            kendex_core::env::Env::project_manifest_file(&self.home.join("proj"))
        } else {
            env.global_manifest_file()
        };
        fs::create_dir_all(file.parent().expect("manifest parent")).expect("manifest directory");
        fs::write(
            file,
            format!(
                "schema = 8\n[sources.fixture]\nrepo = \"{repo}\"\n\
                 [install]\nharnesses = [\"codex\"]\n\
                 [skills.orch]\nsource = \"fixture\"\n\
                 [skills.agent-runtime]\nsource = \"fixture\"\n"
            ),
        )
        .expect("fixture manifest");
    }

    fn write_agent(&self, version: &str) {
        fs::write(
            self.catalog.join("skills/agent-runtime/runtime/src/lib.rs"),
            format!("pub fn revision() -> &'static str {{ \"{version}\" }}\n"),
        )
        .expect("agent sources");
    }

    fn write_orch(&self, version: &str) {
        fs::write(
            self.catalog.join("skills/orch/runtime/src/main.rs"),
            format!("fn main() {{ println!(\"{version}:{{}}\", agent_runtime::revision()); }}\n"),
        )
        .expect("orch sources");
    }

    fn commit(&self, message: &str) {
        git(&self.catalog, &["add", "."]);
        git(&self.catalog, &["commit", "--quiet", "-m", message]);
    }

    fn cache(&self) -> PathBuf {
        self.home.join("runtime-cache")
    }

    fn builds(&self) -> String {
        fs::read_to_string(self.home.join("builds")).unwrap_or_default()
    }

    fn skills(&self) -> PathBuf {
        self.home.join(".agents/skills")
    }

    fn configure(&self, command: &mut Command, cargo: bool) {
        let path = if cargo {
            std::env::join_paths([self.home.join("with-cargo"), self.tools.clone()])
                .expect("fixture PATH")
        } else {
            self.tools.as_os_str().to_owned()
        };
        command
            .env("PATH", path)
            .env("RUSTC", &self.rustc)
            .env("AGENT_RUNTIME_CACHE", self.cache())
            .env("FIXTURE_CARGO", &self.cargo)
            .env("FIXTURE_BUILDS", self.home.join("builds"));
    }

    fn refresh(&self, args: &[&str], cargo: bool, fail: bool) -> Output {
        let project = self.home.join("proj");
        let mut command = launch(&self.home, &project, args);
        self.configure(&mut command, cargo);
        if fail {
            command.env("FIXTURE_FAIL", "1");
        }
        let output = run(command);
        assert!(output.status.success(), "refresh: {}", said(&output));
        output
    }

    fn bash(&self, args: &[&str]) -> Output {
        let mut command = Command::new(self.tools.join("bash"));
        command
            .args(args)
            .current_dir(self.skills())
            .env_clear()
            .envs(fixture_env(&self.home));
        self.configure(&mut command, true);
        let output = run(command);
        assert!(
            output.status.success(),
            "script {args:?}: {}",
            said(&output)
        );
        output
    }

    fn orch_key(&self) -> String {
        let key = self.bash(&[
            "-ec",
            "refuse() { echo \"$*\" >&2; exit 1; }; . agent-runtime/scripts/lib/key.sh; agent_runtime_key orch/runtime",
        ]);
        String::from_utf8_lossy(&key.stdout).trim().to_owned()
    }

    fn prime(&self) {
        self.refresh(&REFRESH, true, false);
        self.bash(&["orch/scripts/setup"]);
    }
}

#[test]
fn refresh_builds_the_runtime_key_before_returning() {
    let world = RuntimeHome::new();
    world.prime();
    for (package, revision, expected) in [
        (ORCH, "orch2", "orch2:agent1"),
        (AGENT, "agent2", "orch2:agent2"),
    ] {
        let prior_key = world.orch_key();
        if package == ORCH {
            world.write_orch(revision);
        } else {
            world.write_agent(revision);
        }
        world.commit(revision);
        world.refresh(&REFRESH, true, false);
        let key = world.orch_key();
        assert_ne!(key, prior_key, "{package} must change the orch key");
        let binary = world.cache().join(format!("bin/orch-runtime-{key}"));
        let ready_before_call = kendex_core::fs::is_executable(&binary);
        let next = world.bash(&[WRAPPER]);
        assert!(
            ready_before_call,
            "{binary:?} was absent when refresh returned. The next caller said:\n{}",
            said(&next)
        );
        assert!(!said(&next).contains("setup-building key="));
        assert_eq!(String::from_utf8_lossy(&next.stdout).trim(), expected);
    }
}

#[test]
fn refresh_builds_no_unchanged_runtime_and_reports_owed_builds() {
    let world = RuntimeHome::new();
    world.prime();
    let builds = world.builds();
    world.refresh(&REFRESH, true, false);
    fs::write(
        world.catalog.join("skills/orch/SKILL.md"),
        format!("{EXAMPLE}\nChanges to usage notes only.\n"),
    )
    .expect("update the skill prose");
    world.commit("prose only");
    world.refresh(&REFRESH, true, false);
    assert_eq!(world.builds(), builds);

    world.write_agent("failed");
    world.commit("new runtime with a failing compiler");
    let output = world.refresh(&REFRESH, true, true);
    assert!(said(&output).contains("agent-runtime-setup: build-failed status=57"));
    let source = world.skills().join("agent-runtime/runtime/src/lib.rs");
    assert!(
        fs::read_to_string(&source)
            .expect("installed runtime source")
            .contains("\"failed\"")
    );

    let builds = world.builds();
    world.write_agent("owed");
    world.commit("new runtime without a compiler");
    let output = world.refresh(&REFRESH, false, false);
    assert!(
        said(&output)
            .lines()
            .any(|line| { line.starts_with("warning: ") && line.contains("orch/scripts/setup") })
    );
    assert_eq!(world.builds(), builds);
    assert!(
        fs::read_to_string(source)
            .expect("installed runtime source")
            .contains("\"owed\"")
    );
}

#[test]
fn refresh_leaves_project_and_lookalike_setup_inert() {
    let world = RuntimeHome::new();
    world.manifest("vanillagreencom/kendex", true);
    world.refresh(
        &["refresh", "--scope", "project", "--yes", "--leave"],
        true,
        false,
    );
    assert!(
        world
            .home
            .join("proj/.agents/skills/orch/runtime/src/main.rs")
            .is_file()
    );
    assert!(world.builds().is_empty());

    let lookalike = world.home.join("git/other/catalog");
    fs::create_dir_all(lookalike.parent().expect("catalog parent"))
        .expect("catalog parent directory");
    fs::rename(&world.catalog, &lookalike).expect("serve fixture as a lookalike catalog");
    world.manifest("other/catalog", false);
    world.refresh(&REFRESH, true, false);
    assert!(world.skills().join("orch/runtime/src/main.rs").is_file());
    assert!(world.builds().is_empty());
}
