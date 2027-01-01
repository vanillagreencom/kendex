//! A private item through the built binary: its mark, set and cleared, the
//! pushes the mark stops, the file each stopped save writes, and the copy
//! the overseer keeps. Each push row runs the real `worktree push` against a
//! bare origin whose hook records every push it takes.

// Inputs: skills/worktree/scripts/worktree, skills/worktree/scripts/worktree-session-guard,
// skills/worktree/scripts/lib/!(output-prune.sh),
// .agents/skills/worktree/scripts/worktree, .agents/skills/worktree/scripts/worktree-session-guard,
// .agents/skills/worktree/scripts/lib/!(output-prune.sh)
// Worktree sources the prune library at startup, but no row runs cleanup --targets-only.
#![allow(
    clippy::disallowed_methods,
    reason = "the process rows build fixture repositories and run the binary and its programs"
)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};
use support::{Runner, Server, isolated, program, stderr, tool_path, write_executable};

const ITEM: &str = "KEN-1";

fn skills() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = program("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn commit(dir: &Path, text: &str) -> String {
    fs::write(dir.join("work"), text).unwrap();
    git(dir, &["add", "work"]);
    git(dir, &["commit", "-qm", text]);
    git(dir, &["rev-parse", "HEAD"])
}

fn link(at: &Path, name: &str) {
    let install = at.join(".agents/skills");
    fs::create_dir_all(&install).unwrap();
    std::os::unix::fs::symlink(skills().join(name), install.join(name)).unwrap();
}

/// A provider whose host is this disk: `cat` and `put` read and write the
/// path they name, relative ones under `HOME-DIR`, and `create` answers the
/// worktree. Every call is logged.
fn disk_provider(at: &Path, home: &Path, worktree: &Path) {
    write_executable(
        at,
        format!(
            r#"#!/bin/bash
printf '%s\n' "$*" >> '{log}'
path="${{4:-}}"
case "$path" in /*) ;; *) path='{home}'/"$path" ;; esac
case "$1" in
  capabilities) printf 'kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=local\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\n' ;;
  ownership) exit 2 ;;
  create) printf 'ssh-target=lane.example\tpath={wt}\tremote-prefix=exec bash -c\n' ;;
  cat) [ "$4" != --session-rows ] || exit 2; [ -f "$path" ] || exit 2; exec cat "$path" ;;
  put) exec cat > "$path" ;;
  touch) ;;
  *) exit 64 ;;
esac
"#,
            log = at.with_extension("log").display(),
            home = home.display(),
            wt = worktree.display(),
        ),
    );
}

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    main: PathBuf,
    wt: PathBuf,
    /// The overseer's state directory, which a local worker shares.
    state: PathBuf,
    /// The worker's: the overseer's, or its own on a host.
    worker_state: PathBuf,
}

impl World {
    /// `settings` are lines of the checkouts' settings file. `hosted` puts
    /// the worker behind [`disk_provider`].
    fn new(settings: &str, hosted: bool) -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        write_executable(
            &bin.join("gh"),
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nif [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\nexit 4\n",
                root.join("gh.log").display()
            ),
        );
        let (origin, main) = (root.join("origin.git"), root.join("main"));
        fs::create_dir_all(&main).unwrap();
        git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
        git(&main, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
            ("commit.gpgsign", "false"),
        ] {
            git(&main, &["config", key, value]);
        }
        fs::write(
            main.join("kendex.settings.toml"),
            format!("[env]\nWORKTREE_DEFAULT_BRANCH = \"main\"\nWORKTREE_BASE_DIR = \"../trees\"\n{settings}"),
        )
        .unwrap();
        fs::write(main.join(".gitignore"), "tmp/\n.agents\n").unwrap();
        fs::write(main.join(".kendex-generated.json"), "[]\n").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "base"]);
        git(
            &main,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&main, &["push", "-qu", "origin", "main"]);
        // From here on, origin records what it is sent.
        write_executable(
            &origin.join("hooks/pre-receive"),
            format!("#!/bin/sh\ncat >> '{}'\n", root.join("pushes").display()),
        );
        let out = program(skills().join("worktree/scripts/worktree"))
            .args(["create", ITEM])
            .env("PATH", tool_path(&[&bin]))
            .current_dir(&main)
            .output()
            .unwrap();
        assert!(out.status.success(), "worktree create: {}", stderr(&out));
        let wt = PathBuf::from(
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .lines()
                .last()
                .unwrap(),
        );
        for name in ["github", "worktree", "orch", "agent-runtime"] {
            link(&main, name);
            link(&wt, name);
        }
        fs::create_dir_all(wt.join("tmp")).unwrap();
        commit(&wt, "feature");
        let state = root.join("state");
        fs::create_dir_all(&state).unwrap();
        let worker_state = if hosted {
            wt.join("tmp")
        } else {
            state.clone()
        };
        let world = World {
            _dir: dir,
            root,
            main,
            wt,
            state,
            worker_state,
        };
        let init = world.overseer(&["state", "init", "--fleet"]);
        assert!(init.status.success(), "{}", stderr(&init));
        let mut lane = json!({"item": ITEM, "harness": "claude", "status": "running",
            "session_since": "2026-01-29T15:20:00Z", "mail_root": world.wt, "launch": null});
        if hosted {
            let provider = world.root.join("provider");
            disk_provider(&provider, &world.root, &world.wt);
            lane["host"] = json!(provider);
            lane["kind"] = json!("ssh");
            lane["mail_root_confirmed"] = json!(true);
        }
        world.write_lane(lane);
        let doc = json!({"issue_id": ITEM, "worktree": world.wt, "branch": "ken-1"});
        fs::write(
            support::item_record(&world.worker_state, ITEM),
            doc.to_string(),
        )
        .unwrap();
        world
    }

    fn fleet_path(&self) -> PathBuf {
        self.state.join("workflow-state-oversee.json")
    }

    fn write_lane(&self, lane: Value) {
        let mut fleet: Value =
            serde_json::from_str(&fs::read_to_string(self.fleet_path()).unwrap()).unwrap();
        fleet["lanes"] = json!([lane]);
        fs::write(self.fleet_path(), fleet.to_string()).unwrap();
    }

    fn lane(&self) -> Value {
        let fleet: Value =
            serde_json::from_str(&fs::read_to_string(self.fleet_path()).unwrap()).unwrap();
        fleet["lanes"][0].clone()
    }

    fn command(&self, cwd: &Path, state: &Path, args: &[&str]) -> std::process::Command {
        let mut command = isolated();
        command
            .args(["--state-dir", state.to_str().unwrap()])
            .args(args)
            .env("PATH", tool_path(&[&self.root.join("bin")]))
            .env("LANE_MAIL_CLI", support::lane_mail())
            .envs(self.declared())
            .current_dir(cwd);
        command
    }

    /// The settings file's own pairs: the binary runs without private files.
    fn declared(&self) -> Vec<(String, String)> {
        fs::read_to_string(self.main.join("kendex.settings.toml"))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once(" = "))
            .map(|(key, value)| (key.to_owned(), value.trim_matches('"').to_owned()))
            .collect()
    }

    fn overseer(&self, args: &[&str]) -> Output {
        self.command(&self.main, &self.state, args)
            .output()
            .unwrap()
    }

    fn worker(&self, args: &[&str]) -> Output {
        self.command(&self.wt, &self.worker_state, args)
            .env("KENDEX_LANE_ORIGIN", &self.wt)
            .output()
            .unwrap()
    }

    fn op(&self, request: Value) -> Output {
        self.worker(&["op", "--item", ITEM, "--request-json", &request.to_string()])
    }

    fn push(&self, mut request: Value) -> Output {
        request["op"] = json!("record-push");
        request["worktree"] = json!(self.wt);
        self.op(request)
    }

    fn save(&self, id: &str, head: &str) -> Output {
        self.push(json!({"mode": "checkpoint", "round": {"id": id, "head": head}}))
    }

    fn preserve(&self) -> Output {
        self.push(json!({"mode": "branch", "preserve": true}))
    }

    fn round(&self, checkpoint_base: Option<&str>) -> String {
        let begun = self.op(json!({"op": "begin-round", "kind": "dev",
            "checkpoint_base": checkpoint_base}));
        let report = result(&begun);
        report["report"]["round_id"].as_str().unwrap().to_owned()
    }

    /// The dev return that opens the round's review checkpoint.
    fn returned(&self, id: &str, head: &str) {
        let receipt = json!({
            "schema_version": 1, "kind": "fix", "issue": ITEM, "round_id": id,
            "commit": head, "branch": "ken-1", "validate": "pass", "validate_mode": "full",
            "validate_time": {"started_at": "2026-01-01T00:00:00Z",
                "ended_at": "2026-01-01T00:00:02Z", "seconds": 2},
        });
        fs::write(
            self.wt.join(format!("tmp/dev-return-KEN-1-{id}.json")),
            receipt.to_string(),
        )
        .unwrap();
    }

    fn record(&self) -> Value {
        let path = support::item_record(&self.worker_state, ITEM);
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn mark(&self) -> PathBuf {
        PathBuf::from(git(&self.wt, &["rev-parse", "--absolute-git-dir"])).join("lane-private")
    }

    fn plant_mark(&self) {
        fs::write(self.mark(), "private\n").unwrap();
    }

    fn head(&self) -> String {
        git(&self.wt, &["rev-parse", "HEAD"])
    }

    /// Every push origin took since the fixture was built.
    fn pushes(&self) -> String {
        fs::read_to_string(self.root.join("pushes")).unwrap_or_default()
    }
}

fn result(out: &Output) -> Value {
    let reply = support::reply(out);
    assert!(reply["ok"].as_bool().unwrap(), "refused: {}", stderr(out));
    reply["result"].clone()
}

/// The refusal's key and its cause.
fn refusal(out: &Output) -> (String, String) {
    let reply = support::reply(out);
    assert_eq!(reply["ok"], false, "answered: {reply}");
    let fields: Value = serde_json::to_value(&reply["refusal"]["fields"]).unwrap();
    let cause = fields
        .as_array()
        .into_iter()
        .flatten()
        .find(|pair| pair[0] == "cause")
        .map(|pair| pair[1].as_str().unwrap().to_owned())
        .or_else(|| fields["cause"].as_str().map(str::to_owned));
    (
        reply["refusal"]["key"].as_str().unwrap().to_owned(),
        cause.unwrap_or_default(),
    )
}

fn sha256(path: &Path) -> String {
    let out = program("sha256sum").arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout)[..64].to_owned()
}

/// Each route ends without one push at origin, with the head unchanged and
/// no send in the record.
#[test]
fn no_push_route_of_a_marked_item_reaches_origin() {
    let delivery = "ORCH_DELIVERY = \"push-base\"\n";
    type Route = fn(&World) -> Output;
    let rows: [(&str, &str, Route); 6] = [
        ("review checkpoint", "", |world| {
            let base = git(&world.wt, &["rev-parse", "HEAD~1"]);
            let id = world.round(Some(&base));
            let head = world.head();
            world.returned(&id, &head);
            let out = world.save(&id, &head);
            assert_eq!(world.record()["push_attempt"]["mode"], "checkpoint");
            out
        }),
        ("open-round save", "", |world| {
            let id = world.round(None);
            let out = world.save(&id, &world.head());
            assert_eq!(world.record()["push_attempt"]["mode"], "save");
            out
        }),
        ("branch", "", |world| world.push(json!({"mode": "branch"}))),
        ("before a retirement", "", World::preserve),
        ("delivery to the base", delivery, |world| {
            world.push(json!({"mode": "prepare"}))
        }),
        ("preservation at a close", "", |world| {
            // The package beside the built runtime, which its script starts.
            let pkg = world.root.join("pkg");
            fs::create_dir_all(pkg.join("orch/scripts")).unwrap();
            let copied = program("cp")
                .arg("-R")
                .arg(skills().join("worktree"))
                .arg(&pkg)
                .output()
                .unwrap();
            assert!(copied.status.success(), "{}", stderr(&copied));
            for (at, target) in [
                ("github", skills().join("github")),
                ("orch/scripts/orch-runtime", support::binary()),
            ] {
                std::os::unix::fs::symlink(target, pkg.join(at)).unwrap();
            }
            program(pkg.join("worktree/scripts/worktree"))
                .args(["preserve-branch", "--checkout"])
                .arg(&world.wt)
                .args(["--item", ITEM])
                .env("PATH", tool_path(&[&world.root.join("bin")]))
                .current_dir(&world.main)
                .output()
                .unwrap()
        }),
    ];
    for (name, settings, route) in rows {
        let world = World::new(settings, name == "preservation at a close");
        world.plant_mark();
        let head = world.head();
        let out = route(&world);
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(&out));
        assert!(said.contains("worktree-push-private: "), "{name}: {said}");
        assert!(!said.contains("preserved="), "{name}: {said}");
        assert_eq!(world.pushes(), "", "{name}");
        assert_eq!(world.head(), head, "{name}");
        assert!(
            world.record()["push_attempt"].get("send").is_none(),
            "{name}"
        );
    }
}

#[test]
fn a_managed_save_checks_its_transport() {
    for route in [
        "branch",
        "preserve",
        "save",
        "checkpoint",
        "prepare",
        "publish",
    ] {
        let delivery = if matches!(route, "prepare" | "publish") {
            "ORCH_DELIVERY = \"push-base\"\nDEV_VALIDATE_RANGE_CMD = \"true\"\nDEV_VALIDATE_CMD = \"true\"\n"
        } else {
            ""
        };
        let world = World::new(
            &format!("WORKTREE_CLI = \"fixture-worktree\"\n{delivery}"),
            false,
        );
        let called = world.root.join("transport-called");
        write_executable(
            &world.root.join("bin/fixture-worktree"),
            format!(
                "#!/bin/sh\ncase \"$1:$2\" in\n  push:--help) echo 'Managed attempt capability: shared-check-v1.' ;;\n  push:*) touch '{}' ; exit 1 ;;\n  *) exit 64 ;;\nesac\n",
                called.display(),
            ),
        );
        let base = git(&world.wt, &["rev-parse", "origin/main"]);
        let head = world.head();
        let branch = || world.push(json!({"mode": "branch"}));
        if route == "branch" {
            assert_eq!(result(&branch())["attempt"]["outcome"], "not-landed");
            fs::remove_file(&called).unwrap();
        }
        world.plant_mark();
        let out = match route {
            "branch" => branch(),
            "preserve" => world.preserve(),
            "save" => world.save(&world.round(None), &head),
            "checkpoint" => {
                let id = world.round(Some(&base));
                world.returned(&id, &head);
                world.save(&id, &head)
            }
            "prepare" => world.push(json!({"mode": "prepare"})),
            "publish" => world.push(json!({"mode": "publish", "base": base, "head": head})),
            _ => unreachable!(),
        };
        assert!(
            !called.exists(),
            "{route}: fixture transport received a send request: {}",
            support::reply(&out)
        );
        assert_eq!(
            refusal(&out).1,
            "worktree-private-check-unsupported",
            "{route}"
        );
        assert_eq!(world.pushes(), "", "{route}");
    }
}

/// Saves of an open round go into one file each. Once the mark is off, the
/// round's next save publishes: nothing took a filed head for one on origin.
#[test]
fn a_stopped_save_is_filed_and_the_next_save_still_works() {
    let world = World::new("", false);
    world.plant_mark();
    let id = world.round(None);
    let mut files = Vec::new();
    for text in ["first", "second"] {
        let head = commit(&world.wt, text);
        let out = world.save(&id, &head);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let answer = result(&out);
        assert_eq!(answer["attempt"]["outcome"], "filed", "{answer}");
        assert_eq!(answer["attempt"]["commit"], head);
        let row = &world.record()["push_attempt"];
        assert_eq!(row["state"], "filed", "{row}");
        assert_eq!(row["file"], answer["attempt"]["file"]);
        let file = PathBuf::from(row["file"]["path"].as_str().unwrap());
        assert!(file.starts_with(world.wt.join("tmp")), "{row}");
        assert_eq!(row["file"]["sha256"], sha256(&file));
        assert_eq!(row["file"]["head"], head);
        let refs = git(
            &world.main,
            &["bundle", "list-heads", file.to_str().unwrap()],
        );
        assert_eq!(refs, format!("{head} HEAD"));
        files.push(file);
    }
    assert_ne!(files[0], files[1]);
    assert_eq!(world.pushes(), "");
    fs::write(world.mark(), "").unwrap();
    let third = commit(&world.wt, "third");
    let saved = result(&world.save(&id, &third));
    assert_eq!(saved["attempt"]["outcome"], "confirmed", "{saved}");
    assert!(world.pushes().contains(&third));
}

#[test]
fn a_filed_attempt_replays_its_verified_result() {
    let retry = |world: &World, first: &Value| {
        world.push(json!({"mode": "retry", "attempt_id": first["attempt"]["id"]}))
    };
    let world = World::new("", false);
    world.plant_mark();
    let id = world.round(None);
    let head = world.head();
    let first = result(&world.save(&id, &head));
    assert_eq!(first["attempt"]["outcome"], "filed");
    assert_eq!(first["attempt"]["commit"], head);
    let newer = commit(&world.wt, "newer save");
    let second = result(&world.save(&id, &newer));
    assert_ne!(first["attempt"]["file"], second["attempt"]["file"]);
    let replay = retry(&world, &first);
    assert_eq!(replay.status.code(), Some(0), "{}", stderr(&replay));
    assert_eq!(result(&replay)["attempt"], first["attempt"]);
    let path = first["attempt"]["file"]["path"].as_str().unwrap();
    fs::write(path, "changed").unwrap();
    let changed = retry(&world, &first);
    assert!(!changed.status.success());
    let attempt = &result(&changed)["attempt"];
    assert_eq!(attempt["cause"], "hash-mismatch");
    assert!(attempt.get("file").is_none());
    assert_eq!(world.pushes(), "");

    let world = World::new("", false);
    world.plant_mark();
    let first = result(&world.preserve());
    let replay = retry(&world, &first);
    assert!(!replay.status.success());
    let held = result(&replay);
    assert_eq!(held["attempt"], first["attempt"]);
    assert_eq!(held["attempt"]["cause"], "overseer-copy-required");
    assert!(held.get("head").is_none());

    git(&world.wt, &["reset", "-q", "--hard", "origin/main"]);
    let first = result(&world.preserve());
    let replay = retry(&world, &first);
    assert!(replay.status.success());
    let based = result(&replay);
    assert_eq!(based["attempt"], first["attempt"]);
    assert_eq!(based["head"], world.head());
    let head = world.head();
    let saved = result(&world.save(&world.round(None), &head));
    assert_eq!(saved["attempt"]["outcome"], "filed");
    assert_eq!(saved["attempt"]["commit"], head);
    assert!(saved["attempt"].get("file").is_none());
    assert_eq!(world.pushes(), "");
}

#[test]
fn a_repair_round_closes_on_its_file_and_refuses_another_hash() {
    let world = World::new("", false);
    world.plant_mark();
    let base = world.head();
    let id = world.round(Some(&base));
    let head = commit(&world.wt, "repair");
    world.returned(&id, &head);
    let filed = result(&world.save(&id, &head));
    let file = PathBuf::from(filed["attempt"]["file"]["path"].as_str().unwrap());
    let close = || world.op(json!({"op": "accept-result", "round_id": id, "outcome": "pass"}));
    let bytes = fs::read(&file).unwrap();
    fs::write(&file, [&bytes[..], b"x"].concat()).unwrap();
    assert_eq!(refusal(&close()).0, "checkpoint-unconfirmed");
    fs::write(&file, bytes).unwrap();
    assert_eq!(result(&close())["report"]["outcome"], "pass");
    assert_eq!(world.pushes(), "");
}

/// The save outside a round: a file, and an exit no close takes for a push.
#[test]
fn a_preserved_head_is_filed_and_the_push_still_refuses() {
    let world = World::new("", false);
    world.plant_mark();
    let out = world.preserve();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let answer = result(&out);
    assert!(answer.get("head").is_none(), "{answer}");
    let attempt = &answer["attempt"];
    assert_eq!(attempt["outcome"], "filed", "{answer}");
    assert_eq!(attempt["cause"], "overseer-copy-required");
    assert_eq!(attempt["overseer"]["item"], ITEM);
    assert!(Path::new(attempt["file"]["path"].as_str().unwrap()).is_file());

    // The base holds every commit of this head, so there is nothing to file.
    git(&world.wt, &["reset", "-q", "--hard", "origin/main"]);
    let held = world.preserve();
    assert_eq!(held.status.code(), Some(0), "{}", stderr(&held));
    let held = result(&held);
    assert_eq!(held["head"], world.head());
    assert!(held["attempt"].get("file").is_none(), "{held}");
    assert_eq!(
        result(&world.overseer(&["private", "copy", "--item", ITEM]))["held"],
        "base"
    );
}

#[test]
fn the_overseer_sets_and_clears_the_mark_for_a_local_and_a_hosted_worker() {
    for hosted in [false, true] {
        let world = World::new("", hosted);
        let set = result(&world.overseer(&["private", "set", "--item", ITEM]));
        assert_eq!(set, json!({"item": ITEM, "private": true, "carried": true}));
        assert_eq!(world.lane()["private"], true, "hosted={hosted}");
        assert_eq!(fs::read_to_string(world.mark()).unwrap(), "private\n");
        let stopped = world.push(json!({"mode": "branch"}));
        assert_eq!(stopped.status.code(), Some(1), "{}", stderr(&stopped));
        assert_eq!(world.pushes(), "");

        let clear = result(&world.overseer(&["private", "clear", "--item", ITEM]));
        assert_eq!(clear["private"], false, "{clear}");
        assert_eq!(world.lane()["private"], false, "hosted={hosted}");
        assert_eq!(fs::read_to_string(world.mark()).unwrap(), "");
        let published = result(&world.push(json!({"mode": "branch"})));
        assert_eq!(published["attempt"]["outcome"], "confirmed", "{published}");
        assert!(world.pushes().contains(&world.head()));
    }
}

/// A worker marks its checkout and tells its overseer once. Neither a
/// lane's session nor a linked worktree takes the mark off or copies.
#[test]
fn a_worker_sets_the_mark_and_cannot_clear_it() {
    let world = World::new("", false);
    let set = result(&world.worker(&["private", "set", "--item", ITEM]));
    assert_eq!(set, json!({"item": ITEM, "private": true, "carried": true}));
    assert_eq!(fs::read_to_string(world.mark()).unwrap(), "private\n");
    assert!(world.lane().get("private").is_none());
    let mail = fs::read_to_string(world.wt.join("tmp/lane-mail/KEN-1/to-overseer.jsonl")).unwrap();
    let notices: Vec<Value> = mail
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(notices.len(), 1, "{mail}");
    assert_eq!(notices[0]["kind"], "notice");
    for verb in ["clear", "copy"] {
        let args = ["private", verb, "--item", ITEM];
        let linked = world
            .command(&world.wt, &world.state, &args)
            .output()
            .unwrap();
        let session = world
            .command(&world.main, &world.state, &args)
            .env("KENDEX_LANE_ORIGIN", &world.wt)
            .output()
            .unwrap();
        for out in [linked, session] {
            let refused = refusal(&out);
            assert_eq!(refused, ("private-refused".into(), "overseer-only".into()));
        }
    }
    assert_eq!(fs::read_to_string(world.mark()).unwrap(), "private\n");
}

/// A checkout or a clone whose `worktree` script does not state the check
/// takes no mark file. The record keeps the mark.
#[test]
fn setting_the_mark_refuses_a_push_script_without_the_check() {
    for old in ["checkout", "clone"] {
        let world = World::new("", false);
        let at = if old == "clone" {
            &world.main
        } else {
            &world.wt
        };
        let package = at.join(".agents/skills/worktree");
        fs::remove_file(&package).unwrap();
        fs::create_dir_all(package.join("scripts/lib")).unwrap();
        fs::write(package.join("scripts/lib/help.sh"), "older\n").unwrap();
        let refused = refusal(&world.overseer(&["private", "set", "--item", ITEM]));
        assert_eq!(refused.1, "push-check-missing", "{old}");
        assert!(!world.mark().exists(), "{old}");
        assert_eq!(world.lane()["private"], true, "{old}");
    }
}

/// The copy takes the newest filed head, from the record or its history.
#[test]
fn the_overseer_copies_the_newest_file_of_a_local_and_a_hosted_worker() {
    for hosted in [false, true] {
        let world = World::new("", hosted);
        world.plant_mark();
        let copy = || world.overseer(&["private", "copy", "--item", ITEM]);
        assert_eq!(refusal(&copy()).1, "no-saved-file", "hosted={hosted}");
        let id = world.round(None);
        for text in ["older", "newest"] {
            let head = commit(&world.wt, text);
            assert_eq!(world.save(&id, &head).status.code(), Some(0));
        }
        let head = world.head();
        result(&world.op(json!({"op": "accept-result", "round_id": id, "outcome": "fail"})));
        world.push(json!({"mode": "branch"}));
        assert_eq!(world.record()["push_attempt"]["state"], "failed");

        let copied = result(&copy());
        assert_eq!(copied["head"], head, "hosted={hosted}");
        let path = PathBuf::from(copied["copy"].as_str().unwrap());
        assert_eq!(path.parent(), Some(&*world.state.join("items/KEN-1")));
        assert_eq!(copied["sha256"], sha256(&path));
        fs::remove_dir_all(world.wt.join("tmp")).unwrap();
        let refs = git(&world.main, &["bundle", "verify", path.to_str().unwrap()]);
        assert!(refs.contains(&format!("{head} HEAD")), "{refs}");
    }
}

/// A damaged file and a clone without the base commit give their own cause,
/// and neither leaves a copy.
#[test]
fn a_copy_names_a_damaged_file_and_a_missing_base_apart() {
    let world = World::new("", false);
    world.plant_mark();
    let filed = result(&world.preserve());
    let file = PathBuf::from(filed["attempt"]["file"]["path"].as_str().unwrap());
    let kept = world
        .state
        .join(format!("items/KEN-1/private-{}.bundle", world.head()));
    let args = ["private", "copy", "--item", ITEM];

    let bare = world.root.join("without-base");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q"]);
    let out = world.command(&bare, &world.state, &args).output().unwrap();
    assert_eq!(refusal(&out).1, "base-missing");
    assert!(!kept.exists());

    let bytes = fs::read(&file).unwrap();
    fs::write(&file, &bytes[..bytes.len() - 1]).unwrap();
    assert_eq!(refusal(&world.overseer(&args)).1, "hash-mismatch");
    fs::remove_file(&file).unwrap();
    assert_eq!(refusal(&world.overseer(&args)).1, "file-missing");
    assert!(!kept.exists());
}

fn stopped_lane(runner: &Runner, private: bool) -> Value {
    let mut lane = support::lane(ITEM, "stopped", runner, Value::Null);
    lane["repo"] = json!("o/r");
    if private {
        lane["private"] = json!(true);
    }
    lane
}

/// A relaunch takes a worker's mark into the record and writes the file
/// again for a marked record, here and on a host. It empties neither.
#[test]
fn a_relaunch_keeps_the_mark_of_the_file_and_of_the_record() {
    for (hosted, marked) in [
        (false, "file"),
        (false, "unread file"),
        (false, "record"),
        (true, "file"),
        (true, "record"),
    ] {
        let row = format!("hosted={hosted} marked={marked}");
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        link(runner.state_dir(), "worktree");
        let mut request = support::launch_request(ITEM, runner.state_dir());
        let mut lane = stopped_lane(&runner, marked == "record");
        let mut mark = runner.state_dir().join(".git/lane-private");
        if hosted {
            let (wt, clone, tools) = (root.join("host-wt"), root.join("clone"), root.join("tools"));
            let git_dir = clone.join(".git/worktrees/lane");
            for made in [
                &wt,
                &git_dir,
                &tools,
                &clone.join(".git/lane-mail"),
                &clone.join(".git/lane-launch"),
                &root.join(".claude"),
            ] {
                fs::create_dir_all(made).unwrap();
            }
            link(&wt, "worktree");
            link(&clone, "worktree");
            fs::write(wt.join(".git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
            let launch = json!({"identity_file": "/pid", "runtime": "/cache/bin/orch-runtime-k"});
            let launch_file = clone.join(".git/lane-launch/ken-1.json");
            fs::write(launch_file, launch.to_string()).unwrap();
            let consent = "{\"skipDangerousModePermissionPrompt\": true}\n";
            fs::write(root.join(".claude/settings.json"), consent).unwrap();
            let provider = root.join("provider");
            disk_provider(&provider, &root, &wt);
            let ssh = support::fixtures().join("ssh/ssh");
            std::os::unix::fs::symlink(ssh, tools.join("ssh")).unwrap();
            std::os::unix::fs::symlink(support::stub("stub-confirm"), tools.join("claude"))
                .unwrap();
            runner.tools = Some(tools);
            request["host"] = json!(provider);
            request["repo"] = json!("o/r");
            lane["host"] = json!(provider);
            lane["kind"] = json!("ssh");
            lane["mail_root"] = json!(wt);
            lane["checkout"] = json!(runner.state_dir());
            mark = git_dir.join("lane-private");
        }
        match marked {
            "file" => fs::write(&mark, "worker\n").unwrap(),
            "unread file" => std::os::unix::fs::symlink("gone", &mark).unwrap(),
            _ => {}
        }
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([lane]);
        runner.write_fleet(&fleet);
        let report = support::effect_report(&runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{row}: {report}");
        assert_eq!(runner.fleet()["lanes"][0]["private"], true, "{row}");
        assert_eq!(fs::read_to_string(&mark).unwrap(), "private\n", "{row}");
    }
}

/// The launch of a marked item as a cloud session ends before it makes a
/// worktree or a branch.
#[test]
fn a_marked_item_launches_no_cloud_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), "fleet");
    let runner = Runner::new(&server, "stub-confirm");
    runner.init_fleet();
    let brief = dir.path().join("brief.md");
    fs::write(&brief, "Do the thing.\n").unwrap();
    let log = dir.path().join("worktree.log");
    let cli = dir.path().join("worktree");
    write_executable(
        &cli,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", log.display()),
    );
    let mut fleet = runner.fleet();
    fleet["lanes"] = json!([stopped_lane(&runner, true)]);
    runner.write_fleet(&fleet);
    let mut request = support::launch_request(ITEM, runner.state_dir());
    request["host"] = json!("claude-cloud");
    request["brief_file"] = json!(brief);
    let out = runner.op_fleet_env(&request, &[("WORKTREE_CLI", cli.to_str().unwrap())]);
    let report = support::effect_report(&out);
    assert_eq!(report["intent"]["outcome"], "failed", "{report}");
    assert_eq!(
        report["intent"]["observation"]["cause"], "cloud-session-invalid cause=private",
        "{report}"
    );
    assert!(!log.exists(), "the launch ran the worktree package");
}

impl World {
    /// A hosted worker behind the whole provider a pause and a close ask:
    /// [`disk_provider`], and before it the sandbox's stop and a close that
    /// preserves the branch as a host does, with the checkout's own package.
    /// `file-close` enables the bundle contract and sets which archives exist.
    /// `unread` in the fixture's root makes the mark's `cat` fail, and
    /// `sandbox` names a state in which no file of the host answers: `gone`
    /// off the list, `unlisted` where the list fails too.
    fn closable(status: &str) -> World {
        let world = World::new("", true);
        // The package beside the built runtime, which its script starts.
        let pkg = world.root.join("pkg");
        fs::create_dir_all(pkg.join("orch/scripts")).unwrap();
        let copied = program("cp")
            .arg("-R")
            .arg(skills().join("worktree"))
            .arg(&pkg)
            .output()
            .unwrap();
        assert!(copied.status.success(), "{}", stderr(&copied));
        for (at, target) in [
            ("github", skills().join("github")),
            ("orch/scripts/orch-runtime", support::binary()),
        ] {
            std::os::unix::fs::symlink(target, pkg.join(at)).unwrap();
        }
        let host = world.root.join("host");
        write_executable(
            &host,
            format!(
                r#"#!/bin/bash
printf '%s\n' "$*" >> '{root}/host.log'
sandbox="$(cat '{root}/sandbox' 2>/dev/null)"
case "$sandbox:$1" in
  :* | *:capabilities | *:archive-read) ;;
  gone:list) exit 0 ;;
  gone:close) echo "closed=absent item=$3"; exit 0 ;;
  gone:*) echo "item-unknown item=$3" >&2; exit 4 ;;
  stopped:list) printf 'o/r/%s\tstopped\t-\tlane.example\n' {ITEM}; exit 0 ;;
  *) echo "sandbox-unreachable item=$3" >&2; exit 4 ;;
esac
file_close="$(cat '{root}/file-close' 2>/dev/null)"
case "$1" in
  capabilities)
    [ "$file_close" != unread ] || exit 1
    printf 'kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tpane=local\tstop=verb\trelaunch=resume\tpark=verb\taccounts=none\tpool=plan\tland=lane\tpreserve-branch=verb'
    [ -z "$file_close" ] || printf '\tpreserve-file=verb'
    printf '\n' ;;
  stop-sandbox)
    if [ "$2" = --check ]; then echo "sandbox-stoppable item=$4"; else
      cp '{root}/state/workflow-state-oversee.json' '{root}/fleet-at-stop.json' || exit 1
      echo "sandbox-stopped item=$3"
    fi ;;
  status) echo exited ;;
  stop) echo "stopped item=$3 processes=0" ;;
  list) printf 'o/r/%s\thosted\t-\tlane.example\n' {ITEM} ;;
  close)
    case " $* " in
      *' --preserve-file '*)
        [ -n "$file_close" ] || exit 2
        head="$(git -C '{wt}' rev-parse refs/heads/ken-1)" || exit 1
        bundle='{root}/archive.bundle'
        other='{root}/recovery.bundle'
        if [ "$file_close" != records ]; then
          git -C '{wt}' bundle create --quiet "$bundle" ken-1 ^origin/main || exit 1
          [ ! -f '{root}/bad-bundle' ] || printf 'invalid bundle\n' > "$bundle"
          if ! git -C '{main}' bundle verify "$bundle" >/dev/null 2>&1; then
            echo 'lane-host-daytona: archive-bundle-failed step=verify' >&2
            echo 'lane-host-daytona: close-stopped fix=none' >&2
            exit 1
          fi
          hash="$(sha256sum "$bundle")" || exit 1
        fi
        if [ "$file_close" = two ]; then
          git -C '{wt}' bundle create --quiet "$other" HEAD recovery ^origin/main || exit 1
          git -C '{main}' bundle verify "$other" >/dev/null 2>&1 || exit 1
          other_hash="$(sha256sum "$other")" || exit 1
        fi
        rm -rf '{wt}'
        printf 'gone\n' > '{root}/sandbox'
        printf 'preserved=%s\n' "$head"
        [ "$file_close" = bundles ] || printf 'kept=%s\n' '{root}/records.tar'
        if [ "$file_close" = two ]; then
          printf 'kept=%s\nkept-sha256=%s path=%s\n' "$other" "${{other_hash%% *}}" "$other"
        fi
        if [ "$file_close" != records ]; then
          printf 'kept=%s\nkept-sha256=%s path=%s\n' "$bundle" "${{hash%% *}}" "$bundle"
        fi
        exit 0 ;;
    esac
    case " $* " in
      *' --preserve-branch '*)
        cd '{main}' || exit 1
        said="$('{pkg}/worktree/scripts/worktree' preserve-branch --checkout '{wt}' --item "$3" 2>&1)" \
          || {{ printf '%s\n' "$said" >> '{root}/close.log'; echo "close-preserve-failed item=$3 cause=push-stopped fix=none" >&2; exit 75; }}
        head="$(git -C '{wt}' rev-parse HEAD)" || exit 1
        printf 'preserved=%s\n' "$head" ;;
    esac
    rm -rf '{wt}'
    echo 'kept=none' ;;
  archive-read)
    [ "$#" -eq 2 ] || exit 2
    case "$2" in '{root}/archive.bundle' | '{root}/recovery.bundle') ;; *) exit 2 ;; esac
    cp '{root}/state/workflow-state-oversee.json' '{root}/fleet-at-copy.json' || exit 1
    case "$(cat '{root}/copy-failure' 2>/dev/null)" in
      short) head -c 12 "$2"; exit 1 ;;
      hash) printf 'wrong bytes\n'; exit 0 ;;
      refused) echo 'lane-host-daytona: archive-read-failed cause=fixture' >&2; exit 1 ;;
    esac
    exec cat "$2" ;;
  cat) case "$4" in */lane-private) [ ! -e '{root}/unread' ] || {{ echo 'fixture-file-read-failed' >&2; exit 1; }} ;; esac
    exec '{root}/provider' "$@" ;;
  *) exec '{root}/provider' "$@" ;;
esac
"#,
                root = world.root.display(),
                main = world.main.display(),
                pkg = pkg.display(),
                wt = world.wt.display(),
            ),
        );
        let mut lane = world.lane();
        lane["host"] = json!(host);
        lane["repo"] = json!("o/r");
        lane["status"] = json!(status);
        world.write_lane(lane);
        world
    }

    fn fleet_op(&self, request: Value) -> Output {
        self.overseer(&["op", "--fleet", "--request-json", &request.to_string()])
    }

    fn park(&self) -> Output {
        let clean = json!({"head": self.head(), "branch": "ken-1", "porcelain": "",
            "at": "2026-01-29T16:00:00Z"});
        fs::write(self.wt.join("tmp/park-status.json"), clean.to_string()).unwrap();
        self.fleet_op(json!({"op": "close-lane", "item": ITEM, "mode": {"park": {"hold": true}}}))
    }

    fn set_lane(&self, field: &str, value: Value) {
        let mut lane = self.lane();
        lane[field] = value;
        self.write_lane(lane);
    }

    /// The worker files its head and the overseer copies it.
    fn copied(&self) {
        assert_eq!(self.preserve().status.code(), Some(1));
        result(&self.overseer(&["private", "copy", "--item", ITEM]));
    }

    fn host_log(&self) -> String {
        fs::read_to_string(self.root.join("host.log")).unwrap_or_default()
    }

    fn host_calls(&self, verb: &str) -> Vec<String> {
        self.host_log()
            .lines()
            .filter(|line| line.split_whitespace().next() == Some(verb))
            .map(str::to_owned)
            .collect()
    }
}

/// Both requests that close a lane in full.
fn closes() -> [Value; 2] {
    [
        json!({"op": "close-lane", "item": ITEM}),
        json!({"op": "close-owned-resources", "item": ITEM, "ended": {"source": "test"}}),
    ]
}

fn field(out: &Output, name: &str) -> Option<String> {
    let reply = support::reply(out);
    let fields = reply["refusal"]["fields"].as_array().cloned();
    let pairs = fields.unwrap_or_default();
    let named = pairs.iter().find(|pair| pair[0] == name)?;
    named[1].as_str().map(str::to_owned)
}

#[track_caller]
fn unpushed(out: &Output, copy: Option<&str>) {
    assert_eq!(refusal(out).0, "park-refused");
    assert_eq!(field(out, "reason").as_deref(), Some("unpushed"));
    assert_eq!(field(out, "copy").as_deref(), copy, "{}", stderr(out));
}

#[track_caller]
fn unsupported_close(out: &Output) {
    let reply = support::reply(out);
    let refused = "hosted-close-unsupported";
    let cause = reply
        .pointer("/result/observation/cause")
        .or_else(|| reply.pointer("/result/effect/report/intent/observation/cause"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        cause.contains(refused)
            || reply["refusal"]["fields"]
                .as_array()
                .is_some_and(|fields| fields.contains(&json!(["cause", refused]))),
        "{reply}"
    );
}

fn bundle_close_at(path: &Path, head: &str) -> Value {
    let fleet: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    fleet["intents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|intent| intent["observation"]["preserve_file"]["head"] == head)
        .unwrap_or_else(|| panic!("no recorded bundle for {head}: {fleet}"))
        .clone()
}

/// A pause leaves no head behind that only the stopped sandbox holds: a
/// marked one is on the base or in the overseer's checked copy.
#[test]
fn a_pause_of_a_private_item_needs_a_copy_of_exactly_its_head() {
    let world = World::closable("stopped");
    world.plant_mark();
    unpushed(&world.park(), Some("missing"));
    world.copied();
    commit(&world.wt, "newer");
    unpushed(&world.park(), Some("old"));
    world.copied();
    // Off the mark, the copy says nothing of a head origin lacks.
    result(&world.overseer(&["private", "clear", "--item", ITEM]));
    unpushed(&world.park(), None);
    world.plant_mark();
    let parked = result(&world.park());
    assert_eq!(parked["word"], "parked", "{parked}");
    assert_eq!(world.lane()["parked"]["head"], world.head());
    assert_eq!(world.pushes(), "");
    let called = world.host_log();
    assert!(called.contains("stop-sandbox --item"), "{called}");
    assert_eq!(world.lane()["private"], true, "parked fleet record");
    let at_stop: Value =
        serde_json::from_slice(&fs::read(world.root.join("fleet-at-stop.json")).unwrap()).unwrap();
    assert_eq!(at_stop["lanes"][0]["private"], true, "fleet record at stop");
    unsupported_close(&world.fleet_op(closes()[0].clone()));
    assert!(world.host_calls("close").is_empty());
    assert!(world.wt.join(".git").exists());
}

#[test]
fn a_pause_of_a_private_item_takes_a_head_the_base_or_origin_holds() {
    for held in ["base", "origin"] {
        let world = World::closable("stopped");
        if held == "base" {
            git(&world.wt, &["reset", "-q", "--hard", "origin/main"]);
        } else {
            git(
                &world.wt,
                &["push", "-q", "origin", "HEAD:refs/heads/ken-1"],
            );
            git(&world.wt, &["fetch", "-q", "origin"]);
        }
        world.plant_mark();
        let parked = result(&world.park());
        assert_eq!(parked["word"], "parked", "{held}: {parked}");
        assert_eq!(world.lane()["private"], true, "{held}: parked fleet record");
        let at_stop: Value =
            serde_json::from_slice(&fs::read(world.root.join("fleet-at-stop.json")).unwrap())
                .unwrap();
        assert_eq!(
            at_stop["lanes"][0]["private"], true,
            "{held}: fleet record at stop"
        );
    }
}

/// Neither request that can remove a local worker's checkout does so, or
/// stops anything, while no copy holds its head.
#[test]
fn a_local_close_of_a_private_item_needs_a_copy_of_its_head() {
    for request in closes() {
        let world = World::new("", false);
        world.set_lane("status", json!("stopped"));
        world.set_lane("private", json!(true));
        world.plant_mark();
        let before = world.lane();
        let refused = |copy: &str| {
            let out = world.fleet_op(request.clone());
            assert_eq!(refusal(&out), ("private-refused".into(), copy.into()));
            assert_eq!(world.lane(), before, "{request}");
            assert!(world.wt.join(".git").exists());
        };
        refused("copy-missing");
        world.copied();
        commit(&world.wt, "newer");
        refused("copy-old");
        world.copied();
        result(&world.fleet_op(request.clone()));
        assert_eq!(world.lane()["status"], "done", "{request}");
        assert_eq!(world.pushes(), "");
    }
}

/// An older provider never receives a stop or close for a recorded mark. Where
/// only the file is marked, its host's push check stops branch preservation,
/// and an unread file with it: origin takes no push.
#[test]
fn a_close_of_a_private_hosted_item_keeps_its_sandbox() {
    for request in closes() {
        for status in ["running", "stopped", "parked", "done"] {
            let row = format!("{status}: {request}");
            let world = World::closable(status);
            world.set_lane("private", json!(true));
            let out = world.fleet_op(request.clone());
            unsupported_close(&out);
            assert!(world.host_calls("stop").is_empty(), "{row}");
            assert!(world.host_calls("close").is_empty(), "{row}");
            assert_eq!(world.lane()["private"], true, "{row}");
            assert!(world.wt.join(".git").exists(), "{row}");
        }
    }
    for unread in [false, true] {
        let world = World::closable("stopped");
        fs::write(world.root.join("file-close"), "bundles").unwrap();
        world.plant_mark();
        if unread {
            fs::write(world.root.join("unread"), "").unwrap();
        }
        let answer = result(&world.fleet_op(closes()[0].clone()));
        assert_eq!(answer["word"], "unconfirmed", "unread={unread}: {answer}");
        let stopped = fs::read_to_string(world.root.join("close.log")).unwrap();
        assert!(stopped.contains("worktree-push-private: "), "{stopped}");
        assert_eq!(
            world.host_calls("close"),
            [format!("close --item {ITEM} --preserve-branch")]
        );
        assert_eq!(world.pushes(), "", "unread={unread}");
        assert!(world.wt.join(".git").exists(), "unread={unread}");
    }
}

#[test]
fn a_close_waits_for_the_provider_to_verify_the_bundle() {
    for request in closes() {
        let world = World::closable("stopped");
        world.set_lane("private", json!(true));
        let caps = world.root.join("file-close");
        fs::write(&caps, "unread").unwrap();
        let out = world.fleet_op(request.clone());
        assert_ne!(support::reply(&out)["result"]["word"], "closed");
        assert!(world.host_calls("close").is_empty());
        assert!(world.wt.join(".git").exists());

        fs::write(&caps, "bundles").unwrap();
        fs::write(world.root.join("bad-bundle"), "").unwrap();
        let observed = result(&world.fleet_op(request));
        let observation = observed
            .pointer("/effect/report/intent/observation")
            .unwrap_or(&observed["observation"]);
        assert_eq!(observation["host_close"], "failed", "{observed}");
        assert!(
            observation["cause"]
                .as_str()
                .unwrap()
                .contains("close exit=1"),
            "{observed}"
        );
        assert!(world.wt.join(".git").exists());
        assert!(world.host_calls("archive-read").is_empty());
        assert_eq!(world.lane()["status"], "stopped");
        assert_eq!(world.lane()["private"], true);
    }
}

#[test]
fn a_stopped_item_still_preserves_its_branch_when_the_mark_file_cannot_be_read() {
    for request in closes() {
        let world = World::closable("stopped");
        fs::write(world.root.join("unread"), "").unwrap();
        fs::write(world.root.join("file-close"), "bundles").unwrap();
        let head = world.head();
        result(&world.fleet_op(request));
        assert_eq!(world.lane()["status"], "done");
        assert!(world.lane().get("private").is_none(), "{}", world.lane());
        let log = world.host_log();
        assert!(!log.contains("/lane-private"), "{log}");
        assert_eq!(
            world.host_calls("close"),
            [format!("close --item {ITEM} --preserve-branch")]
        );
        let origin = world.root.join("origin.git");
        assert_eq!(git(&origin, &["rev-parse", "refs/heads/ken-1"]), head);
        assert!(!world.wt.exists());
    }
}

#[test]
fn a_landed_item_still_closes_when_the_mark_file_cannot_be_read() {
    let world = World::closable("stopped");
    fs::write(world.root.join("unread"), "").unwrap();
    fs::write(world.root.join("file-close"), "bundles").unwrap();
    let head = world.head();
    git(&world.wt, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    git(&world.main, &["fetch", "-q", "origin"]);
    let landed_at = "2026-01-29T16:00:00Z";
    world.set_lane("launched_at", world.lane()["session_since"].clone());
    world.set_lane(
        "cycle",
        json!({"commit": head, "stamps": {"merged": landed_at}}),
    );
    fs::write(
        support::item_record(&world.worker_state, ITEM),
        json!({"closed_out_at": landed_at}).to_string(),
    )
    .unwrap();
    let pushed = world.pushes();
    let closed = result(&world.fleet_op(json!({
        "op": "close-lane", "item": ITEM, "require_merge": true,
    })));
    assert_eq!(closed["word"], "closed", "{closed}");
    assert_eq!(world.lane()["status"], "done");
    let log = world.host_log();
    assert!(!log.contains("/lane-private"), "{log}");
    assert_eq!(world.host_calls("close"), [format!("close --item {ITEM}")]);
    assert_eq!(world.pushes(), pushed);
    assert!(!world.wt.exists());
}

#[test]
fn private_copy_retries_the_bundle_from_a_confirmed_close() {
    for (failure, archives, request, stale_listing) in [
        ("short", "bundles", closes()[0].clone(), false),
        ("hash", "both", closes()[1].clone(), false),
        ("refused", "both", closes()[0].clone(), false),
        ("short", "bundles", closes()[0].clone(), true),
    ] {
        let world = World::closable("stopped");
        let head = world.head();
        let archive = world.root.join("archive.bundle");
        let copy = support::item_record(&world.state, ITEM)
            .with_file_name(format!("private-{head}.bundle"));
        let failed = world.root.join("copy-failure");
        fs::write(&failed, failure).unwrap();
        fs::write(world.root.join("file-close"), archives).unwrap();
        world.set_lane("private", json!(true));
        let attempt = result(&world.fleet_op(request));
        assert!(!world.wt.exists(), "{failure}: {attempt}");
        assert!(!copy.exists(), "{failure}: {attempt}");
        assert_eq!(world.lane()["status"], "done", "{failure}: {attempt}");
        assert_eq!(world.lane()["private"], true, "{failure}: {attempt}");
        let hash = sha256(&archive);
        let recorded = bundle_close_at(&world.root.join("fleet-at-copy.json"), &head);
        let found = &recorded["observation"]["preserve_file"];
        assert_eq!(found["bundles"], json!([{"path": archive, "sha256": hash}]));
        let kept = if archives == "bundles" {
            "kept=none".to_owned()
        } else {
            format!("kept={}", world.root.join("records.tar").display())
        };
        assert_eq!(found["line"], kept);
        let confirmed = bundle_close_at(&world.fleet_path(), &head);
        assert_eq!(confirmed["outcome"], "confirmed", "{failure}: {confirmed}");
        let reply = attempt.to_string();
        assert!(reply.contains("private copy --item"), "{failure}: {reply}");

        fs::remove_file(failed).unwrap();
        if stale_listing {
            fs::write(world.root.join("sandbox"), "stopped").unwrap();
        }
        let listings = world.host_calls("list").len();
        let repeated = result(&world.overseer(&["private", "copy", "--item", ITEM]));
        if stale_listing {
            assert_eq!(world.host_calls("list").len(), listings);
        }
        assert_eq!(world.lane()["status"], "done", "{failure}: {repeated}");
        assert_eq!(world.lane()["private"], true, "{failure}: {repeated}");
        assert_eq!(sha256(&copy), hash, "{failure}: {repeated}");
        let close_calls = world.host_calls("close");
        assert_eq!(close_calls.len(), 1, "{failure}: {close_calls:?}");
        assert!(
            close_calls[0]
                .split_whitespace()
                .any(|arg| arg == "--preserve-file"),
            "{close_calls:?}"
        );
        assert_eq!(world.host_calls("archive-read").len(), 2, "{failure}");
        assert_eq!(world.pushes(), "", "{failure}");
    }
}

#[test]
fn a_window_close_retry_keeps_the_bundle_available_for_private_copy() {
    let world = World::closable("stopped");
    let server = Server::start(&world.root, "fleet");
    let pane = server.open_idle(ITEM, &world.main);
    let mut lane = world.lane();
    lane["private"] = json!(true);
    lane["viewer"] = json!(true);
    lane["launch"] = json!({"pane": pane, "server": server.pid, "server_start": server.start});
    world.write_lane(lane);
    let head = world.head();
    fs::write(world.root.join("file-close"), "bundles").unwrap();
    let failed = world.root.join("copy-failure");
    let tools = [
        support::fixtures().join("tmux-fail"),
        world.root.join("bin"),
    ];
    let request = closes()[1].to_string();
    let close = |failure: &str| {
        world
            .command(
                &world.main,
                &world.state,
                &["op", "--fleet", "--request-json", &request],
            )
            .env("PATH", tool_path(&[&tools[0], &tools[1]]))
            .env("TMUX", format!("{},0,0", server.socket.display()))
            .env("AGENT_RUNTIME_TMUX_SESSION", &server.session)
            .env("TMUX_REAL", support::which_tmux())
            .env("TMUX_FAIL_VERB", failure)
            .output()
            .unwrap()
    };
    let held = support::effect_report(&close("kill-window"));
    assert_eq!(held["intent"]["outcome"], "unconfirmed", "{held}");
    assert!(server.panes().contains(&pane), "{held}");
    assert!(!world.wt.exists(), "{held}");
    assert!(world.host_calls("archive-read").is_empty(), "{held}");
    let receipt = &held["intent"]["observation"]["preserve_file"];
    assert_eq!(receipt["head"], head, "{held}");
    assert_eq!(
        bundle_close_at(&world.fleet_path(), &head)["observation"]["preserve_file"],
        *receipt
    );

    fs::write(&failed, "refused").unwrap();
    let done = support::effect_report(&close(""));
    assert_eq!(done["intent"]["outcome"], "confirmed", "{done}");
    let observation = &done["intent"]["observation"];
    assert_eq!(observation["preserve_file"], *receipt);
    assert_eq!(
        observation["preserve_copy"]["retry"],
        format!("orch-runtime private copy --item {ITEM}")
    );
    assert_eq!(
        bundle_close_at(&world.fleet_path(), &head)["observation"]["preserve_file"],
        *receipt
    );
    assert!(!server.panes().contains(&pane), "{done}");
    assert_eq!(world.host_calls("close").len(), 1);

    fs::remove_file(failed).unwrap();
    result(&world.overseer(&["private", "copy", "--item", ITEM]));
    let copy =
        support::item_record(&world.state, ITEM).with_file_name(format!("private-{head}.bundle"));
    assert_eq!(sha256(&copy), sha256(&world.root.join("archive.bundle")));
}

#[test]
fn a_parked_marked_item_closes_without_copying_a_head_the_remote_holds() {
    let world = World::closable("stopped");
    git(&world.wt, &["reset", "-q", "--hard", "origin/main"]);
    world.plant_mark();
    assert_eq!(result(&world.park())["word"], "parked");
    fs::write(world.root.join("file-close"), "records").unwrap();
    let closed = result(&world.fleet_op(closes()[0].clone()));
    assert_eq!(closed["word"], "closed", "{closed}");
    assert_eq!(world.lane()["private"], true);
    assert!(!world.wt.exists());
    assert!(world.host_calls("archive-read").is_empty());
    let archive = format!("kept={}", world.root.join("records.tar").display());
    assert_eq!(closed["observation"]["host_close"], archive);
}

#[test]
fn a_close_keeps_the_bundle_with_the_item_branch() {
    let world = World::closable("stopped");
    world.set_lane("private", json!(true));
    fs::write(world.root.join("file-close"), "two").unwrap();
    let head = world.head();
    git(&world.wt, &["branch", "recovery", &head]);
    let closed = result(&world.fleet_op(closes()[0].clone()));
    assert_eq!(closed["word"], "closed", "{closed}");
    let item_file = support::item_record(&world.state, ITEM);
    let copy = item_file.with_file_name(format!("private-{head}.bundle"));
    assert_eq!(sha256(&copy), sha256(&world.root.join("archive.bundle")));
    let other = world.root.join("recovery.bundle");
    let close = bundle_close_at(&world.fleet_path(), &head);
    let bundles = close["observation"]["preserve_file"]["bundles"]
        .as_array()
        .unwrap();
    assert!(bundles.contains(&json!({"path": other, "sha256": sha256(&other)})));
    let local_bundles: Vec<_> = fs::read_dir(item_file.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "bundle"))
        .collect();
    assert_eq!(local_bundles, [copy]);
    assert_eq!(world.pushes(), "");
}

/// A mark comes off a hosted item whose sandbox is gone, and the item then
/// closes. A sandbox that is listed, or that no list answers for, keeps it.
#[test]
fn a_private_hosted_item_without_a_sandbox_clears_and_then_closes() {
    let world = World::closable("stopped");
    world.set_lane("private", json!(true));
    let clear = || world.overseer(&["private", "clear", "--item", ITEM]);
    let marked = world.lane();
    for (sandbox, cause) in [("unlisted", "file-unread"), ("stopped", "sandbox-unread")] {
        fs::write(world.root.join("sandbox"), sandbox).unwrap();
        let refused = ("private-refused".into(), cause.into());
        assert_eq!(refusal(&clear()), refused, "{sandbox}");
        assert_eq!(world.lane(), marked, "{sandbox}");
    }
    fs::write(world.root.join("sandbox"), "gone").unwrap();
    let cleared = json!({"item": ITEM, "private": false, "carried": false});
    assert_eq!(result(&clear()), cleared);
    let closed = result(&world.fleet_op(closes()[0].clone()));
    assert_eq!(closed["word"], "closed", "{closed}");
    assert_eq!(
        closed["observation"]["host_close"],
        "closed=absent item=KEN-1"
    );
    assert_eq!(world.lane()["status"], "done");
}

/// A close whose checkout is held after the item's files left, the copy with
/// them, ends on its repeat. A close that removed nothing yet still asks.
#[test]
fn a_repeated_close_of_a_private_item_asks_for_its_copy_once() {
    let terminal = json!({"op": "close-owned-resources", "item": ITEM,
        "terminal": {"verdict": "completed", "source": "test"}});
    for repeat in [closes()[0].clone(), terminal.clone()] {
        let world = World::new("", false);
        world.set_lane("status", json!("stopped"));
        world.set_lane("private", json!(true));
        world.plant_mark();
        world.copied();
        // The merge check of the checkout's release has no answer at first.
        let (cli, down) = (world.root.join("cli"), world.root.join("down"));
        let real = skills().join("worktree/scripts/worktree");
        write_executable(
            &cli,
            format!(
                "#!/bin/sh\n[ \"$1\" != merged ] || [ ! -e '{}' ] || exit 2\nexec '{}' \"$@\"\n",
                down.display(),
                real.display()
            ),
        );
        let settings = world.main.join("kendex.settings.toml");
        let text = fs::read_to_string(&settings).unwrap();
        fs::write(
            &settings,
            format!("{text}WORKTREE_CLI = \"{}\"\n", cli.display()),
        )
        .unwrap();
        fs::write(&down, "").unwrap();
        let held = result(&world.fleet_op(terminal.clone()));
        let observed = &held["effect"]["report"]["intent"]["observation"];
        assert_eq!(observed["item_files"], "removed", "{held}");
        assert_eq!(observed["worktree"], "unreadable", "{held}");
        assert_eq!(world.lane()["status"], "stopped", "{held}");
        fs::remove_file(&down).unwrap();
        let ended = result(&world.fleet_op(repeat.clone()));
        assert_eq!(world.lane()["status"], "done", "{repeat}: {ended}");
        assert!(world.wt.join(".git").exists(), "{repeat}");
        assert_eq!(world.pushes(), "");
    }
}

#[test]
fn a_hosted_park_waits_for_a_readable_checkout() {
    let world = World::closable("stopped");
    git(
        &world.wt,
        &["push", "-q", "origin", "HEAD:refs/heads/ken-1"],
    );
    git(&world.wt, &["fetch", "-q", "origin"]);
    let unread = world.root.join("unread");
    fs::write(&unread, "").unwrap();
    let park = world.park();
    assert_eq!(refusal(&park).0, "park-refused");
    let cause = field(&park, "cause").unwrap();
    assert!(cause.contains("fixture-file-read-failed"), "{cause}");
    assert!(world.lane().get("private").is_none());
    assert!(!world.host_log().contains("stop-sandbox --item"));

    fs::remove_file(unread).unwrap();
    assert_eq!(result(&world.park())["word"], "parked");
    assert!(world.lane().get("private").is_none());
}

/// An unread mark counts as set where a local close could lose the head.
#[test]
fn an_unread_mark_counts_at_a_local_close() {
    let world = World::new("", false);
    world.set_lane("status", json!("stopped"));
    std::os::unix::fs::symlink("gone", world.mark()).unwrap();
    let out = world.fleet_op(closes()[0].clone());
    assert_eq!(
        refusal(&out),
        ("private-refused".into(), "copy-missing".into())
    );
    assert_eq!(world.lane()["status"], "stopped");
}

/// A hosted restart goes on where its provider does not answer for the mark,
/// and its reply names the item whose record can be behind.
#[test]
fn a_hosted_relaunch_names_a_mark_its_host_did_not_read() {
    for unread in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let server = Server::start(dir.path(), "fleet");
        let mut runner = Runner::new(&server, "stub-confirm");
        runner.init_fleet();
        link(runner.state_dir(), "worktree");
        let (wt, clone, tools) = (root.join("host-wt"), root.join("clone"), root.join("tools"));
        let git_dir = clone.join(".git/worktrees/lane");
        for made in [
            &wt,
            &git_dir,
            &tools,
            &clone.join(".git/lane-mail"),
            &clone.join(".git/lane-launch"),
            &root.join(".claude"),
        ] {
            fs::create_dir_all(made).unwrap();
        }
        fs::write(wt.join(".git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
        let launch = json!({"identity_file": "/pid", "runtime": "/cache/bin/orch-runtime-k"});
        fs::write(
            clone.join(".git/lane-launch/ken-1.json"),
            launch.to_string(),
        )
        .unwrap();
        let consent = "{\"skipDangerousModePermissionPrompt\": true}\n";
        fs::write(root.join(".claude/settings.json"), consent).unwrap();
        disk_provider(&root.join("provider"), &root, &wt);
        let host = root.join("host");
        write_executable(
            &host,
            format!(
                "#!/bin/bash\ncase \"$1 $4\" in 'cat '*/lane-private) [ {unread} = false ] || exit 1 ;; esac\nexec '{}' \"$@\"\n",
                root.join("provider").display()
            ),
        );
        let ssh = support::fixtures().join("ssh/ssh");
        std::os::unix::fs::symlink(ssh, tools.join("ssh")).unwrap();
        std::os::unix::fs::symlink(support::stub("stub-confirm"), tools.join("claude")).unwrap();
        runner.tools = Some(tools);
        let mut request = support::launch_request(ITEM, runner.state_dir());
        request["host"] = json!(host);
        request["repo"] = json!("o/r");
        let mut lane = stopped_lane(&runner, false);
        lane["host"] = json!(host);
        lane["kind"] = json!("ssh");
        lane["mail_root"] = json!(wt);
        lane["checkout"] = json!(runner.state_dir());
        let mut fleet = runner.fleet();
        fleet["lanes"] = json!([lane]);
        runner.write_fleet(&fleet);
        let report = support::effect_report(&runner.op_fleet(&request));
        assert_eq!(report["intent"]["outcome"], "confirmed", "{report}");
        let named = if unread { json!(ITEM) } else { Value::Null };
        assert_eq!(
            report["intent"]["observation"]["private_unread"], named,
            "{report}"
        );
        assert!(runner.fleet()["lanes"][0].get("private").is_none());
    }
}
