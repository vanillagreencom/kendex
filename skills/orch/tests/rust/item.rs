//! The item transitions: rounds, validation admission, accepted results with
//! their outcome and end, a round's admitted runs reconciled against the host,
//! the verification record and the handoff record. Each row applies the
//! library's operations to the item fixture beside this file, under an
//! injected clock; the last rows run
//! the built binary so the wire names of the new fields are the ones a workflow
//! writes.
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests hold owned children and wait on real time for them"
)]

use agent_runtime::record::{Document, Locking};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
mod support;

use std::process::{Child, Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use agent_runtime::journal::Env;
use orch_runtime::error::Error;
use orch_runtime::ops::{
    AcceptResult, Applied, Attempt, BeginRound, EndSource, OpenRun, ReconcileRound, RecordHandoff,
    RecordValidationAdmission, RecordVerification, Relaunch, Report, Request, ResumeHandoff,
    RoundKind, RunCause, RunState, apply,
};
use orch_runtime::state::{ItemState, Record, Stage, StageKind, StageOutcome};
use serde_json::{Value, json};

const ITEM: &str = include_str!("fixtures/workflow-state-KEN-4687.json");
/// The fixture's open dev round and its start.
const ROUND: &str = "1769600000123456789-1837";
const ROUND_START: u64 = 1_769_600_000;
const NOW_SECS: u64 = 1_769_700_000;
const NOW_NANOS: u128 = 1_769_700_000_123_456_789;
const BASE_NONCE: u32 = 4242;
const LOCK: Locking = Locking::FLOCK;
/// The fixture's recorded worktree.
const WORKTREE: &str = "/home/u/dev/.worktrees/kendex/ken-4687";

/// The base stamp a row mints with: `2026-01-29T15:20:00Z`, nonce 4242.
fn env() -> Env {
    Env {
        now_secs: NOW_SECS,
        now_nanos: NOW_NANOS,
        nonce: BASE_NONCE,
        owner: None,
    }
}

fn at(now_secs: u64) -> Env {
    Env { now_secs, ..env() }
}

/// The nonces `run` mints: one per call, as one process mints one `Env`
/// per request, so two calls never replay a stamp.
static NONCES: AtomicU32 = AtomicU32::new(BASE_NONCE + 1);

/// Apply `request` as one call of the runtime at `now_secs`, with a fresh
/// nonce.
fn run_at(path: &Path, request: &Request, now_secs: u64) -> Result<Applied, Error> {
    let env = Env {
        nonce: NONCES.fetch_add(1, Ordering::Relaxed),
        ..at(now_secs)
    };
    apply(path, request, &env, LOCK)
}

fn run(path: &Path, request: &Request) -> Result<Applied, Error> {
    run_at(path, request, NOW_SECS)
}

fn item_file(dir: &Path) -> PathBuf {
    let path = support::item_record(dir, "KEN-4687");
    fs::write(&path, ITEM).unwrap();
    path
}

fn object(path: &Path) -> Document {
    match serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap() {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

fn item(path: &Path) -> ItemState {
    ItemState::view(path, &object(path)).unwrap()
}

fn keys(doc: &Document) -> Vec<String> {
    doc.keys().cloned().collect()
}

fn begin(kind: RoundKind) -> Request {
    Request::BeginRound(BeginRound {
        kind,
        body_revision: None,
        group: None,
        exception: None,
        checkpoint_base: None,
    })
}

fn admit(round: &str, run_dir: Option<&str>) -> Request {
    Request::RecordValidationAdmission(RecordValidationAdmission {
        round_id: round.into(),
        run_dir: run_dir.map(str::to_owned),
        attempt: Attempt::Current,
    })
}

fn admit_next(round: &str) -> Request {
    Request::RecordValidationAdmission(RecordValidationAdmission {
        round_id: round.into(),
        run_dir: None,
        attempt: Attempt::Next,
    })
}

fn admitted(applied: Applied) -> orch_runtime::ops::ValidationAdmitted {
    let Report::RecordValidationAdmission(a) = applied.report else {
        panic!("{:?}", applied.report)
    };
    a
}

fn accept(
    round: &str,
    run_dir: Option<&str>,
    outcome: StageOutcome,
    end: Option<&Path>,
) -> Request {
    Request::AcceptResult(AcceptResult {
        round_id: round.into(),
        run_dir: run_dir.map(str::to_owned),
        outcome,
        end: end.map(|from_artifact| EndSource::Artifact {
            from_artifact: from_artifact.to_path_buf(),
        }),
        authorization: None,
        summary_file: None,
        attachments: Vec::new(),
        summary_comment: None,
        pending_summary_attachments: None,
    })
}

/// A file whose modification time is `mtime` epoch seconds: the artifact an
/// acceptance rests on.
fn artifact(dir: &Path, name: &str, mtime: u64) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, "{}").unwrap();
    File::open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(mtime))
        .unwrap();
    path
}

fn handoff_with(
    round: Option<&str>,
    relaunch: Option<Relaunch>,
    written_at: Option<&str>,
    remaining: &str,
    supersede: bool,
) -> Request {
    Request::RecordHandoff(Box::new(RecordHandoff {
        supersede,
        round_id: round.map(str::to_owned),
        merged: vec!["#2714".into()],
        remaining: vec![remaining.into()],
        branch: Some("rebuild/orch-architecture".into()),
        worktree: Some(WORKTREE.into()),
        open_pr: Value::Null,
        traps: vec!["the guard chain refuses the branch under main's scripts".into()],
        context: json!({"decision": "handoff", "source": "native"}),
        relaunch,
        session_id: None,
        pane_key: None,
        cause: None,
        model: None,
        written_at: written_at.map(str::to_owned),
    }))
}

fn handoff(round: Option<&str>, relaunch: Option<Relaunch>, written_at: Option<&str>) -> Request {
    handoff_with(round, relaunch, written_at, "merge-pr § 5 step 3", false)
}

fn resume() -> Request {
    Request::ResumeHandoff(ResumeHandoff {})
}

fn reconcile(round: &str) -> Request {
    Request::ReconcileRound(ReconcileRound {
        round_id: round.into(),
    })
}

fn validate_stages(path: &Path) -> Vec<Stage> {
    item(path)
        .stages
        .into_iter()
        .filter(|s| s.kind == StageKind::Validate)
        .collect()
}

mod dev_artifacts {
    use super::*;
    use agent_runtime::settings::Roots;
    use orch_runtime::ops::artifact::{self as receipt, CheckReturn};
    use orch_runtime::settings::{self, Flags};
    use std::sync::Arc;
    use std::time::SystemTime;
    use support::{fixtures, program, stderr};

    struct World {
        _dir: tempfile::TempDir,
        root: PathBuf,
        wt: PathBuf,
        state: PathBuf,
    }

    fn git(wt: &Path, args: &[&str]) -> String {
        let out = program("git")
            .arg("-C")
            .arg(wt)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }

    fn scripts() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../scripts")
            .canonicalize()
            .unwrap()
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let wt = root.join("wt");
            let state = root.join("state");
            fs::create_dir_all(wt.join("tmp")).unwrap();
            fs::create_dir(&state).unwrap();
            git(&wt, &["init", "-q", "-b", "main"]);
            git(&wt, &["config", "gc.auto", "0"]);
            git(&wt, &["config", "maintenance.auto", "false"]);
            fs::write(wt.join(".gitignore"), "tmp/\n.cache/\n").unwrap();
            fs::write(wt.join("app.txt"), "base\n").unwrap();
            git(&wt, &["add", ".gitignore", "app.txt"]);
            git(&wt, &["commit", "-qm", "base"]);
            git(&wt, &["switch", "-qc", "work"]);
            support::install_orch_scripts(&wt);
            let w = Self {
                _dir: dir,
                root,
                wt,
                state,
            };
            fs::write(w.item(), json!({"worktree":w.wt,"branch":"work","dev_round_id":"r1","stages":[{"kind":"dev","round_id":"r1","start":1,"end":null}]}).to_string()).unwrap();
            w
        }
        fn item(&self) -> PathBuf {
            support::item_record(&self.state, "issue-8")
        }
        fn doc(&self) -> Value {
            serde_json::from_str(&fs::read_to_string(self.item()).unwrap()).unwrap()
        }
        fn head(&self) -> String {
            git(&self.wt, &["rev-parse", "HEAD"])
        }
        fn tree(&self) -> String {
            git(&self.wt, &["rev-parse", "HEAD^{tree}"])
        }
        fn command(&self) -> Command {
            let mut command = support::isolated();
            command
                .arg("--state-dir")
                .arg(&self.state)
                .current_dir(&self.wt)
                .env(
                    "DEV_VALIDATE_CMD",
                    "printf 'validate: lanes=unit selection=battery\\n'",
                )
                .env("ORCH_PR_ORDER", "review-first")
                .env("WORKTREE_DEFAULT_BRANCH", "main")
                .env(
                    "CHANGE_SCOPE_PATHS_CLI",
                    scripts().join("../../change-scope/scripts/harness-only"),
                );
            command
        }
        fn run(&self, args: &[&str]) -> Output {
            self.command().args(args).output().unwrap()
        }
        fn identity(&self, round: &str) -> Vec<String> {
            vec![
                "--worktree".into(),
                self.wt.display().to_string(),
                "--issue".into(),
                "issue-8".into(),
                "--round-id".into(),
                round.into(),
            ]
        }
        fn call(&self, verb: &[&str], round: &str, args: &[&str]) -> Output {
            self.command()
                .args(verb)
                .args(self.identity(round))
                .args(args)
                .output()
                .unwrap()
        }
        fn stamp(&self, round: &str) -> Value {
            result(&self.call(
                &["round", "stamp"],
                round,
                &["--item", "1", "repair parser", "app.txt CLI input"],
            ))
        }
        fn round_path(&self, round: &str) -> PathBuf {
            self.wt.join(format!("tmp/dev-round-issue-8-{round}.json"))
        }
        fn receipt_path(&self, round: &str) -> PathBuf {
            self.wt.join(format!("tmp/dev-return-issue-8-{round}.json"))
        }
        fn check(&self, round: &str) -> Value {
            result(&self.call(
                &["dev-return", "check"],
                round,
                &["--expect-items-from-round"],
            ))
        }
        fn assert_watchdog_wait(&self, round: &str, flags: &[&str]) {
            let out = self
                .command()
                .args(["dev-return", "--text", "check", "--wait", "1"])
                .args(self.identity(round))
                .args(flags)
                .output()
                .unwrap();
            let answer: Value = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|e| panic!("watchdog output: {e}: {}", stderr(&out)));
            assert_eq!(out.status.code(), Some(1), "{answer}");
            assert_eq!(answer["verdict"], "wait", "{answer}");
            assert_eq!(answer["reason"], "missing", "{answer}");
        }
        fn write(&self, round: &str, kind: &str, validate: &str, extra: &[&str]) -> Output {
            let head = self.head();
            let mut args = vec![
                "--kind",
                kind,
                "--branch",
                "work",
                "--commit",
                &head,
                "--validate",
                validate,
            ];
            args.extend_from_slice(extra);
            self.call(&["dev-return", "write"], round, &args)
        }
        fn commit(&self, path: &str) {
            let file = self.wt.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "change\n").unwrap();
            git(&self.wt, &["add", path]);
            git(&self.wt, &["commit", "-qm", "change"]);
        }
        fn failing_receipt(&self, round: &str, kind: &str) -> Value {
            let mut v = json!({"schema_version":1,"round_id":round,"kind":kind,"issue":"issue-8","branch":"work","commit":self.head(),"validate":"FAILING: lint","validate_mode":null,"validate_time":null,"validate_note":null,"qa_labels":[],"summary_posted":false,"summary":null,"bundled":false,"items":[{"n":1,"decision":"Applied","reasoning":"parser input reaches this branch"}]});
            if kind == "implement" {
                v["baseline_lines"] = json!(1);
            }
            v
        }
        fn plant_receipt(&self, round: &str, v: &Value) {
            fs::write(self.receipt_path(round), v.to_string()).unwrap();
        }
        fn finished_run(&self, name: &str, mode: &str) -> PathBuf {
            let dir = self.wt.join(format!("tmp/dev-validate-{name}"));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("job.err"), "").unwrap();
            fs::write(
                dir.join("start"),
                format!(
                    "start=1\nvalidate-mode={mode}\nhead={}\nvalidate-base={}\n",
                    self.head(),
                    self.head()
                ),
            )
            .unwrap();
            fs::write(
                dir.join("cmd"),
                "printf 'validate: lanes=unit selection=battery\\n'",
            )
            .unwrap();
            fs::write(dir.join("paths"), "app.txt\n").unwrap();
            fs::write(dir.join("log"), "validate: lanes=unit selection=battery\n").unwrap();
            fs::write(
                dir.join("timing"),
                "started-at=2026-01-01T00:00:00Z\nended-at=2026-01-01T00:00:01Z\nseconds=1\n",
            )
            .unwrap();
            fs::write(dir.join("exit"), "guard-exit=0 at=2026-01-01T00:00:01Z\n").unwrap();
            dir
        }
        /// A run a stop ended before its executor wrote the sentinel: it
        /// reads no verdict with no timing, as its command names this
        /// process under a start it never had and no runner stands.
        fn stopped_run(&self, name: &str) -> PathBuf {
            let stopped = self.finished_run(name, "full");
            fs::remove_file(stopped.join("exit")).unwrap();
            let agent_runtime::reading::Reading::Live(me) =
                agent_runtime::process::identity(std::process::id())
            else {
                panic!("this process reads its own identity")
            };
            fs::write(
                stopped.join("command"),
                json!({"pid": me.pid, "start": format!("{}0", me.start)}).to_string(),
            )
            .unwrap();
            fs::write(stopped.join("execution"), "started\n").unwrap();
            fs::write(stopped.join("stop"), "stop-requested\n").unwrap();
            stopped
        }
        fn record_start(&self, run: &Path, line: &str) {
            let start = run.join("start");
            let text = fs::read_to_string(&start).unwrap();
            fs::write(start, format!("{text}{line}\n")).unwrap();
        }
        /// A fix receipt citing a passing run of HEAD's tree whose start
        /// names `head`.
        fn bound_pass(&self, round: &str, name: &str, head: &str) -> Output {
            let run = self.finished_run(name, "full");
            fs::write(
                run.join("start"),
                fs::read_to_string(run.join("start"))
                    .unwrap()
                    .replace(&format!("head={}", self.head()), &format!("head={head}")),
            )
            .unwrap();
            self.record_start(&run, &format!("tree={}", self.tree()));
            self.write(
                round,
                "fix",
                "pass",
                &[
                    "--validate-run-dir",
                    run.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            )
        }
        fn transcript(&self, round: &str, report: &str, channel: &str) -> PathBuf {
            let mut lines =
                vec![json!({"message":{"role":"user","content":format!("Round ID: {round}")}})];
            lines.push(match channel {
                "codex" => json!({"payload":{"type":"function_call","name":"send_input","arguments":json!({"message":report}).to_string()}}),
                "pi" => json!({"message":{"role":"assistant","content":[{"type":"text","text":report}]}}),
                _ => json!({"message":{"role":"assistant","content":[{"type":"tool_use","name":"SendMessage","input":{"message":report}},{"type":"text","text":"Reported."}]}}),
            });
            let path = self.root.join("transcript.jsonl");
            fs::write(
                &path,
                lines
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .unwrap();
            path
        }
    }

    struct Validation<'a>(&'a World, String);
    impl Drop for Validation<'_> {
        fn drop(&mut self) {
            let _ = self
                .0
                .command()
                .args([
                    "validate",
                    "stop",
                    "--item",
                    "issue-8",
                    "--run-dir",
                    &self.1,
                ])
                .output();
        }
    }

    fn result(out: &Output) -> Value {
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "{e}: {} {}",
                String::from_utf8_lossy(&out.stdout),
                stderr(out)
            )
        });
        assert!(v["ok"] == true, "{v} {}", stderr(out));
        v["result"].clone()
    }
    fn refused(out: &Output, key: &str) {
        let v: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", stderr(out)));
        assert_eq!(v["refusal"]["key"], key, "{v} {}", stderr(out));
        assert!(!out.status.success());
    }

    #[test]
    fn same_second_round_receipts_require_the_internal_token() {
        let w = World::new();
        w.stamp("r1");
        w.stamp("r2");
        for round in ["r1", "r2"] {
            File::open(w.round_path(round))
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(100))
                .unwrap();
        }
        for (want, internal) in [
            ("r2", "r1"),
            ("group-b", "group-a"),
            ("ci-fix", "review"),
            ("replacement", "late-old"),
        ] {
            w.stamp(want);
            w.plant_receipt(want, &w.failing_receipt(internal, "fix"));
            assert_eq!(w.check(want)["reason"], "invalid", "{want}/{internal}");
        }
        let mut other_issue = w.failing_receipt("r1", "fix");
        other_issue["issue"] = json!("issue-9");
        w.plant_receipt("r1", &other_issue);
        assert_eq!(w.check("r1")["reason"], "invalid");
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
        assert_eq!(w.check("r1")["reason"], "valid");
    }

    #[test]
    fn round_stamp_is_immutable_and_retries_keep_the_original_delegation() {
        let w = World::new();
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let a = w.stamp("r1");
        let path = PathBuf::from(a["path"].as_str().unwrap());
        let first = fs::read(&path).unwrap();
        let stamped: Value = serde_json::from_slice(&first).unwrap();
        assert_eq!(stamped["base_sha"], w.head());
        assert!(stamped["delegated_at"].as_u64().unwrap() >= before);
        assert_eq!(w.stamp("r1")["path"], a["path"]);
        assert_eq!(fs::read(&path).unwrap(), first);
        // A retry of the same content keeps the delegation already recorded.
        let mut earlier = stamped.clone();
        earlier["delegated_at"] = json!(5);
        fs::write(&path, earlier.to_string()).unwrap();
        w.stamp("r1");
        let kept: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(kept["delegated_at"], 5);
        std::os::unix::fs::symlink(w.root.join("absent"), w.round_path("link")).unwrap();
        refused(
            &w.call(
                &["round", "stamp"],
                "link",
                &["--item", "1", "x", "app CLI"],
            ),
            "record-symlink",
        );
        let items = w.root.join("items.json");
        fs::write(
            &items,
            json!([{"n":1,"text":"from file","reach":"app CLI","extra":true}]).to_string(),
        )
        .unwrap();
        let findings = w.root.join("findings.json");
        let occurrences = json!({"prior":"none","classes":["lint"]});
        fs::write(&findings, occurrences.to_string()).unwrap();
        let out = w.call(
            &["round", "stamp"],
            "file",
            &[
                "--items-file",
                items.to_str().unwrap(),
                "--finding-occurrences-file",
                findings.to_str().unwrap(),
            ],
        );
        let v: Value = serde_json::from_str(
            &fs::read_to_string(result(&out)["path"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            v["items"],
            json!([{"n":1,"text":"from file","reach":"app CLI"}])
        );
        assert_eq!(v["finding_occurrences"], occurrences);
        let bad_findings = w.root.join("bad-findings.json");
        fs::write(
            &bad_findings,
            json!({"prior":"many","classes":[]}).to_string(),
        )
        .unwrap();
        refused(
            &w.call(
                &["round", "stamp"],
                "r1",
                &["--item", "1", "another set", "app CLI"],
            ),
            "record-conflict",
        );
        for extra in [
            vec!["--item", "1", "x", "prrt_123"],
            vec!["--item", "1", "x", "the finding"],
            vec!["--item", "1", "x", "Copilot thread"],
            vec!["--item", "1", "x", " "],
            vec!["--item", "1", "x", "CLI", "--adds", "../outside"],
            vec!["--item", "1", "x", "CLI", "--adds", "tools/a tools/a"],
            vec!["--item", "1", "x", "CLI", "--adds", " "],
            vec!["--item", "1", "x", "CLI", "--item", "1", "y", "CLI"],
            vec![
                "--item",
                "1",
                "x",
                "CLI",
                "--items-file",
                items.to_str().unwrap(),
            ],
            vec![
                "--item",
                "1",
                "x",
                "CLI",
                "--finding-occurrences-file",
                bad_findings.to_str().unwrap(),
            ],
        ] {
            let out = w.call(&["round", "stamp"], "bad", &extra);
            assert!(!out.status.success(), "{extra:?}");
            assert!(!w.round_path("bad").exists());
        }
        let out = w.call(
            &["round", "cut"],
            "cut",
            &[
                "--item",
                "1",
                "x",
                "app CLI",
                "--adds",
                "tools/new",
                "--source",
                "review",
            ],
        );
        let path = result(&out)["path"].as_str().unwrap().to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v["cut"], true);
        assert_eq!(v["adds"], json!(["tools/new"]));
        assert_eq!(v["source"], "review");
    }

    #[test]
    fn receipt_schema_and_gate_order_refuse_the_first_invalid_evidence() {
        let w = World::new();
        w.stamp("r1");
        let receipt = w.failing_receipt("r1", "fix");
        for (key, value) in [
            ("kind", json!("unknown")),
            ("issue", json!([])),
            ("branch", json!(true)),
            ("round_id", json!(1)),
            ("schema_version", Value::Null),
            ("commit", json!("")),
            ("validate_mode", json!("class")),
            ("validate_time", json!({"seconds":1})),
            ("validate_note", json!(0)),
            ("baseline_lines", json!(1)),
        ] {
            let mut bad = receipt.clone();
            bad[key] = value;
            w.plant_receipt("r1", &bad);
            assert_eq!(w.check("r1")["reason"], "invalid", "{key}");
        }
        let second = json!({"started_at":"2026-01-01T00:00:00Z","ended_at":"2026-01-01T00:00:01Z","seconds":1});
        let mut five = second.clone();
        five["seconds"] = json!(5);
        for patch in [
            vec![
                ("validate", json!("pass")),
                ("validate_mode", json!("full")),
            ],
            vec![("validate_mode", json!("full")), ("validate_time", five)],
            vec![("validate_time", second.clone())],
            vec![
                ("validate", json!("no-verdict")),
                ("validate_mode", json!("full")),
                ("validate_time", second.clone()),
            ],
            vec![("kind", json!("implement")), ("baseline_lines", json!(0))],
            vec![("failing", json!([]))],
            vec![("failing", json!([" lint"]))],
            vec![
                ("validate", json!("pass")),
                ("validate_mode", json!("full")),
                ("validate_time", second.clone()),
                ("failing", json!(["lint"])),
            ],
        ] {
            let mut bad = receipt.clone();
            for (key, value) in &patch {
                bad[*key] = value.clone();
            }
            w.plant_receipt("r1", &bad);
            assert_eq!(w.check("r1")["reason"], "invalid", "{patch:?}");
        }
        let mut timeless = receipt.clone();
        timeless.as_object_mut().unwrap().remove("validate_time");
        w.plant_receipt("r1", &timeless);
        assert_eq!(w.check("r1")["reason"], "invalid");
        let mut named = receipt.clone();
        named["commit"] = json!("HEAD");
        w.plant_receipt("r1", &named);
        assert_eq!(w.check("r1")["reason"], "commit_unresolvable");
        // Read by its own path, the receipt's issue is its token and its
        // repository the worktree its tmp directory belongs to.
        let mut loose = receipt.clone();
        loose["issue"] = json!("a/b");
        let file = w.wt.join("tmp/loose.json");
        fs::write(&file, loose.to_string()).unwrap();
        let by_file = |path: &Path| {
            result(&w.run(&["dev-return", "check", "--file", path.to_str().unwrap()]))["reason"]
                .clone()
        };
        assert_eq!(by_file(&file), "invalid");
        fs::create_dir(w.wt.join("other")).unwrap();
        let outside = w.wt.join("other/receipt.json");
        fs::write(&outside, receipt.to_string()).unwrap();
        assert_eq!(by_file(&outside), "commit_unverifiable");
        // A run-less ci receipt keeps the mode its start's CI admission
        // recorded: under review-first, on a round stamped with no pull
        // request open, the check takes it rather than re-deriving CI from
        // the order. An order the check cannot read is then no refusal.
        let mut ci = receipt.clone();
        ci["validate"] = json!("pass");
        ci["validate_mode"] = json!("ci");
        ci["validate_time"] = second.clone();
        w.plant_receipt("r1", &ci);
        let pre_publication = w.check("r1");
        assert_eq!(pre_publication["verdict"], "accept", "{pre_publication}");
        let unread_order = result(
            &w.command()
                .env("ORCH_PR_ORDER", "bogus")
                .args(["dev-return", "check"])
                .args(w.identity("r1"))
                .arg("--expect-items-from-round")
                .output()
                .unwrap(),
        );
        assert_eq!(unread_order["verdict"], "accept", "{unread_order}");
        let parent = w.head();
        w.commit("later.txt");
        w.plant_receipt("r1", &{
            let mut v = ci.clone();
            v["commit"] = json!(parent);
            v
        });
        assert_eq!(w.check("r1")["reason"], "ci_head_mismatch");
        let mut bad = receipt.clone();
        bad["commit"] = json!("badbad");
        bad["items"] = json!([]);
        w.plant_receipt("r1", &bad);
        assert_eq!(w.check("r1")["reason"], "commit_unresolvable");
        bad["commit"] = json!(w.head());
        w.plant_receipt("r1", &bad);
        assert_eq!(w.check("r1")["reason"], "incomplete");
        w.commit("tools/new-helper");
        bad["commit"] = json!(w.head());
        w.plant_receipt("r1", &bad);
        assert_eq!(w.check("r1")["reason"], "unapproved_additions");
        let started = result(
            &w.command()
                .env(
                    "DEV_VALIDATE_RANGE_CMD",
                    "printf 'validate: lanes=range selection=all\\n'",
                )
                .args([
                    "validate", "start", "--item", "issue-8", "--round", "r1", "--base", "main",
                    "--mode", "range", "--poll", "1",
                ])
                .output()
                .unwrap(),
        );
        let mode_run = Validation(&w, started["run_dir"].as_str().unwrap().to_owned());
        let run_id = Path::new(&mode_run.1)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("dev-validate-")
            .unwrap();
        let keyed =
            w.wt.join(format!("tmp/dev-return-issue-8-r1-{run_id}.json"));
        bad["validate_mode"] = json!("full");
        bad["validate_time"] = json!({"started_at":"2026-01-01T00:00:00Z","ended_at":"2026-01-01T00:00:00Z","seconds":0});
        fs::write(keyed, bad.to_string()).unwrap();
        assert_eq!(w.check("r1")["reason"], "mode_mismatch");
    }

    #[test]
    fn receipt_items_are_the_exact_delegated_set() {
        let w = World::new();
        w.stamp("r1");
        let good = w.failing_receipt("r1", "fix");
        for items in [
            json!([]),
            json!([{"n":2,"decision":"Applied","reasoning":"x"}]),
            json!([{"n":1,"decision":"Applied","reasoning":"x"},{"n":1,"decision":"Skipped","reasoning":"x"}]),
            json!([{"n":1,"decision":"Done","reasoning":"x"}]),
            json!([{"n":1,"decision":"Applied","reasoning":""}]),
            json!([{"n":1,"decision":"Applied","reasoning":"x"},{"n":2,"decision":"Applied","reasoning":"x"}]),
        ] {
            let mut bad = good.clone();
            bad["items"] = items;
            w.plant_receipt("r1", &bad);
            assert_eq!(w.check("r1")["reason"], "incomplete");
        }
        let mut bundle = good.clone();
        bundle["kind"] = json!("implement");
        bundle["baseline_lines"] = json!(1);
        bundle["bundled"] = json!(true);
        bundle["items"] = json!([]);
        w.plant_receipt("bundle", &bundle);
        assert_eq!(
            result(&w.run(&[
                "dev-return",
                "check",
                "--file",
                w.receipt_path("bundle").to_str().unwrap()
            ]))["reason"],
            "incomplete"
        );
        // A count passed as the item numbers reads as incomplete with a hint.
        let mut counted = good.clone();
        counted["items"] = json!(
            [1, 2, 3]
                .iter()
                .map(|n| json!({"n":n,"decision":"Applied","reasoning":"x"}))
                .collect::<Vec<_>>()
        );
        let counted_path = w.wt.join("tmp/counted.json");
        fs::write(&counted_path, counted.to_string()).unwrap();
        for (expect, hinted) in [("3", true), ("1,2,3", false)] {
            let answer = result(&w.run(&[
                "dev-return",
                "check",
                "--file",
                counted_path.to_str().unwrap(),
                "--expect-items",
                expect,
            ]));
            assert_eq!(answer["hint"].is_string(), hinted, "{answer}");
        }
        w.plant_receipt("r1", &good);
        assert_eq!(w.check("r1")["verdict"], "retry");
        let orphan = git(&w.wt, &["commit-tree", &w.tree(), "-m", "orphan"]);
        let mut value = good.clone();
        value["commit"] = json!(orphan);
        w.plant_receipt("r1", &value);
        assert_eq!(w.check("r1")["warning"], "commit_unreachable");
        w.plant_receipt("r1", &good);
        let nested = w.wt.join("nested/tmp");
        fs::create_dir_all(&nested).unwrap();
        let path = nested.join("receipt.json");
        fs::write(&path, good.to_string()).unwrap();
        assert_eq!(
            result(&w.run(&["dev-return", "check", "--file", path.to_str().unwrap()]))["reason"],
            "commit_unverifiable"
        );
        let out = w.call(&["dev-return", "check"], "r1", &[]);
        refused(&out, "expected-round-required");
    }

    #[test]
    fn receipt_writer_preserves_sources_timing_summary_and_failure_identity() {
        let w = World::new();
        w.stamp("r1");
        let run = w.finished_run("one", "full");
        let dir = run.to_str().unwrap();
        let out = w.write(
            "r1",
            "fix",
            "pass",
            &[
                "--validate-run-dir",
                dir,
                "--item",
                "1",
                "Applied",
                "parser fixed",
                "--summary",
                "done",
                "--qa-label",
                "needs-test",
                "--no-summary",
            ],
        );
        let path = result(&out)["path"].as_str().unwrap().to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["validate_time"]["seconds"], 1);
        assert_eq!(v["summary"], "done");
        assert_eq!(v["summary_posted"], false);
        assert_eq!(v["qa_labels"], json!(["needs-test"]));
        assert_eq!(v["validate_lanes"], "unit");
        assert_eq!(v["validate_selection"], "battery");
        assert_eq!(w.check("r1")["verdict"], "accept");
        // The same receipt by its path relative to the working directory
        // answers as by its absolute path.
        let relative = Path::new(&path).strip_prefix(&w.wt).unwrap();
        for file in [Path::new(&path), relative] {
            let answer = result(&w.run(&["dev-return", "check", "--file", file.to_str().unwrap()]));
            assert_eq!(answer["verdict"], "accept", "{}: {answer}", file.display());
        }
        refused(
            &w.write(
                "r1",
                "fix",
                "no-verdict",
                &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
            ),
            "required",
        );
        // No receipt can carry a stopped run's no verdict with no timing.
        let stopped = w.stopped_run("stopped");
        refused(
            &w.write(
                "r1",
                "fix",
                "no-verdict",
                &[
                    "--validate-run-dir",
                    stopped.to_str().unwrap(),
                    "--validate-note",
                    "stopped",
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            ),
            "timing-unreadable",
        );
        fs::write(run.join("exit"), "guard-exit=1 at=2026-01-01T00:00:01Z\n").unwrap();
        refused(
            &w.write(
                "r1",
                "fix",
                "pass",
                &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
            ),
            "validate-disagrees",
        );
        result(&w.write(
            "r1",
            "fix",
            "FAILING: lint",
            &[
                "--validate-run-dir",
                dir,
                "--item",
                "1",
                "Blocked",
                "lint failed",
            ],
        ));
        fs::write(run.join("exit"), "guard-exit=0 at=2026-01-01T00:00:01Z\n").unwrap();
        refused(
            &w.write(
                "r1",
                "fix",
                "pass",
                &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
            ),
            "receipt-exists",
        );
        let scratch: Vec<_> = fs::read_dir(w.wt.join("tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(scratch.is_empty(), "{scratch:?}");
        assert_eq!(w.check("r1")["verdict"], "retry");
        let second = w.finished_run("two", "full");
        result(&w.write(
            "r1",
            "fix",
            "FAILING: lint",
            &[
                "--validate-run-dir",
                second.to_str().unwrap(),
                "--item",
                "1",
                "Blocked",
                "lint failed",
            ],
        ));
        refused(
            &w.call(
                &["dev-return", "check"],
                "r1",
                &["--expect-items-from-round"],
            ),
            "receipt-ambiguous",
        );
        // A ci run's pending pass records the full commit its pending
        // contents were compared with, which the checker holds to HEAD.
        result(&w.call(
            &["round", "stamp"],
            "ci",
            &["--item", "1", "repair parser", "app CLI"],
        ));
        let ci = w.finished_run("ci", "full");
        fs::write(
            ci.join("start"),
            fs::read_to_string(ci.join("start"))
                .unwrap()
                .replace("validate-mode=full", "validate-mode=ci"),
        )
        .unwrap();
        w.record_start(&ci, &format!("tree={}", w.tree()));
        let head = w.head();
        let ci_args = |commit: &str, validate: &str| {
            w.call(
                &["dev-return", "write"],
                "ci",
                &[
                    "--kind",
                    "fix",
                    "--branch",
                    "work",
                    "--commit",
                    commit,
                    "--validate",
                    validate,
                    "--validate-run-dir",
                    ci.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            )
        };
        let path = result(&ci_args(&head[..7], "pass"))["path"]
            .as_str()
            .unwrap()
            .to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["commit"], head);
        assert_eq!(v["validate_mode"], "ci");
        assert_eq!(w.check("ci")["verdict"], "accept");
        fs::remove_file(&path).unwrap();
        // A failing ci receipt named by a short commit is checked at the
        // HEAD it names, never refused as another HEAD.
        let path = result(&ci_args(&head[..7], "FAILING: lint"))["path"]
            .as_str()
            .unwrap()
            .to_owned();
        let failing = w.check("ci");
        assert_eq!(
            (failing["verdict"].clone(), failing["reason"].clone()),
            (json!("retry"), json!("valid")),
            "{failing}"
        );
        fs::remove_file(&path).unwrap();
        w.commit("more.txt");
        refused(&ci_args(&w.head(), "pass"), "ci-contents-mismatch");
        // The record keeps every field the evidence and the arguments name.
        let shot = w.root.join("shot.png");
        fs::write(&shot, "png").unwrap();
        let classed = w.finished_run("class", "full");
        w.record_start(&classed, &format!("class-base={head}"));
        let answer = result(&w.write(
            "bundle",
            "implement",
            "FAILING: lint",
            &[
                "--validate-run-dir",
                classed.to_str().unwrap(),
                "--screenshot",
                shot.to_str().unwrap(),
                "--validate-note",
                "a caveat",
                "--bundled",
                "--item",
                "1",
                "Applied",
                "x",
            ],
        ));
        let v: Value =
            serde_json::from_str(&fs::read_to_string(answer["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(v["screenshots"], json!([shot.canonicalize().unwrap()]));
        assert_eq!(v["validate_note"], "a caveat");
        assert_eq!(v["bundled"], true);
        assert_eq!(v["validate_class_base"], head);
        let span = w.finished_run("span", "full");
        fs::write(
            span.join("timing"),
            "started-at=2026-01-01T00:00:00Z\nended-at=2026-01-01T00:00:01Z\nseconds=5\n",
        )
        .unwrap();
        refused(
            &w.write(
                "span",
                "implement",
                "FAILING: lint",
                &["--validate-run-dir", span.to_str().unwrap()],
            ),
            "timing-unreadable",
        );
        // An unfinished run has no wall time yet.
        let open = w.finished_run("open", "full");
        fs::remove_file(open.join("exit")).unwrap();
        fs::remove_file(open.join("timing")).unwrap();
        let answer = result(&w.write(
            "open",
            "implement",
            "FAILING: lost",
            &["--validate-run-dir", open.to_str().unwrap()],
        ));
        let v: Value =
            serde_json::from_str(&fs::read_to_string(answer["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(v["validate_mode"], "full");
        assert!(v["validate_time"].is_null());
        // The round's receipt is the one keyed by its newest admitted run.
        let mut doc = w.doc();
        for (start, name) in [(10, "older"), (20, "newer")] {
            doc["stages"].as_array_mut().unwrap().push(json!({"kind":"validate","round_id":"pick","start":start,"end":start,"outcome":"pass","run_dir":w.wt.join(format!("tmp/dev-validate-{name}"))}));
        }
        fs::write(w.item(), doc.to_string()).unwrap();
        w.stamp("pick");
        let mut stale = w.failing_receipt("pick", "fix");
        stale["kind"] = json!("unknown");
        fs::write(
            w.wt.join("tmp/dev-return-issue-8-pick-older.json"),
            stale.to_string(),
        )
        .unwrap();
        fs::write(
            w.wt.join("tmp/dev-return-issue-8-pick-newer.json"),
            w.failing_receipt("pick", "fix").to_string(),
        )
        .unwrap();
        assert_eq!(w.check("pick")["reason"], "valid");
    }

    #[test]
    fn foreground_records_need_complete_timing_and_a_clean_recorded_tree() {
        let w = World::new();
        w.stamp("r1");
        let file = w.root.join("foreground");
        let record = format!(
            "validate-mode=full\nhead={}\nstarted-at=2026-01-01T00:00:00Z\nended-at=2026-01-01T00:00:01Z\nexit=0\nselection=unreported\n",
            w.head()
        );
        fs::write(&file, &record).unwrap();
        result(&w.write(
            "r1",
            "fix",
            "pass",
            &[
                "--validate-record",
                file.to_str().unwrap(),
                "--item",
                "1",
                "Applied",
                "x",
            ],
        ));
        assert_eq!(w.check("r1")["verdict"], "accept");
        let foreground = |validate: &str, extra: &[&str]| {
            let mut args = vec!["--validate-record", file.to_str().unwrap()];
            args.extend_from_slice(extra);
            args.extend_from_slice(&["--item", "1", "Applied", "x"]);
            w.write("r1", "fix", validate, &args)
        };
        let subset = record.replace("selection=unreported", "selection=subset\nlanes=lint");
        for (record, key) in [
            (
                record.replace(
                    "ended-at=2026-01-01T00:00:01Z",
                    "ended-at=2025-01-01T00:00:00Z",
                ),
                "validate-record-time",
            ),
            (record.clone() + "exit=0\n", "validate-record-line"),
            (record.clone() + "unknown=value\n", "validate-record-line"),
            (record.replace("head=", "missing="), "validate-record-line"),
            (
                record.replace("selection=unreported\n", ""),
                "validate-record-missing",
            ),
            (
                record.replace("validate-mode=full", "validate-mode=ci"),
                "validate-record-value",
            ),
            (
                record.replace(&format!("head={}", w.head()), "head=abc"),
                "validate-record-value",
            ),
            (
                record.replace("selection=unreported", "selection=everything"),
                "validate-record-value",
            ),
            (
                record.replace("selection=unreported", "selection=all"),
                "validate-record-lanes",
            ),
            (record.clone() + "lanes=lint\n", "validate-record-lanes"),
            (
                subset.replace("lanes=lint", "lanes=lint,"),
                "validate-record-lanes",
            ),
            (
                record.replace("2026-01-01T00:00:00Z", "2026-13-01T00:00:00Z"),
                "validate-record-value",
            ),
            (
                record.replace("exit=0", "exit=1000"),
                "validate-record-value",
            ),
            (record.replace("exit=0", "exit=x"), "validate-record-value"),
            (record.clone() + "verdict=pass\n", "validate-record-value"),
        ] {
            fs::write(&file, &record).unwrap();
            refused(&foreground("pass", &[]), key);
        }
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        refused(&foreground("pass", &[]), "validate-record-unreadable");
        fs::remove_dir(&file).unwrap();
        // The exit and the bounded-run marker are the run's verdict.
        fs::write(&file, record.replace("exit=0", "exit=1")).unwrap();
        refused(&foreground("pass", &[]), "validate-disagrees");
        fs::write(&file, record.clone() + "verdict=no-verdict\n").unwrap();
        refused(&foreground("pass", &[]), "validate-disagrees");
        fs::remove_file(w.receipt_path("r1")).unwrap();
        result(&foreground("no-verdict", &["--validate-note", "bounded"]));
        fs::remove_file(w.receipt_path("r1")).unwrap();
        fs::write(&file, &subset).unwrap();
        let path = result(&foreground("pass", &[]))["path"]
            .as_str()
            .unwrap()
            .to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["validate_lanes"], "lint");
        fs::remove_file(&path).unwrap();
        // A project that declares a finding prefix proves a foreground run as
        // run under it; a failure binds by its tree before any proof.
        fs::write(&file, &record).unwrap();
        let prefixed = |validate: &str| {
            let head = w.head();
            w.command()
                .env("DEV_VALIDATE_FINDING_PREFIX", "finding:")
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args(["--kind", "fix", "--branch", "work", "--commit", &head])
                .args(["--validate", validate, "--validate-record"])
                .arg(&file)
                .args(["--item", "1", "Applied", "x"])
                .output()
                .unwrap()
        };
        result(&prefixed("pass"));
        fs::remove_file(w.receipt_path("r1")).unwrap();
        fs::write(
            &file,
            record.replace("validate-mode=full", "validate-mode=range"),
        )
        .unwrap();
        result(&prefixed("FAILING: lint"));
        fs::remove_file(w.receipt_path("r1")).unwrap();
        // With no declared command a foreground row proves nothing.
        fs::write(&file, &record).unwrap();
        let head = w.head();
        refused(
            &w.command()
                .env_remove("DEV_VALIDATE_CMD")
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args(["--kind", "fix", "--branch", "work", "--commit", &head])
                .args(["--validate", "pass", "--validate-record"])
                .arg(&file)
                .args(["--item", "1", "Applied", "x"])
                .output()
                .unwrap(),
            "run-off-round",
        );
        // A record without a snapshot proves its own HEAD only: an empty
        // commit keeps the tree and still leaves the record behind.
        git(&w.wt, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        refused(&foreground("pass", &[]), "run-off-round");
        fs::write(&file, record.replace(&head, &w.head())).unwrap();
        // An untracked file git would track leaves the tree unknown; an
        // ignored one is no part of it.
        fs::write(w.wt.join("tmp/ignored.txt"), "x").unwrap();
        result(&foreground("pass", &[]));
        fs::remove_file(w.receipt_path("r1")).unwrap();
        fs::write(w.wt.join("untracked.txt"), "x").unwrap();
        refused(&foreground("pass", &[]), "run-off-round");
        fs::remove_file(w.wt.join("untracked.txt")).unwrap();
        let record = record.replace(&head, &w.head());
        fs::write(&file, record).unwrap();
        fs::write(w.wt.join("app.txt"), "dirty\n").unwrap();
        refused(
            &w.write(
                "r1",
                "fix",
                "pass",
                &[
                    "--validate-record",
                    file.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            ),
            "run-off-round",
        );
        // A fix round's two orders: a record written before the round's
        // commit names that commit's parent and proves no tree of the
        // receipt's; the workflow commits first and records that HEAD.
        let w = World::new();
        w.stamp("r1");
        let at = |head: &str| {
            format!(
                "validate-mode=full\nhead={head}\nstarted-at=2026-01-01T00:00:00Z\nended-at=2026-01-01T00:00:01Z\nexit=0\nselection=unreported\n"
            )
        };
        let receipt = |w: &World| {
            w.write(
                "r1",
                "fix",
                "pass",
                &[
                    "--validate-record",
                    file.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            )
        };
        fs::write(&file, at(&w.head())).unwrap();
        w.commit("app.txt");
        refused(&receipt(&w), "run-off-round");
        fs::write(&file, at(&w.head())).unwrap();
        result(&receipt(&w));
        fs::remove_file(w.receipt_path("r1")).unwrap();
        // The clean check reads the user's own excludes file, as the
        // validation snapshot does: a file only that file ignores is no
        // part of the tree.
        let home = w.root.join("home");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("excludes"), ".idea/\n").unwrap();
        fs::write(
            home.join(".gitconfig"),
            format!(
                "[core]\n\texcludesFile = {}\n",
                home.join("excludes").display()
            ),
        )
        .unwrap();
        fs::create_dir(w.wt.join(".idea")).unwrap();
        fs::write(w.wt.join(".idea/workspace.xml"), "x").unwrap();
        let head = w.head();
        let excluded = |home: &Path| {
            w.command()
                .env("HOME", home)
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args(["--kind", "fix", "--branch", "work", "--commit", &head])
                .args(["--validate", "pass", "--validate-record"])
                .arg(&file)
                .args(["--item", "1", "Applied", "x"])
                .output()
                .unwrap()
        };
        refused(&excluded(&w.root), "run-off-round");
        result(&excluded(&home));
    }

    #[test]
    fn a_stopped_run_reads_no_verdict_never_a_failure_or_a_pass() {
        let w = World::new();
        w.stamp("r1");
        let run = w.finished_run("stopped", "full");
        fs::write(run.join("exit"), "guard-exit=143 at=2026-01-01T00:00:01Z\n").unwrap();
        fs::write(run.join("stop"), "stop-requested\n").unwrap();
        let dir = run.to_str().unwrap();
        let out = w.write(
            "r1",
            "fix",
            "pass",
            &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
        );
        refused(&out, "validate-disagrees");
        assert!(stderr(&out).contains("run=no-verdict"), "{}", stderr(&out));
        let out = w.write(
            "r1",
            "fix",
            "no-verdict",
            &[
                "--validate-run-dir",
                dir,
                "--validate-note",
                "stopped by its owner",
                "--item",
                "1",
                "Applied",
                "x",
            ],
        );
        let path = result(&out)["path"].as_str().unwrap().to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v["validate"], "no-verdict");
        assert_eq!(v["validate_mode"], "full");
    }

    #[test]
    fn an_unreadable_run_record_refuses_the_receipt_with_the_readers_own_diagnostic() {
        let w = World::new();
        w.stamp("r1");
        let bad = w.finished_run("bad", "class");
        let empty = w.wt.join("tmp/dev-validate-empty");
        fs::create_dir(&empty).unwrap();
        for (dir, cause) in [
            (bad, "cause=invalid-mode cause=class".to_owned()),
            (
                empty.clone(),
                format!("cause=record cause={}/start: ", empty.display()),
            ),
        ] {
            let head = w.head();
            let out = w
                .command()
                .args(["dev-return", "--text", "write"])
                .args(w.identity("r1"))
                .args([
                    "--kind",
                    "implement",
                    "--branch",
                    "work",
                    "--commit",
                    &head,
                    "--validate",
                    "pass",
                    "--validate-run-dir",
                ])
                .arg(&dir)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
            assert!(out.stdout.is_empty());
            let want = format!(
                "dev-return: run-record-unreadable path={} {cause}",
                dir.display()
            );
            assert!(stderr(&out).starts_with(&want), "{}", stderr(&out));
            let name = dir.file_name().unwrap().to_str().unwrap();
            let key = name.strip_prefix("dev-validate-").unwrap();
            assert!(
                !w.wt
                    .join(format!("tmp/dev-return-issue-8-r1-{key}.json"))
                    .exists()
            );
        }
    }

    #[test]
    fn the_writers_own_refusals_exit_two_name_their_guard_and_write_nothing() {
        let w = World::new();
        w.stamp("r1");
        let run = w.finished_run("one", "full");
        let dir = run.to_str().unwrap();
        let shots = w.root.join("shots");
        fs::create_dir(&shots).unwrap();
        let shots = shots.to_str().unwrap();
        let gone = w.root.join("gone");
        let gone = gone.to_str().unwrap();
        let locked = w.root.join("locked.png");
        fs::write(&locked, "png").unwrap();
        fs::set_permissions(
            &locked,
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
        )
        .unwrap();
        let locked = locked.to_str().unwrap();
        let wt = w.wt.to_str().unwrap();
        let head = w.head();
        let receipts = || {
            fs::read_dir(w.wt.join("tmp"))
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("dev-return-")
                })
                .count()
        };
        let before = receipts();
        let pass = ["--validate", "pass", "--validate-run-dir", dir];
        for (identity, rest, key) in [
            (
                ["issue-8", "r1", wt],
                vec!["--kind", "implement", "--validate", "pass"],
                "required",
            ),
            (
                ["issue-8", "r1", wt],
                vec![
                    "--kind",
                    "implement",
                    "--validate",
                    "no-verdict",
                    "--validate-run-dir",
                    dir,
                ],
                "required",
            ),
            (
                ["issue-8", "r1", wt],
                vec!["--kind", "implement", "--validate", "weird"],
                "invalid-validate",
            ),
            (
                ["issue-8", "r1", wt],
                vec![
                    "--kind",
                    "implement",
                    "--validate",
                    "pass_with_notes",
                    "--validate-note",
                    "x",
                ],
                "invalid-validate",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--summary", " "][..], &pass].concat(),
                "empty-text",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--validate-note", " "][..], &pass].concat(),
                "empty-text",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--summary-file", gone][..], &pass].concat(),
                "missing-file",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--screenshot", shots][..], &pass].concat(),
                "screenshot-unreadable",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--screenshot", gone][..], &pass].concat(),
                "screenshot-unreadable",
            ),
            (
                ["issue-8", "r1", wt],
                [&["--kind", "implement", "--screenshot", locked][..], &pass].concat(),
                "screenshot-unreadable",
            ),
            (
                ["issue-8", "r1", wt],
                vec![
                    "--kind",
                    "fix",
                    "--validate",
                    "FAILING: lint",
                    "--item",
                    "x",
                    "Applied",
                    "y",
                ],
                "missing-items",
            ),
            (
                ["issue-8", "r1", wt],
                [
                    &["--kind", "implement", "--near-ceiling-base", ""][..],
                    &pass,
                ]
                .concat(),
                "required",
            ),
            (
                ["issue-8", "r1", wt],
                vec!["--kind", "fix", "--validate", "FAILING: lint"],
                "missing-items",
            ),
            (
                ["issue-8", "r1", wt],
                vec![
                    "--kind",
                    "implement",
                    "--bundled",
                    "--validate",
                    "FAILING: lint",
                ],
                "missing-items",
            ),
            (
                ["issue-8", "r1", wt],
                vec![
                    "--kind",
                    "fix",
                    "--validate",
                    "FAILING: lint",
                    "--item",
                    "1",
                    "Fixed",
                    "x",
                ],
                "missing-items",
            ),
            (
                ["a/b", "r1", wt],
                vec!["--kind", "implement", "--validate", "FAILING: lint"],
                "invalid-id",
            ),
            (
                ["issue-8", "..", wt],
                vec!["--kind", "implement", "--validate", "FAILING: lint"],
                "invalid-id",
            ),
            (
                ["issue-8", "r1", gone],
                vec!["--kind", "implement", "--validate", "FAILING: lint"],
                "not-directory",
            ),
        ] {
            let out = w
                .command()
                .args(["dev-return", "--text", "write", "--issue", identity[0]])
                .args(["--round-id", identity[1], "--worktree", identity[2]])
                .args(["--branch", "work", "--commit", &head])
                .args(&rest)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{rest:?} {}", stderr(&out));
            assert!(
                stderr(&out).starts_with(&format!("dev-return: {key} ")),
                "{rest:?} {}",
                stderr(&out)
            );
            assert!(out.stdout.is_empty());
            assert_eq!(receipts(), before, "{rest:?}");
        }
        for (branch, commit, key) in [
            ("work", "", "required"),
            (" ", head.as_str(), "required"),
            ("work", "deadbeef", "commit-unresolvable"),
        ] {
            let out = w
                .command()
                .args(["dev-return", "--text", "write"])
                .args(w.identity("r1"))
                .args([
                    "--kind",
                    "implement",
                    "--branch",
                    branch,
                    "--commit",
                    commit,
                ])
                .args(["--validate", "FAILING: lint"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
            assert!(
                stderr(&out).starts_with(&format!("dev-return: {key} ")),
                "{}",
                stderr(&out)
            );
            assert_eq!(receipts(), before);
        }
        // A kind outside the two is refused at the arguments, before any answer.
        let out = w
            .command()
            .args(["dev-return", "write"])
            .args(w.identity("r1"))
            .args(["--kind", "review", "--branch", "work", "--commit", &head])
            .args(["--validate", "FAILING: lint"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert!(out.stdout.is_empty());
        assert_eq!(receipts(), before);
    }

    #[test]
    fn the_stamp_and_checker_refusals_name_their_guard_and_write_nothing() {
        let w = World::new();
        let wt = w.wt.to_str().unwrap();
        let gone = w.root.join("gone");
        let gone = gone.to_str().unwrap();
        let headless = w.root.join("headless");
        fs::create_dir(&headless).unwrap();
        git(&headless, &["init", "-q"]);
        let headless = headless.to_str().unwrap();
        let item = ["--item", "1", "repair parser", "app CLI"];
        let object = w.root.join("object.json");
        fs::write(&object, "{}").unwrap();
        let object = object.to_str().unwrap();
        for (identity, rest, key) in [
            (["", "r1", wt], item.to_vec(), "invalid-id"),
            (
                ["issue-8", "r1", wt],
                vec!["--items-file", gone],
                "invalid-json",
            ),
            (
                ["issue-8", "r1", wt],
                vec!["--items-file", object],
                "invalid-items",
            ),
            (["a/b", "r1", wt], item.to_vec(), "invalid-id"),
            (["issue-8", "..", wt], item.to_vec(), "invalid-id"),
            (
                ["issue-8", "r1", wt],
                [&item[..], &["--source", "pr/comments"]].concat(),
                "invalid-id",
            ),
            (["issue-8", "r1", gone], item.to_vec(), "not-directory"),
            (["issue-8", "r1", headless], item.to_vec(), "git-failed"),
            (["issue-8", "r1", wt], vec![], "invalid-items"),
            (
                ["issue-8", "r1", wt],
                vec!["--item", "x", "t", "app CLI"],
                "invalid-items",
            ),
            (
                ["issue-8", "r1", wt],
                vec!["--item", "01", "t", "app CLI"],
                "invalid-items",
            ),
            (
                ["issue-8", "r1", wt],
                vec!["--item", "1", " ", "app CLI"],
                "invalid-items",
            ),
            (
                ["issue-8", "r1", wt],
                [&item[..], &["--item", "1", "again", "app CLI"]].concat(),
                "invalid-items",
            ),
        ] {
            let out = w
                .command()
                .args(["round", "--text", "stamp", "--issue", identity[0]])
                .args(["--round-id", identity[1], "--worktree", identity[2]])
                .args(&rest)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{rest:?} {}", stderr(&out));
            assert!(
                stderr(&out).starts_with(&format!("round: {key} ")),
                "{rest:?} {}",
                stderr(&out)
            );
            assert!(
                fs::read_dir(w.wt.join("tmp")).unwrap().next().is_none(),
                "{rest:?}"
            );
        }
        let receipt = w.root.join("receipt.json");
        fs::write(&receipt, w.failing_receipt("r1", "fix").to_string()).unwrap();
        let receipt = receipt.to_str().unwrap();
        for (args, key) in [
            (
                vec!["--worktree", wt, "--issue", "a/b", "--round-id", "r1"],
                "invalid-id",
            ),
            (
                vec!["--worktree", wt, "--issue", "issue-8", "--round-id", ".."],
                "invalid-id",
            ),
            (
                vec!["--worktree", gone, "--issue", "issue-8", "--round-id", "r1"],
                "not-directory",
            ),
            (
                vec!["--file", receipt, "--expect-items", "1,x"],
                "invalid-item-numbers",
            ),
            (
                vec![
                    "--worktree",
                    wt,
                    "--issue",
                    "issue-8",
                    "--round-id",
                    "r1",
                    "--expect-items",
                    "1",
                ],
                "file-mode-required",
            ),
        ] {
            let out = w
                .command()
                .args(["dev-return", "--text", "check"])
                .args(&args)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{args:?} {}", stderr(&out));
            assert!(
                stderr(&out).starts_with(&format!("dev-return: {key} ")),
                "{args:?} {}",
                stderr(&out)
            );
        }
        // Arguments outside a verb's grammar are refused before any answer.
        for args in [
            vec!["dev-return", "check", "--file", receipt, "--interval", "0"],
            vec![
                "dev-return",
                "check",
                "--file",
                receipt,
                "--expect-items-from-round",
            ],
        ] {
            let out = w.run(&args);
            assert_eq!(out.status.code(), Some(2), "{args:?} {}", stderr(&out));
            assert!(out.stdout.is_empty(), "{args:?}");
        }
    }

    #[test]
    fn a_docs_only_pass_proves_its_snapshot_for_a_fix_whether_recorded_or_read_from_its_run() {
        // The round's base is the branch's head at delegation, never the
        // base the docs run classified against: a fix round adds the note,
        // adds nothing, or merges a moved main into the docs-only branch.
        for shape in ["adds-note", "unmoved", "merges-main"] {
            let w = World::new();
            git(&w.wt, &["update-ref", "refs/remotes/origin/main", "main"]);
            if shape != "adds-note" {
                w.commit("note.md");
            }
            w.stamp("r1");
            match shape {
                "adds-note" => w.commit("note.md"),
                "unmoved" => {}
                _ => {
                    git(&w.wt, &["switch", "-q", "main"]);
                    w.commit("app.txt");
                    git(&w.wt, &["update-ref", "refs/remotes/origin/main", "main"]);
                    git(&w.wt, &["switch", "-q", "work"]);
                    git(&w.wt, &["merge", "-q", "--no-edit", "main"]);
                }
            }
            fix_round_docs_pass(&w, shape);
        }
    }

    fn fix_round_docs_pass(w: &World, shape: &str) {
        let text_cmd = "printf 'validate: lanes=text selection=subset\\n'";
        let started = result(
            &w.command()
                .env("DEV_VALIDATE_TEXT_CMD", text_cmd)
                .args([
                    "validate",
                    "start",
                    "--item",
                    "issue-8",
                    "--round",
                    "r1",
                    "--base",
                    "main",
                    "--poll",
                    "1",
                    "--foreground",
                ])
                .output()
                .unwrap(),
        );
        assert_eq!(started["mode"], "docs", "{shape}: {started}");
        let dir = started["run_dir"].as_str().unwrap().to_owned();
        let write = || {
            let head = w.head();
            w.command()
                .env("DEV_VALIDATE_TEXT_CMD", text_cmd)
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args([
                    "--kind",
                    "fix",
                    "--branch",
                    "work",
                    "--commit",
                    &head,
                    "--validate",
                    "pass",
                    "--validate-run-dir",
                    &dir,
                    "--item",
                    "1",
                    "Applied",
                    "the note reads right",
                ])
                .output()
                .unwrap()
        };
        let path = result(&write())["path"].as_str().unwrap().to_owned();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["validate_mode"], "docs", "{shape}");
        assert_eq!(w.check("r1")["verdict"], "accept", "{shape}");
        // The same run with no stage recording it: its run file is the proof.
        let mut doc = w.doc();
        doc["stages"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["run_dir"] != dir.as_str());
        fs::write(w.item(), doc.to_string()).unwrap();
        fs::remove_file(&path).unwrap();
        result(&write());
        assert_eq!(w.check("r1")["verdict"], "accept", "{shape}");
    }

    #[test]
    fn additions_use_the_committed_consumer_base_policy() {
        let w = World::new();
        w.with_origin();
        let settings = "kendex.settings.toml";
        let path = "src/product.rs";
        git(&w.wt, &["switch", "-q", "main"]);
        fs::write(
            w.wt.join(settings),
            "[env]\nHARNESS_CI_STANDARD_PATHS = 'src/free.rs'\n",
        )
        .unwrap();
        fs::create_dir(w.wt.join(".kendex")).unwrap();
        fs::write(
            w.wt.join(".kendex/settings.toml"),
            "[env]\nHARNESS_CI_STANDARD_PATHS = 'src/@(product|server).rs'\n",
        )
        .unwrap();
        git(&w.wt, &["add", settings, ".kendex/settings.toml"]);
        git(&w.wt, &["commit", "-qm", "protect the consumer's source"]);
        git(&w.wt, &["push", "-q", "origin", "main"]);
        git(&w.wt, &["switch", "-q", "work"]);

        w.stamp("r1");
        result(&w.call(
            &["round", "stamp"],
            "approved",
            &["--item", "1", "repair", "app CLI", "--adds", path],
        ));
        fs::write(
            w.wt.join(settings),
            "[env]\nHARNESS_CI_STANDARD_PATHS = ''\n",
        )
        .unwrap();
        git(&w.wt, &["add", settings]);
        git(&w.wt, &["commit", "-qm", "clear the judged declaration"]);
        w.commit(path);
        w.commit("src/free.rs");

        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
        let out = w
            .command()
            .env("HARNESS_CI_STANDARD_PATHS", "src/free.rs")
            .args(["dev-return", "check", "--expect-items-from-round"])
            .args(w.identity("r1"))
            .output()
            .unwrap();
        let answer = result(&out);
        assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
        assert_eq!(answer["files"], json!([path]));

        w.plant_receipt("approved", &w.failing_receipt("approved", "fix"));
        assert_eq!(w.check("approved")["reason"], "valid");
        w.commit("tools/check");
        w.plant_receipt("approved", &w.failing_receipt("approved", "fix"));
        let answer = w.check("approved");
        assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
        assert_eq!(answer["files"], json!(["tools/check"]));
    }

    #[test]
    fn unreadable_policy_keeps_the_receipt_comparison_on_the_same_round() {
        let w = World::new();
        w.with_origin();
        w.stamp("r1");
        w.commit("src/product.rs");
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));

        let settings = "kendex.settings.toml";
        let set_base_policy = |policy| {
            git(&w.wt, &["switch", "-q", "main"]);
            fs::write(w.wt.join(settings), policy).unwrap();
            git(&w.wt, &["add", settings]);
            git(&w.wt, &["commit", "-qm", "set base policy"]);
            git(&w.wt, &["push", "-q", "origin", "main"]);
            git(&w.wt, &["switch", "-q", "work"]);
        };
        set_base_policy("[env\nHARNESS_CI_STANDARD_PATHS = 'src/*'\n");
        let bad_base = git(&w.wt, &["rev-parse", "origin/main"]);
        let original_round = fs::read(w.round_path("r1")).unwrap();
        let path = w.receipt_path("r1");
        for (base, detail) in [
            ("main", bad_base.as_str()),
            ("missing-base", "missing-base"),
        ] {
            let out = w
                .command()
                .env("WORKTREE_DEFAULT_BRANCH", base)
                .args(["dev-return", "--text", "check", "--expect-items-from-round"])
                .args(w.identity("r1"))
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
            let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(answer["reason"], "protected_paths_unreadable", "{answer}");
            assert_eq!(answer["verdict"], "retry", "{answer}");
            assert_eq!(answer["files"], json!([]));
            assert_eq!(answer["path"], json!(path));
            let hint = answer["hint"].as_str().unwrap();
            assert!(hint.contains(detail), "{answer}");
            if base == "missing-base" {
                assert!(hint.contains(w.wt.to_str().unwrap()), "{answer}");
            }
            assert_eq!(fs::read(w.round_path("r1")).unwrap(), original_round);
        }

        set_base_policy("[env]\nHARNESS_CI_STANDARD_PATHS = 'src/*'\n");
        let answer = w.check("r1");
        assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
        assert_eq!(answer["files"], json!(["src/product.rs"]));
    }

    #[test]
    fn standalone_receipts_follow_the_committed_default_branch_selector() {
        let w = World::new();
        w.with_origin();
        git(
            &w.wt,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let settings = "kendex.settings.toml";
        git(&w.wt, &["switch", "-q", "main"]);
        fs::write(
            w.wt.join(settings),
            "[env]\nWORKTREE_DEFAULT_BRANCH = 'release'\n",
        )
        .unwrap();
        git(&w.wt, &["add", settings]);
        git(&w.wt, &["commit", "-qm", "select release for receipts"]);
        git(&w.wt, &["push", "-q", "origin", "main"]);
        git(&w.wt, &["switch", "-qc", "release"]);
        fs::write(
            w.wt.join(settings),
            "[env]\nHARNESS_CI_STANDARD_PATHS = 'src/*'\n",
        )
        .unwrap();
        git(&w.wt, &["add", settings]);
        git(&w.wt, &["commit", "-qm", "protect consumer source"]);
        git(&w.wt, &["push", "-q", "origin", "release"]);
        git(&w.wt, &["switch", "-q", "work"]);

        w.stamp("r1");
        fs::write(
            w.wt.join(settings),
            "[env]\nWORKTREE_DEFAULT_BRANCH = 'main'\n",
        )
        .unwrap();
        git(&w.wt, &["add", settings]);
        git(&w.wt, &["commit", "-qm", "change the work branch setting"]);
        fs::write(w.wt.join(".env.local"), "WORKTREE_DEFAULT_BRANCH=main\n").unwrap();
        let path = "src/product.rs";
        w.commit(path);
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));

        for private in [false, true] {
            let mut command = program(support::binary());
            if !private {
                command.arg("--no-private-env");
            }
            let answer = result(
                &command
                    .current_dir(&w.wt)
                    .arg("--state-dir")
                    .arg(&w.state)
                    .env_remove("WORKTREE_DEFAULT_BRANCH")
                    .args(["dev-return", "check", "--expect-items-from-round"])
                    .args(w.identity("r1"))
                    .output()
                    .unwrap(),
            );
            assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
            assert_eq!(answer["files"], json!([path]));
        }
        assert_eq!(w.check("r1")["reason"], "valid");
    }

    #[test]
    fn standalone_receipts_use_the_same_policy_on_watchdog_and_resume() {
        let w = World::new();
        w.with_origin();
        let path = "tools/check";
        result(&w.call(
            &["round", "stamp"],
            "r1",
            &["--item", "1", "repair", "app CLI", "--adds", path],
        ));
        w.commit(path);
        let mut receipt = w.failing_receipt("r1", "fix");
        receipt["validate"] = json!("pass");
        receipt["validate_mode"] = json!("ci");
        receipt["validate_time"] = json!({"started_at":"2026-01-01T00:00:00Z","ended_at":"2026-01-01T00:00:01Z","seconds":1});
        w.plant_receipt("r1", &receipt);
        let mut state = w.doc();
        state["tier"] = json!("standard");
        state["stages"][0] =
            json!({"kind":"fix","round_id":"r1","tier":"small","start":1,"end":2,"outcome":"pass"});
        fs::write(w.item(), state.to_string()).unwrap();

        let check = || {
            result(&w.call(
                &["dev-return", "check"],
                "r1",
                &["--wait", "1", "--expect-items-from-round"],
            ))
        };
        let resume = || {
            w.command()
                .args(["dev-return", "resume", "--worktree"])
                .arg(&w.wt)
                .args(["--issue", "issue-8"])
                .output()
                .unwrap()
        };

        fs::remove_file(w.wt.join(".agents/skills/change-scope")).unwrap();
        assert_eq!(check()["verdict"], "accept");
        let answer = result(&resume());
        assert_eq!(answer["action"], "continue", "{answer}");
        assert_eq!(answer["round_id"], "r1");

        git(&w.wt, &["switch", "-q", "main"]);
        let setting = "kendex.settings.toml";
        fs::write(w.wt.join(setting), "[env\n").unwrap();
        git(&w.wt, &["add", setting]);
        git(&w.wt, &["commit", "-qm", "set malformed policy"]);
        git(&w.wt, &["push", "-q", "origin", "main"]);
        git(&w.wt, &["switch", "-q", "work"]);

        let answer = check();
        assert_eq!(answer["reason"], "protected_paths_unreadable", "{answer}");
        assert_eq!(answer["verdict"], "retry");
        let outcome = resume();
        refused(&outcome, "protected_paths_unreadable");
        let reply: Value = serde_json::from_slice(&outcome.stdout).unwrap();
        assert_eq!(
            reply["refusal"]["fields"],
            json!([["cause", answer["hint"]]])
        );
    }

    #[test]
    fn linked_receipts_use_the_trusted_worktree_base_setting() {
        let w = World::new();
        w.with_origin();
        git(
            &w.wt,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&w.wt, &["switch", "-qc", "release", "main"]);
        fs::write(
            w.wt.join("kendex.settings.toml"),
            "[env]\nHARNESS_CI_STANDARD_PATHS = 'src/*'\n",
        )
        .unwrap();
        git(&w.wt, &["add", "kendex.settings.toml"]);
        git(&w.wt, &["commit", "-qm", "set release policy"]);
        git(&w.wt, &["push", "-q", "origin", "release"]);
        git(&w.wt, &["switch", "-q", "work"]);
        fs::write(
            w.wt.join("kendex.settings.toml"),
            "[env]\nWORKTREE_DEFAULT_BRANCH = 'release'\n",
        )
        .unwrap();

        let linked = w.root.join("linked");
        git(
            &w.wt,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        let identity = [
            "--worktree",
            linked.to_str().unwrap(),
            "--issue",
            "issue-8",
            "--round-id",
            "linked",
        ];
        let command = || {
            let mut command = w.command();
            command.env_remove("WORKTREE_DEFAULT_BRANCH");
            command
        };
        result(
            &command()
                .args(["round", "stamp"])
                .args(identity)
                .args(["--item", "1", "repair", "app CLI"])
                .output()
                .unwrap(),
        );
        let path = "src/product.rs";
        fs::create_dir(linked.join("src")).unwrap();
        fs::write(linked.join(path), "change\n").unwrap();
        git(&linked, &["add", path]);
        git(&linked, &["commit", "-qm", "add consumer path"]);
        let mut receipt = w.failing_receipt("linked", "fix");
        receipt["branch"] = json!("linked");
        receipt["commit"] = json!(git(&linked, &["rev-parse", "HEAD"]));
        fs::write(
            linked.join("tmp/dev-return-issue-8-linked.json"),
            receipt.to_string(),
        )
        .unwrap();

        let answer = result(
            &command()
                .args(["dev-return", "check", "--expect-items-from-round"])
                .args(identity)
                .output()
                .unwrap(),
        );
        assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
        assert_eq!(answer["files"], json!([path]));

        fs::write(w.wt.join(".env.local"), "WORKTREE_DEFAULT_BRANCH=main\n").unwrap();
        let check = |private: bool, caller: Option<&str>, personal: Option<&Path>| {
            let mut command = program(support::binary());
            if !private {
                command.arg("--no-private-env");
            }
            command.current_dir(&w.wt).arg("--state-dir").arg(&w.state);
            match caller {
                Some(value) => command.env("WORKTREE_DEFAULT_BRANCH", value),
                None => command.env_remove("WORKTREE_DEFAULT_BRANCH"),
            };
            if let Some(file) = personal {
                command
                    .env(agent_runtime::confine::CONFINED_VAR, "1")
                    .env(agent_runtime::settings::LANE_USER_SETTINGS_FILE_KEY, file);
            }
            result(
                &command
                    .args(["dev-return", "check", "--expect-items-from-round"])
                    .args(identity)
                    .output()
                    .unwrap(),
            )
        };
        assert_eq!(check(false, None, None)["reason"], "unapproved_additions");
        assert_eq!(check(true, None, None)["reason"], "valid");
        assert_eq!(check(false, Some("main"), None)["reason"], "valid");

        fs::remove_file(w.wt.join("kendex.settings.toml")).unwrap();
        let personal = w.root.join("confined-env.toml");
        fs::write(&personal, "[env]\nWORKTREE_DEFAULT_BRANCH = 'release'\n").unwrap();
        let answer = check(false, None, Some(&personal));
        assert_eq!(answer["reason"], "unapproved_additions", "{answer}");
        assert_eq!(answer["files"], json!([path]));
    }

    #[test]
    fn additions_classify_real_commits_and_allow_only_the_declared_paths() {
        for (path, protected) in [
            ("crates/p/lib.rs", true),
            ("tools/check", true),
            ("skills/p/scripts/check", true),
            (".agents/skills/p/scripts/check", true),
            ("src/test/fixture", true),
            ("tests/support/helper.rs", true),
            ("tests/test-helper.rs", true),
            ("helpers/build.rs", true),
            ("test-util.rs", true),
            ("tests/lib/fixture.rs", true),
            ("tests/check_helper.rs", true),
            ("src/app.rs", false),
            ("tests/feature.rs", false),
            ("fixtures/data.json", false),
            ("docs/reference.md", false),
        ] {
            let w = World::new();
            w.stamp("r1");
            w.commit(path);
            w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
            assert_eq!(
                w.check("r1")["reason"],
                if protected {
                    "unapproved_additions"
                } else {
                    "valid"
                },
                "{path}"
            );
        }
        let w = World::new();
        result(&w.call(
            &["round", "stamp"],
            "r1",
            &[
                "--item",
                "1",
                "repair",
                "app CLI",
                "--adds",
                "tools/authorized",
            ],
        ));
        w.commit("tools/authorized");
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
        assert_eq!(w.check("r1")["reason"], "valid");
        // A protected path the round's base already held is no addition,
        // whether the round edits it or moves a file onto a protected path.
        w.stamp("edits");
        fs::write(w.wt.join("tools/authorized"), "edited\n").unwrap();
        git(&w.wt, &["commit", "-qam", "edit"]);
        git(&w.wt, &["mv", "app.txt", "tools/app.txt"]);
        git(&w.wt, &["commit", "-qm", "move"]);
        w.plant_receipt("edits", &w.failing_receipt("edits", "fix"));
        assert_eq!(w.check("edits")["reason"], "valid");
        let linked = w.root.join("linked");
        git(
            &w.wt,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().unwrap(),
                "-b",
                "linked",
            ],
        );
        let linked_identity = [
            "--worktree",
            linked.to_str().unwrap(),
            "--issue",
            "issue-8",
            "--round-id",
            "linked",
        ];
        result(
            &w.command()
                .args(["round", "stamp"])
                .args(linked_identity)
                .args(["--item", "1", "linked fix", "linked CLI"])
                .output()
                .unwrap(),
        );
        fs::create_dir_all(linked.join("tools")).unwrap();
        fs::write(linked.join("tools/linked"), "change").unwrap();
        git(&linked, &["add", "tools/linked"]);
        git(&linked, &["commit", "-qm", "linked change"]);
        let mut value = w.failing_receipt("linked", "fix");
        value["commit"] = json!(git(&linked, &["rev-parse", "HEAD"]));
        fs::write(
            linked.join("tmp/dev-return-issue-8-linked.json"),
            value.to_string(),
        )
        .unwrap();
        let out = w
            .command()
            .args(["dev-return", "check"])
            .args(linked_identity)
            .arg("--expect-items-from-round")
            .output()
            .unwrap();
        assert_eq!(result(&out)["reason"], "unapproved_additions");
    }

    #[test]
    fn a_real_validation_pass_proves_an_identical_tree_for_a_replacement_round() {
        let w = World::new();
        let start = w.run(&[
            "validate", "start", "--item", "issue-8", "--round", "r1", "--base", "main", "--mode",
            "full", "--poll", "1",
        ]);
        let started = result(&start);
        let dir = PathBuf::from(started["run_dir"].as_str().unwrap());
        let bound = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            let doc = w.doc();
            if doc["stages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["run_dir"] == dir.to_str().unwrap() && s["outcome"] == "pass")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < bound,
                "{} {doc}",
                fs::read_to_string(dir.join("log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(30));
        }
        let original: Value = serde_json::from_str(
            fs::read_to_string(dir.join("start"))
                .unwrap()
                .lines()
                .find_map(|l| l.strip_prefix("start="))
                .unwrap(),
        )
        .unwrap();
        w.stamp("replacement");
        let mut round: Value =
            serde_json::from_str(&fs::read_to_string(w.round_path("replacement")).unwrap())
                .unwrap();
        round["delegated_at"] = json!(original.as_u64().unwrap() + 100);
        fs::write(w.round_path("replacement"), round.to_string()).unwrap();
        result(&w.write(
            "replacement",
            "fix",
            "pass",
            &[
                "--validate-run-dir",
                dir.to_str().unwrap(),
                "--item",
                "1",
                "Applied",
                "unchanged tree remains proven",
            ],
        ));
        assert_eq!(w.check("replacement")["verdict"], "accept");
        let transcript = w.transcript(
            "replacement",
            "| 1 | Applied | unchanged work |\nCommits: none\nValidate: pass",
            "codex",
        );
        assert_eq!(
            result(&w.call(
                &["round", "recover"],
                "replacement",
                &["--transcript", transcript.to_str().unwrap()]
            ))["state"],
            "recovered"
        );
        // The round's admitted run is its run, whatever a later run beside it
        // answered.
        let late = w.finished_run("late", "full");
        fs::write(
            late.join("start"),
            fs::read_to_string(late.join("start"))
                .unwrap()
                .replace("start=1", "start=4000000000"),
        )
        .unwrap();
        fs::write(late.join("exit"), "guard-exit=1 at=2026-01-01T00:00:01Z\n").unwrap();
        let report = format!(
            "Branch: work\nCommit: {}\nQA: none\nValidate: pass",
            w.head()
        );
        let transcript = w.transcript("r1", &report, "claude");
        assert_eq!(
            result(&w.call(
                &["round", "recover"],
                "r1",
                &["--transcript", transcript.to_str().unwrap()]
            ))["state"],
            "recovered"
        );
        w.commit("app.txt");
        refused(
            &w.write(
                "replacement",
                "fix",
                "pass",
                &[
                    "--validate-run-dir",
                    dir.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "changed tree",
                ],
            ),
            "run-off-round",
        );
        // A fix run binds to its round's base by ancestry, by having compared
        // from it or by an identical tree, and its proof is the declared
        // command's.
        let w = World::new();
        w.stamp("r1");
        let write = |round: &str, run: &Path| {
            w.write(
                round,
                "fix",
                "pass",
                &[
                    "--validate-run-dir",
                    run.to_str().unwrap(),
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            )
        };
        refused(
            &write("unstamped", &w.finished_run("unstamped", "full")),
            "round-missing",
        );
        let other = w.finished_run("other-command", "full");
        fs::write(other.join("cmd"), "another command").unwrap();
        refused(&write("r1", &other), "run-off-round");
        let round = w.round_path("r1");
        let stamped = fs::read_to_string(&round).unwrap();
        let mut absent: Value = serde_json::from_str(&stamped).unwrap();
        absent["base_sha"] = json!("1".repeat(40));
        fs::write(&round, absent.to_string()).unwrap();
        refused(
            &write("r1", &w.finished_run("absent-base", "full")),
            "ancestry-unreadable",
        );
        fs::write(&round, stamped).unwrap();
        // The round's base X is rewritten away: HEAD Y does not contain it.
        w.commit("x.txt");
        w.stamp("orph");
        let base = w.head();
        let base_tree = w.tree();
        git(&w.wt, &["reset", "-q", "--hard", "main"]);
        w.commit("y.txt");
        let snapshot = |name: &str, line: Option<String>| {
            let run = w.finished_run(name, "full");
            w.record_start(&run, &format!("tree={}", w.tree()));
            if let Some(line) = line {
                w.record_start(&run, &line);
            }
            run
        };
        refused(&write("orph", &snapshot("unbound", None)), "run-off-round");
        result(&write(
            "orph",
            &snapshot("compared", Some(format!("validate-base={base}"))),
        ));
        let main = git(&w.wt, &["rev-parse", "main"]);
        refused(
            &write(
                "orph",
                &snapshot("compared-other", Some(format!("validate-base={main}"))),
            ),
            "run-off-round",
        );
        // A HEAD whose tree is the base's own proves the base unchanged.
        let equivalent = git(
            &w.wt,
            &["commit-tree", &base_tree, "-p", &main, "-m", "same"],
        );
        git(&w.wt, &["reset", "-q", "--hard", &equivalent]);
        result(&write("orph", &snapshot("equivalent", None)));
        // A recorded snapshot proves its tree for a later HEAD with it.
        let held = snapshot("snapshot", None);
        git(&w.wt, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        result(&write("orph", &held));
    }

    #[test]
    fn a_bare_receipt_is_the_rounds_answer_with_no_proof_run_of_its_own() {
        let w = World::new();
        w.stamp("r1");
        let parent = w.failing_receipt("r1", "fix");
        w.plant_receipt("r1", &parent);
        assert_eq!(w.check("r1")["reason"], "valid");
        // A run the round admitted with no proof recorded and no receipt of
        // its own leaves the round's bare receipt the answer.
        let mut doc = w.doc();
        doc["stages"].as_array_mut().unwrap().push(json!({"kind":"validate","round_id":"r1","start":5,"end":6,"outcome":"pass","run_dir":w.wt.join("tmp/dev-validate-bare")}));
        fs::write(w.item(), doc.to_string()).unwrap();
        assert_eq!(w.check("r1")["reason"], "valid");
    }

    #[test]
    fn recovery_reads_each_harness_return_channel_and_feeds_the_real_receipt_checker() {
        for channel in ["claude", "codex", "pi"] {
            let w = World::new();
            w.stamp("r1");
            let report = "| 1 | Applied | parser fixed |\nCommits: none\nValidate: FAILING: lint\nProposed rule: handle empty input";
            let transcript = w.transcript("r1", report, channel);
            let recovered = result(&w.call(
                &["round", "recover"],
                "r1",
                &["--transcript", transcript.to_str().unwrap()],
            ));
            assert_eq!(recovered["state"], "recovered", "{channel}");
            let artifact: Value = serde_json::from_str(
                &fs::read_to_string(recovered["artifact"].as_str().unwrap()).unwrap(),
            )
            .unwrap();
            assert_eq!(artifact["recovered_from"], "transcript");
            assert_eq!(artifact["summary_posted"], false);
            assert_eq!(artifact["commit"], w.head());
            assert!(
                artifact["summary"]
                    .as_str()
                    .unwrap()
                    .contains("### Proposed Rules")
            );
            assert_eq!(w.check("r1")["verdict"], "retry");
        }
        // Codex records the delegation as a user_message; the last field of
        // a report wins; the text answer names the artifact.
        let w = World::new();
        w.stamp("r1");
        let report = "| 1 | Applied | parser fixed |\nCommits: none\nValidate: pass\nValidate: FAILING: lint";
        let lines = [
            json!({"payload":{"type":"user_message","message":"Round ID: r1"}}),
            json!({"payload":{"type":"function_call","name":"send_input","arguments":json!({"message":report}).to_string()}}),
        ];
        let transcript = w.root.join("codex.jsonl");
        fs::write(
            &transcript,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        w.assert_watchdog_wait("r1", &["--expect-items-from-round"]);
        let out = w
            .command()
            .args(["round", "--text", "recover"])
            .args(w.identity("r1"))
            .arg("--transcript")
            .arg(&transcript)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let artifact = text
            .trim()
            .strip_prefix("round: recovered artifact=")
            .unwrap_or_else(|| panic!("{text} {}", stderr(&out)));
        let v: Value = serde_json::from_str(&fs::read_to_string(artifact).unwrap()).unwrap();
        assert_eq!(v["validate"], "FAILING: lint");
        // An implement report: its commit may be quoted, its QA labels kept;
        // the round's run is the newest over the receipt's tree.
        let implement = |w: &World| {
            let report = format!(
                "Branch: work\nCommit: `{}`\nQA: needs-review needs-test\nValidate: pass",
                w.head()
            );
            let file = w.transcript("r1", &report, "claude");
            result(&w.call(
                &["round", "recover"],
                "r1",
                &["--transcript", file.to_str().unwrap()],
            ))
        };
        let w = World::new();
        w.finished_run("passed", "full");
        let recovered = implement(&w);
        let v: Value = serde_json::from_str(
            &fs::read_to_string(recovered["artifact"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(v["qa_labels"], json!(["needs-review", "needs-test"]));
        let w = World::new();
        let stale = w.finished_run("stale", "full");
        w.record_start(&stale, "tree=0000000000000000000000000000000000000000");
        assert_eq!(implement(&w)["reason"], "validate-unproven");
        let w = World::new();
        w.finished_run("older", "full");
        let newer = w.finished_run("newer", "full");
        fs::write(
            newer.join("start"),
            fs::read_to_string(newer.join("start"))
                .unwrap()
                .replace("start=1", "start=2"),
        )
        .unwrap();
        fs::write(newer.join("exit"), "guard-exit=1 at=2026-01-01T00:00:01Z\n").unwrap();
        assert_eq!(implement(&w)["reason"], "validate-unproven");
        // A worktree with no HEAD refuses on its git read.
        let w = World::new();
        let headless = w.root.join("headless");
        fs::create_dir_all(headless.join("tmp")).unwrap();
        git(&headless, &["init", "-q"]);
        let file = w.transcript(
            "r1",
            "Branch: work\nCommit: abc\nQA: none\nValidate: pass",
            "claude",
        );
        refused(
            &w.command()
                .args(["round", "recover"])
                .args(["--worktree", headless.to_str().unwrap()])
                .args(["--issue", "issue-8", "--round-id", "r1", "--transcript"])
                .arg(&file)
                .output()
                .unwrap(),
            "git-failed",
        );
    }

    #[test]
    fn unreadable_additions_policy_does_not_hide_an_incomplete_recovery() {
        let w = World::new();
        w.with_origin();
        result(&w.call(
            &["round", "stamp"],
            "r1",
            &[
                "--item",
                "1",
                "repair parser",
                "app CLI",
                "--item",
                "2",
                "repair loader",
                "app settings",
            ],
        ));
        w.commit("src/product.rs");
        git(&w.wt, &["switch", "-q", "main"]);
        let setting = "kendex.settings.toml";
        fs::write(w.wt.join(setting), "[env\n").unwrap();
        git(&w.wt, &["add", setting]);
        git(&w.wt, &["commit", "-qm", "set malformed policy"]);
        git(&w.wt, &["push", "-q", "origin", "main"]);
        git(&w.wt, &["switch", "-q", "work"]);

        let report = format!(
            "| 1 | Applied | repaired CLI |\nCommits: {}\nValidate: FAILING: lint",
            w.head()
        );
        let transcript = w.transcript("r1", &report, "claude");
        let out = w.call(
            &["round", "recover"],
            "r1",
            &["--transcript", transcript.to_str().unwrap()],
        );
        let answer = result(&out);
        assert_eq!(answer["state"], "redelegate", "{answer}");
        assert_eq!(answer["reason"], "unparsed");
        assert!(!w.receipt_path("r1").exists());
    }

    #[test]
    fn recovery_uses_the_last_exact_marker_and_exhausts_one_redelegation() {
        let w = World::new();
        let path = w.transcript("r1x", "Validate: FAILING: lint", "codex");
        let out = w.call(
            &["round", "recover"],
            "r1",
            &["--transcript", path.to_str().unwrap()],
        );
        let first = result(&out);
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(first["reason"], "no-report");
        let next = first["round_id"].as_str().unwrap();
        let before = w.doc();
        assert_eq!(
            result(&w.call(&["round", "recover"], "r1", &[]))["round_id"],
            next
        );
        assert_eq!(w.doc(), before);
        let exhausted = w.call(&["round", "recover"], next, &[]);
        assert_eq!(exhausted.status.code(), Some(1));
        assert_eq!(result(&exhausted)["state"], "exhausted");
        assert_eq!(w.doc(), before);
        let out = w.call(&["round", "recover"], next, &["--directive-unconfirmed"]);
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(result(&out)["reason"], "directive-unconfirmed");
        assert_eq!(w.doc()["recovery_round_id"], next);
        // A round the item has moved past is not replaced again.
        refused(
            &w.call(&["round", "recover"], "r1-old", &[]),
            "round-superseded",
        );
        // The text answer is the line the workflow reads: the new id and the
        // round it replaces.
        let w = World::new();
        let out = w
            .command()
            .args(["round", "--text", "recover"])
            .args(w.identity("r1"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3));
        let minted = w.doc()["dev_round_id"].as_str().unwrap().to_owned();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("round: redelegate round-id={minted} from=r1 reason=no-transcript")
        );
        let out = w
            .command()
            .args(["round", "recover"])
            .args(["--worktree", w.wt.to_str().unwrap()])
            .args(["--issue", "issue-9", "--round-id", "r1"])
            .output()
            .unwrap();
        refused(&out, "record-missing");
    }

    #[test]
    fn recovery_contradicted_reports_redelegate_without_a_receipt() {
        for (report, reason) in [
            (
                "Branch: work\nCommit: badbad\nQA: none\nValidate: FAILING: lint",
                "commit-mismatch",
            ),
            ("Branch: work\nValidate: FAILING: lint", "unparsed"),
            ("Validate: no-verdict", "validate-unproven"),
            (
                "Branch: work\nCommit: abc\nQA: none\nValidate: pass",
                "commit-mismatch",
            ),
        ] {
            let w = World::new();
            let path = w.transcript("r1", report, "codex");
            assert_eq!(
                result(&w.call(
                    &["round", "recover"],
                    "r1",
                    &["--transcript", path.to_str().unwrap()]
                ))["reason"],
                reason
            );
            assert!(!w.receipt_path("r1").exists());
        }
        for rows in [
            "| 1 | Applied | x |\n| 1 | Skipped | duplicate |",
            "| 2 | Applied | invented |",
        ] {
            let w = World::new();
            w.stamp("r1");
            let report = format!("{rows}\nCommits: none\nValidate: FAILING: lint");
            let file = w.transcript("r1", &report, "claude");
            assert_eq!(
                result(&w.call(
                    &["round", "recover"],
                    "r1",
                    &["--transcript", file.to_str().unwrap()]
                ))["reason"],
                "unparsed"
            );
            assert!(!w.receipt_path("r1").exists());
        }
        // Each report is the round's first recovery: a replacement already
        // minted would answer every later call with its own reason.
        let recover = |w: &World, report: &str| {
            fs::write(w.item(), json!({"worktree":w.wt,"branch":"work","dev_round_id":"r1","stages":[{"kind":"dev","round_id":"r1","start":1,"end":null}]}).to_string()).unwrap();
            let file = w.transcript("r1", report, "claude");
            result(&w.call(
                &["round", "recover"],
                "r1",
                &["--transcript", file.to_str().unwrap()],
            ))
        };
        // An implement report needs its branch, commit, QA labels and a cause
        // for a bounded run, and its verdict is its round's run's.
        let w = World::new();
        let head = w.head();
        for (report, reason) in [
            ("Validate: no-verdict:   ".to_owned(), "validate-unproven"),
            (
                format!("Commit: {head}\nQA: none\nValidate: FAILING: lint"),
                "unparsed",
            ),
            (
                format!("Branch: work\nCommit: {head}\nValidate: FAILING: lint"),
                "unparsed",
            ),
        ] {
            assert_eq!(recover(&w, &report)["reason"], reason, "{report}");
            assert!(!w.receipt_path("r1").exists());
        }
        let pass = |w: &World| {
            format!(
                "Branch: work\nCommit: {}\nQA: none\nValidate: pass",
                w.head()
            )
        };
        let w = World::new();
        let failed = w.finished_run("failed", "full");
        fs::write(
            failed.join("exit"),
            "guard-exit=1 at=2026-01-01T00:00:01Z\n",
        )
        .unwrap();
        assert_eq!(recover(&w, &pass(&w))["reason"], "validate-unproven");
        // A report of the no verdict a run a stop ended before its sentinel
        // reads names a run no receipt can carry: the round is replaced.
        let w = World::new();
        w.stopped_run("stopped");
        let report = format!(
            "Branch: work\nCommit: {}\nQA: none\nValidate: no-verdict: stopped",
            w.head()
        );
        let replaced = recover(&w, &report);
        assert_eq!(
            (replaced["state"].clone(), replaced["reason"].clone()),
            (json!("redelegate"), json!("validate-unproven")),
            "{replaced}"
        );
        assert_ne!(replaced["round_id"], "r1");
        assert_eq!(w.doc()["dev_round_id"], replaced["round_id"]);
        assert!(!w.receipt_path("r1").exists());
        let w = World::new();
        let ci = w.finished_run("ci", "full");
        fs::write(
            ci.join("start"),
            fs::read_to_string(ci.join("start"))
                .unwrap()
                .replace("validate-mode=full", "validate-mode=ci"),
        )
        .unwrap();
        w.record_start(&ci, &format!("tree={}", w.tree()));
        assert_eq!(recover(&w, &pass(&w))["state"], "recovered");
        // A fix report's rows and commits: every named commit after the base
        // and in HEAD, one of them HEAD, or none for an unmoved HEAD.
        let rows = "| 1 | Done | x |\n| 1 | Applied | y |";
        let w = World::new();
        w.stamp("r1");
        assert_eq!(
            recover(
                &w,
                &format!("{rows}\nCommits: none\nValidate: FAILING: lint")
            )["state"],
            "recovered"
        );
        let applied = "| 1 | Applied | y |";
        let w = World::new();
        w.commit("p.txt");
        w.stamp("r1");
        assert_eq!(
            recover(&w, &format!("{applied}\nValidate: FAILING: lint"))["reason"],
            "unparsed"
        );
        let base = w.head();
        assert_eq!(
            recover(
                &w,
                &format!("{applied}\nCommits: {base}\nValidate: FAILING: lint")
            )["reason"],
            "commit-mismatch"
        );
        let side = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &base, "-m", "side"],
        );
        w.commit("q1.txt");
        let first = w.head();
        w.commit("q2.txt");
        let head = w.head();
        for commits in [
            "none".to_owned(),
            "HEAD".to_owned(),
            "abcdef1".to_owned(),
            git(&w.wt, &["rev-parse", "main^{commit}"]) + " " + &head,
            format!("{side} {head}"),
            first.clone(),
        ] {
            assert_eq!(
                recover(
                    &w,
                    &format!("{applied}\nCommits: {commits}\nValidate: FAILING: lint")
                )["reason"],
                "commit-mismatch",
                "{commits}"
            );
        }
        assert_eq!(
            recover(
                &w,
                &format!("{applied}\nCommits: {first} {head}\nValidate: FAILING: lint")
            )["state"],
            "recovered"
        );
    }

    #[test]
    fn recovery_replaces_a_round_whose_cited_run_the_writer_refuses() {
        // The round's own validate stage names each run, so recovery cites
        // it to the writer instead of passing it over on the tree scan.
        let cite = |w: &World, run: &Path| {
            let mut doc = w.doc();
            doc["stages"].as_array_mut().unwrap().push(json!({"kind":"validate","round_id":"r1","start":5,"end":6,"outcome":"pass","run_dir":run}));
            fs::write(w.item(), doc.to_string()).unwrap();
        };
        // A ci pass compared the tree before the commit its report names.
        let ci = World::new();
        let run = ci.finished_run("ci", "full");
        fs::write(
            run.join("start"),
            fs::read_to_string(run.join("start"))
                .unwrap()
                .replace("validate-mode=full", "validate-mode=ci"),
        )
        .unwrap();
        ci.record_start(&run, &format!("tree={}", ci.tree()));
        ci.commit("p.txt");
        cite(&ci, &run);
        let implement = format!(
            "Branch: work\nCommit: {}\nQA: none\nValidate: pass",
            ci.head()
        );
        // A fix round's run validated its base, not the commit it reports.
        let fix = World::new();
        fix.stamp("r1");
        let run = fix.finished_run("base", "full");
        fix.record_start(&run, &format!("tree={}", fix.tree()));
        fix.commit("p.txt");
        cite(&fix, &run);
        let repair = format!(
            "| 1 | Applied | parser fixed |\nCommits: {}\nValidate: pass",
            fix.head()
        );
        for (w, report) in [(ci, implement), (fix, repair)] {
            let file = w.transcript("r1", &report, "claude");
            let out = w.call(
                &["round", "recover"],
                "r1",
                &["--transcript", file.to_str().unwrap()],
            );
            let answer = result(&out);
            assert_eq!(out.status.code(), Some(3), "{report}");
            assert_eq!(
                (answer["state"].clone(), answer["reason"].clone()),
                (json!("redelegate"), json!("validate-unproven")),
                "{report}"
            );
            assert_ne!(answer["round_id"], "r1");
            assert_eq!(w.doc()["dev_round_id"], answer["round_id"]);
            assert!(!w.receipt_path("r1").exists());
        }
    }

    #[test]
    fn receipt_optional_fields_keep_unread_information_and_filter_wrong_shapes() {
        let w = World::new();
        w.stamp("r1");
        let good = w.failing_receipt("r1", "fix");
        for (field, input, expected) in [
            (
                "near_ceiling",
                json!(["binary: near", 0]),
                json!(["binary: near"]),
            ),
            ("near_ceiling", Value::Null, Value::Null),
            ("near_ceiling", json!("wrong"), json!([])),
            (
                "screenshots",
                json!(["/a", false, "/b"]),
                json!(["/a", "/b"]),
            ),
            ("screenshots", json!("wrong"), json!([])),
            (
                "validate_selection",
                json!("unreported"),
                json!("unreported"),
            ),
            ("validate_class_base", json!("abc"), json!("abc")),
            ("near_ceiling_error", json!(5), Value::Null),
        ] {
            let mut value = good.clone();
            value[field] = input;
            w.plant_receipt("r1", &value);
            assert_eq!(w.check("r1")[field], expected, "{field}");
        }
    }

    #[test]
    fn malformed_round_records_never_supply_the_expected_items() {
        let w = World::new();
        w.stamp("r1");
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
        let path = w.round_path("r1");
        let good: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for (field, value, key) in [
            ("round_id", json!("another"), "round-mismatch"),
            ("schema_version", json!(1), "round-schema"),
            ("issue", json!("another"), "round-schema"),
            ("base_sha", json!("abc"), "round-schema"),
            ("adds", json!(["../bad"]), "round-schema"),
            ("adds", json!(["x", "x"]), "round-schema"),
            ("adds", json!(["-x"]), "round-schema"),
            ("adds", json!(["a b"]), "round-schema"),
            ("base_sha", json!("a".repeat(41)), "round-schema"),
            ("cut", json!("yes"), "round-schema"),
            ("items", json!([]), "round-schema"),
            ("items", json!([{"n":1,"text":""}]), "round-schema"),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            fs::write(&path, bad.to_string()).unwrap();
            refused(
                &w.call(
                    &["dev-return", "check"],
                    "r1",
                    &["--expect-items-from-round"],
                ),
                key,
            );
        }
        let check = || {
            w.call(
                &["dev-return", "check"],
                "r1",
                &["--expect-items-from-round"],
            )
        };
        fs::write(&path, "not json").unwrap();
        refused(&check(), "round-json");
        let copy = w.root.join("round-copy.json");
        fs::write(&copy, good.to_string()).unwrap();
        fs::remove_file(&path).unwrap();
        refused(&check(), "round-missing");
        std::os::unix::fs::symlink(&copy, &path).unwrap();
        refused(&check(), "round-missing");
    }

    #[test]
    fn the_apple_gate_reads_the_base_workflow_and_committed_project_members() {
        for (path, manifest, trigger) in [
            ("macos/App.swift", None, true),
            (
                "Package.swift",
                Some("let platforms = [.macOS(.v14)]\n"),
                true,
            ),
            (
                "Sources/App.swift",
                Some(
                    "{ objects = { A = { isa = PBXFileReference; path = Sources/App.swift; }; }; }",
                ),
                true,
            ),
            ("Sources/App.swift", Some("{ unfinished"), true),
            ("src/app.rs", None, false),
        ] {
            let w = World::new();
            git(&w.wt, &["switch", "-q", "main"]);
            fs::create_dir_all(w.wt.join(".github/workflows")).unwrap();
            fs::write(w.wt.join(".github/workflows/mac-run.yml"), "name: mac\n").unwrap();
            if let Some(manifest) = manifest
                && path != "Package.swift"
            {
                fs::create_dir_all(w.wt.join("App.xcodeproj")).unwrap();
                fs::write(w.wt.join("App.xcodeproj/project.pbxproj"), manifest).unwrap();
            }
            git(&w.wt, &["add", "."]);
            git(&w.wt, &["commit", "-qm", "apple workflow"]);
            git(&w.wt, &["switch", "-q", "work"]);
            git(&w.wt, &["merge", "-q", "main"]);
            w.stamp("r1");
            w.commit(path);
            if path == "Package.swift" {
                fs::write(w.wt.join(path), manifest.unwrap()).unwrap();
                git(&w.wt, &["commit", "-qam", "manifest"]);
            }
            refused(
                &w.write(
                    "r1",
                    "fix",
                    "no-verdict",
                    &["--validate-note", "host", "--item", "1", "Applied", "x"],
                ),
                "required",
            );
            let run = w.finished_run("apple", "full");
            let dir = run.to_str().unwrap();
            refused(
                &w.write(
                    "r1",
                    "fix",
                    "pass",
                    &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
                ),
                "labels-undeclared",
            );
            let out = w.write(
                "r1",
                "fix",
                "pass",
                &[
                    "--validate-run-dir",
                    dir,
                    "--no-labels",
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            );
            if trigger {
                refused(&out, "mac-run-missing");
            } else {
                result(&out);
            }
            result(&w.write(
                "r1",
                "fix",
                "pass",
                &[
                    "--validate-run-dir",
                    dir,
                    "--no-labels",
                    "--validate-note",
                    "mac run test: pass run=123",
                    "--item",
                    "1",
                    "Applied",
                    "x",
                ],
            ));
            let report = format!(
                "| 1 | Applied | checked |\nCommits: {}\nValidate: pass",
                w.head()
            );
            let transcript = w.transcript("r1", &report, "claude");
            assert_eq!(
                result(&w.call(
                    &["round", "recover"],
                    "r1",
                    &["--transcript", transcript.to_str().unwrap()]
                ))["reason"],
                "mac-run-unproven"
            );
        }
        // Each world is private to its case: its base branch and the work
        // the receipt's commit adds over it.
        let world = |base: &[(&str, &str)], work: &[(&str, Option<&str>)]| {
            let w = World::new();
            git(&w.wt, &["switch", "-q", "main"]);
            for (path, text) in base {
                let file = w.wt.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
                git(&w.wt, &["add", path]);
            }
            git(&w.wt, &["commit", "-q", "--allow-empty", "-m", "base"]);
            git(&w.wt, &["switch", "-q", "work"]);
            git(&w.wt, &["merge", "-q", "main"]);
            for (path, text) in work {
                match text {
                    Some(text) => {
                        let file = w.wt.join(path);
                        fs::create_dir_all(file.parent().unwrap()).unwrap();
                        fs::write(&file, text).unwrap();
                        git(&w.wt, &["add", path]);
                    }
                    None => {
                        git(&w.wt, &["rm", "-q", path]);
                    }
                }
            }
            git(&w.wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
            w
        };
        let wf = (".github/workflows/mac-run.yml", "name: mac\n");
        let ios = [("ios/App.swift", Some("change\n"))];
        let notes = [("notes.txt", Some("change\n"))];
        let project = |text: &'static str| ("App.xcodeproj/project.pbxproj", text);
        let pass = |w: &World, env: &[(&str, &str)], extra: &[&str]| {
            let run = w.finished_run("apple", "full");
            let head = w.head();
            w.command()
                .envs(env.iter().copied())
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args(["--kind", "implement", "--branch", "work", "--commit", &head])
                .args(["--validate", "pass", "--validate-run-dir"])
                .arg(run)
                .args(extra)
                .output()
                .unwrap()
        };
        let none: &[(&str, &str)] = &[];
        let gate = "mac-run-missing";
        for (label, w, env, extra, expect) in [
            (
                "an ios/ path",
                world(&[wf], &ios),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "the configured workflow",
                world(&[(".github/workflows/apple.yml", "name: apple\n")], &ios),
                &[("ORCH_APPLE_WORKFLOW", ".github/workflows/apple.yml")][..],
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a workflow the base branch lacks",
                world(
                    &[],
                    &[(wf.0, Some(wf.1)), ("ios/App.swift", Some("change\n"))],
                ),
                none,
                vec![],
                None,
            ),
            (
                "the ios label",
                world(&[wf], &notes),
                none,
                vec!["--label", "ios"],
                Some(gate),
            ),
            (
                "a configured label",
                world(&[wf], &notes),
                &[("ORCH_APPLE_LABELS", "apple-x")][..],
                vec!["--label", "apple-x"],
                Some(gate),
            ),
            (
                "a default label outside the configured set",
                world(&[wf], &notes),
                &[("ORCH_APPLE_LABELS", "apple-x")][..],
                vec!["--label", "ios"],
                None,
            ),
            (
                "an .xcodeproj path",
                world(&[wf], &[("App.xcodeproj/notes.txt", Some("x\n"))]),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "an .xcworkspace path",
                world(
                    &[wf],
                    &[("App.xcworkspace/contents.xcworkspacedata", Some("x\n"))],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a file named ios",
                world(&[wf], &[("docs/ios", Some("x\n"))]),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "a move out of ios/",
                world(
                    &[wf, ("ios/Moved.swift", "moved\n")],
                    &[
                        ("ios/Moved.swift", None),
                        ("src/Moved.swift", Some("moved\n")),
                    ],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a Package.swift naming .iOS",
                world(
                    &[wf],
                    &[("Package.swift", Some("platforms: [.iOS(.v17)]\n"))],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a Package.swift naming neither platform",
                world(
                    &[wf],
                    &[("Package.swift", Some("platforms: [.watchOS(.v10)]\n"))],
                ),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "a synchronized folder member",
                world(
                    &[
                        wf,
                        project(
                            "{ objects = { A = { isa = PBXFileSystemSynchronizedRootGroup; path = Features; }; }; }",
                        ),
                    ],
                    &[("Features/New.swift", Some("x\n"))],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a member by its name",
                world(
                    &[
                        wf,
                        project(
                            "{ objects = { A = { isa = PBXFileReference; name = Greeting.swift; }; }; }",
                        ),
                    ],
                    &[("App/Greeting.swift", Some("x\n"))],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "a member name with an escape the reader cannot decode",
                world(
                    &[
                        wf,
                        project(
                            r#"{ objects = { A = { isa = PBXFileReference; path = "Caf\U00e9.swift"; }; }; }"#,
                        ),
                    ],
                    &[("App/Café.swift", Some("x\n"))],
                ),
                none,
                vec!["--no-labels"],
                Some(gate),
            ),
            (
                "an undecodable escape in a build script",
                world(
                    &[
                        wf,
                        project(
                            r#"{ objects = { B = { isa = PBXShellScriptBuildPhase; shellScript = "printf \"done\n\""; }; }; }"#,
                        ),
                    ],
                    &notes,
                ),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "an undecodable escape in a group",
                world(
                    &[
                        wf,
                        project(
                            r#"{ objects = { G = { isa = PBXGroup; path = "Caf\U00e9"; }; }; }"#,
                        ),
                    ],
                    &notes,
                ),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "a group path is no member",
                world(
                    &[
                        wf,
                        project("{ objects = { G = { isa = PBXGroup; path = Lib; }; }; }"),
                    ],
                    &[("Lib/x.swift", Some("x\n"))],
                ),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "a Linux package source",
                world(&[wf], &[("Sources/App/main.swift", Some("x\n"))]),
                none,
                vec!["--no-labels"],
                None,
            ),
            (
                "text before the pass line",
                world(&[wf], &ios),
                none,
                vec![
                    "--no-labels",
                    "--validate-note",
                    "x mac run test: pass run=1",
                ],
                Some(gate),
            ),
            (
                "text after the run id",
                world(&[wf], &ios),
                none,
                vec![
                    "--no-labels",
                    "--validate-note",
                    "mac run test: pass run=1 then",
                ],
                Some(gate),
            ),
            (
                "the pass line below a scoped note",
                world(&[wf], &ios),
                none,
                vec![
                    "--no-labels",
                    "--validate-note",
                    "scoped suites green\nmac run test: pass run=4242",
                ],
                None,
            ),
        ] {
            let out = pass(&w, env, &extra);
            let answer: Value = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|e| panic!("{label}: {e}: {}", stderr(&out)));
            assert_eq!(
                answer["refusal"]["key"].as_str(),
                expect,
                "{label}: {answer} {}",
                stderr(&out)
            );
            assert_eq!(out.status.success(), expect.is_none(), "{label}");
        }
        // A FAILING return needs no Mac proof; a bounded run needs it as a
        // pass does; a label beside --no-labels is refused at the arguments.
        let w = world(&[wf], &ios);
        result(&w.write("r1", "implement", "FAILING: mac run test", &[]));
        let w = world(&[wf], &ios);
        let stopped = w.finished_run("stopped", "full");
        fs::write(
            stopped.join("exit"),
            "guard-exit=143 at=2026-01-01T00:00:01Z\n",
        )
        .unwrap();
        fs::write(stopped.join("stop"), "stop-requested\n").unwrap();
        refused(
            &w.write(
                "r1",
                "implement",
                "no-verdict",
                &[
                    "--validate-run-dir",
                    stopped.to_str().unwrap(),
                    "--validate-note",
                    "host",
                    "--no-labels",
                ],
            ),
            gate,
        );
        let out = pass(&w, none, &["--label", "skills", "--no-labels"]);
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert!(out.stdout.is_empty());
        // A project listed at the base whose contents git cannot read cannot
        // rule out Mac work.
        let w = world(&[wf, project("{ objects = {}; }")], &notes);
        let blob = git(&w.wt, &["rev-parse", "HEAD:App.xcodeproj/project.pbxproj"]);
        let objects = PathBuf::from(git(
            &w.wt,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
        ));
        fs::remove_file(objects.join(&blob[..2]).join(&blob[2..])).unwrap();
        refused(&pass(&w, none, &["--no-labels"]), gate);
    }

    #[test]
    fn rebased_round_additions_use_the_shared_map_without_consuming_it() {
        let w = World::new();
        w.commit("old.txt");
        let old = w.head();
        w.stamp("r1");
        git(&w.wt, &["switch", "-qc", "replacement", "main"]);
        w.commit("new.txt");
        let new = w.head();
        w.commit("tools/new");
        let receipt = w.failing_receipt("r1", "fix");
        w.plant_receipt("r1", &receipt);
        assert_eq!(w.check("r1")["reason"], "additions_unattributable");
        let map = PathBuf::from(git(
            &w.wt,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "kendex-rebase-map",
            ],
        ));
        fs::create_dir(&map).unwrap();
        assert_eq!(w.check("r1")["reason"], "comparison_failed");
        fs::remove_dir(&map).unwrap();
        let bound = |name: &str, head: &str| w.bound_pass("r1", name, head);
        let head = w.head();
        refused(&bound("unmapped", &head), "run-off-round");
        let content = format!("rebase-hop:\nrebase-map: {old} {new}\n");
        fs::write(&map, &content).unwrap();
        assert_eq!(w.check("r1")["reason"], "unapproved_additions");
        assert_eq!(fs::read_to_string(&map).unwrap(), content);
        // A mapped base the work no longer contains attributes nothing.
        let main = git(&w.wt, &["rev-parse", "main"]);
        let side = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &main, "-m", "side"],
        );
        fs::write(&map, format!("rebase-hop:\nrebase-map: {old} {side}\n")).unwrap();
        assert_eq!(w.check("r1")["reason"], "additions_unattributable");
        fs::write(&map, &content).unwrap();
        // The receipt's run binds through the mapped base only where its own
        // head contains it.
        result(&bound("mapped", &head));
        refused(&bound("before-map", &main), "run-off-round");
    }

    /// A fix round whose receipt commit still holds its base binds a cited
    /// range pass by the commit that pass compared from. Each row names that
    /// base kind and what the round's ledger holds beside the cited run.
    #[test]
    fn a_range_pass_binds_a_round_that_keeps_its_base_by_the_base_it_compared_from() {
        enum From {
            RoundBase,
            MergeBase,
        }
        /// What the round does before its own `fix.txt` commit.
        enum Edit {
            None,
            /// Puts `app.txt` back to the base branch's content.
            Restore,
            /// Moves `added.txt`, which the branch added before the round,
            /// to `moved.txt`.
            RenameBranchAdded,
        }
        enum Ledger {
            /// The cited run, admitted to the round.
            Admitted,
            /// No row: the run directory alone.
            Unadmitted,
            /// A later admitted run of the same tree owns the receipt.
            LaterRun,
            /// Beside the cited run, a pass under another range command,
            /// the one the project declares.
            OtherCommand,
        }
        enum Expect {
            Binds,
            Refuses {
                range_fields: bool,
                uncovered: &'static [&'static str],
            },
        }
        struct Row {
            case: &'static str,
            from: From,
            edit: Edit,
            ledger: Ledger,
            expect: Expect,
        }
        const OTHER_CMD: &str = "printf 'validate: lanes=other selection=all\\n'";
        let rows = [
            Row {
                case: "the round base",
                from: From::RoundBase,
                edit: Edit::None,
                ledger: Ledger::Admitted,
                expect: Expect::Binds,
            },
            Row {
                case: "the merge base holding every path the round changed",
                from: From::MergeBase,
                edit: Edit::None,
                ledger: Ledger::Admitted,
                expect: Expect::Binds,
            },
            Row {
                case: "the merge base missing a path the round restored",
                from: From::MergeBase,
                edit: Edit::Restore,
                ledger: Ledger::Admitted,
                expect: Expect::Refuses {
                    range_fields: true,
                    uncovered: &["app.txt"],
                },
            },
            Row {
                case: "the merge base missing a path the round renamed away",
                from: From::MergeBase,
                edit: Edit::RenameBranchAdded,
                ledger: Ledger::Admitted,
                expect: Expect::Refuses {
                    range_fields: true,
                    uncovered: &["added.txt"],
                },
            },
            Row {
                case: "the merge base of a run not admitted to the round",
                from: From::MergeBase,
                edit: Edit::None,
                ledger: Ledger::Unadmitted,
                expect: Expect::Refuses {
                    range_fields: true,
                    uncovered: &[],
                },
            },
            Row {
                case: "the merge base of a run the receipt selector passes over",
                from: From::MergeBase,
                edit: Edit::None,
                ledger: Ledger::LaterRun,
                expect: Expect::Refuses {
                    range_fields: false,
                    uncovered: &[],
                },
            },
            Row {
                case: "the merge base under another declared range command",
                from: From::MergeBase,
                edit: Edit::None,
                ledger: Ledger::OtherCommand,
                expect: Expect::Refuses {
                    range_fields: false,
                    uncovered: &[],
                },
            },
        ];
        for row in rows {
            let case = row.case;
            let w = World::new();
            w.with_origin();
            let merge_base = w.head();
            w.commit("app.txt");
            if let Edit::RenameBranchAdded = row.edit {
                w.commit("added.txt");
            }
            let round_base = w.head();
            w.stamp("r1");
            match row.edit {
                Edit::None => {}
                Edit::Restore => {
                    fs::write(w.wt.join("app.txt"), "base\n").unwrap();
                    git(&w.wt, &["commit", "-qam", "restore app.txt"]);
                }
                Edit::RenameBranchAdded => {
                    git(&w.wt, &["mv", "added.txt", "moved.txt"]);
                    git(&w.wt, &["commit", "-qm", "rename added.txt"]);
                }
            }
            w.commit("fix.txt");
            let from = match row.from {
                From::RoundBase => &round_base,
                From::MergeBase => &merge_base,
            };
            let run = w.range_run("cited", from);
            let mut doc = w.doc();
            let stages = doc["stages"].as_array_mut().unwrap();
            let mut declared = RANGE_CMD;
            match row.ledger {
                Ledger::Admitted => stages.push(World::ledger_stage(&run)),
                Ledger::Unadmitted => {}
                Ledger::LaterRun => {
                    let later = w.range_run("later", from);
                    w.record_start(&later, "start=2");
                    stages.push(World::ledger_stage(&run));
                    stages.push(World::ledger_stage(&later));
                }
                Ledger::OtherCommand => {
                    let mut other = World::ledger_stage(&run);
                    other["run_dir"] = json!(w.wt.join("tmp/dev-validate-other"));
                    other["proof"]["cmd"] = json!(OTHER_CMD);
                    stages.push(World::ledger_stage(&run));
                    stages.push(other);
                    declared = OTHER_CMD;
                }
            }
            fs::write(w.item(), doc.to_string()).unwrap();
            let out = w
                .command()
                .env("DEV_VALIDATE_RANGE_CMD", declared)
                .args(["dev-return", "write"])
                .args(w.identity("r1"))
                .args(["--kind", "fix", "--branch", "work", "--commit"])
                .arg(w.head())
                .args(["--validate", "pass", "--validate-run-dir"])
                .arg(&run)
                .args(["--item", "1", "Applied", "x"])
                .output()
                .unwrap();
            match row.expect {
                Expect::Binds => {
                    let written = result(&out);
                    let check = w.check("r1");
                    assert_eq!(check["verdict"], "accept", "{case}: {check}");
                    assert_eq!(check["path"], written["path"], "{case}");
                }
                Expect::Refuses {
                    range_fields,
                    uncovered,
                } => {
                    refused(&out, "run-off-round");
                    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
                    let text = answer["refusal"]["text"].as_str().unwrap();
                    let tokens: Vec<&str> = text.split_whitespace().collect();
                    for field in [
                        format!("range-base={from}"),
                        format!("round-base={round_base}"),
                    ] {
                        assert_eq!(
                            tokens.contains(&field.as_str()),
                            range_fields,
                            "{case}: {text}"
                        );
                    }
                    let named: Vec<&str> = tokens
                        .iter()
                        .filter_map(|token| token.strip_prefix("uncovered="))
                        .collect();
                    assert_eq!(named, uncovered, "{case}: {text}");
                    assert!(!w.receipt_path("r1").exists(), "{case}");
                }
            }
        }
    }

    const RANGE_CMD: &str = "printf 'validate: lanes=unit selection=all\\n'";

    impl World {
        /// A bare origin holding `main`, so the base branch reads as
        /// `refs/remotes/origin/main`.
        fn with_origin(&self) {
            let origin = self.root.join("origin.git");
            git(
                &self.root,
                &["init", "-q", "--bare", origin.to_str().unwrap()],
            );
            git(&origin, &["config", "gc.auto", "0"]);
            git(&origin, &["config", "maintenance.auto", "false"]);
            git(
                &self.wt,
                &["remote", "add", "origin", origin.to_str().unwrap()],
            );
            git(&self.wt, &["push", "-q", "origin", "main"]);
        }
        /// The base moves on origin: a commit on `main`, pushed.
        fn upstream(&self, path: &str) {
            git(&self.wt, &["switch", "-q", "main"]);
            self.commit(path);
            git(&self.wt, &["push", "-q", "origin", "main"]);
            git(&self.wt, &["switch", "-q", "work"]);
        }
        /// A finished range run of HEAD's tree from `base` under the
        /// declared range command.
        fn range_run(&self, name: &str, base: &str) -> PathBuf {
            let run = self.finished_run(name, "range");
            fs::write(run.join("cmd"), RANGE_CMD).unwrap();
            fs::write(run.join("log"), "validate: lanes=unit selection=all\n").unwrap();
            self.record_start(&run, &format!("tree={}", self.tree()));
            self.record_start(&run, &format!("validate-base={base}"));
            run
        }
        /// The run's own stage as the round's ledger admits it.
        fn ledger_stage(run: &Path) -> Value {
            let stage = orch_runtime::validate::files::RunFile::read(run)
                .unwrap()
                .stage()
                .unwrap();
            json!({
                "kind": "validate", "round_id": "r1", "start": stage.start, "end": stage.end,
                "outcome": "pass", "run_dir": run, "proof": stage.proof,
            })
        }
        fn range_write(&self, round: &str, run: &Path) -> Output {
            self.command()
                .env("DEV_VALIDATE_RANGE_CMD", RANGE_CMD)
                .args(["dev-return", "write"])
                .args(self.identity(round))
                .args(["--kind", "fix", "--branch", "work", "--commit"])
                .arg(self.head())
                .args(["--validate", "pass", "--validate-run-dir"])
                .arg(run)
                .args(["--item", "1", "Applied", "x"])
                .output()
                .unwrap()
        }
    }

    #[test]
    fn validation_only_round_binds_a_range_from_the_original_fix_base() {
        let w = World::new();
        w.with_origin();
        w.commit("branch.txt");
        let base = w.head();
        result(&w.call(
            &["round", "stamp"],
            "r1",
            &[
                "--item",
                "1",
                "repair parser",
                "app.txt CLI input",
                "--adds",
                "tools/fix-fixture",
            ],
        ));
        w.commit("app.txt");
        w.commit("tools/fix-fixture");
        let approved = w.head();

        let round = w.begin_with(&json!({"op": "begin-round", "kind": "dev"}));
        let args = [
            "--item",
            "1",
            "repair parser",
            "app.txt CLI input",
            "--validation-only-from",
            "r1",
            &approved,
        ];
        result(&w.call(&["round", "stamp"], &round, &args));
        let path = w.round_path(&round);
        let first = fs::read(&path).unwrap();
        let stamp: Value = serde_json::from_slice(&first).unwrap();
        assert_eq!(stamp["base_sha"], base);
        assert_eq!(
            stamp["validation_only"],
            json!({"from_round":"r1","head":approved})
        );
        result(&w.call(&["round", "stamp"], &round, &args));
        assert_eq!(fs::read(&path).unwrap(), first);

        let run = w.range_run("cited", &base);
        fs::write(run.join("paths"), "app.txt\ntools/fix-fixture\n").unwrap();
        let mut stage = World::ledger_stage(&run);
        stage["round_id"] = json!(round);
        let mut doc = w.doc();
        doc["stages"].as_array_mut().unwrap().push(stage);
        fs::write(w.item(), doc.to_string()).unwrap();
        result(&w.range_write(&round, &run));
        assert_eq!(w.check(&round)["verdict"], "accept");

        let validated_tree = w.tree();
        git(&w.wt, &["commit", "-q", "--allow-empty", "-m", "later"]);
        assert_eq!(w.tree(), validated_tree);
        refused(&w.range_write(&round, &run), "run-off-round");
        assert_eq!(w.check(&round)["reason"], "head_moved");
    }

    #[test]
    fn validation_only_round_refuses_invalid_sources_and_checkouts() {
        let w = World::new();
        let first = w.head();
        w.stamp("valid");
        w.commit("fix.txt");
        let approved = w.head();
        w.stamp("equal");
        let sibling = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &first, "-m", "sibling"],
        );
        let stamp: Value =
            serde_json::from_slice(&fs::read(w.round_path("valid")).unwrap()).unwrap();
        for (id, issue, base) in [
            ("sibling", "issue-8", sibling.as_str()),
            ("other-issue", "issue-9", first.as_str()),
        ] {
            let mut fixture = stamp.clone();
            fixture["round_id"] = json!(id);
            fixture["issue"] = json!(issue);
            fixture["base_sha"] = json!(base);
            fs::write(w.round_path(id), fixture.to_string()).unwrap();
        }
        let cases = [
            (
                "missing",
                approved.as_str(),
                "repair parser",
                "round-missing",
            ),
            ("new", &approved, "repair parser", "validation-only-source"),
            ("other-issue", &approved, "repair parser", "round-schema"),
            (
                "valid",
                &approved,
                "different item",
                "validation-only-source",
            ),
            ("valid", &first, "repair parser", "validation-only-head"),
            ("equal", &approved, "repair parser", "validation-only-base"),
            (
                "sibling",
                &approved,
                "repair parser",
                "validation-only-base",
            ),
        ];
        for (source, head, item, key) in cases {
            let args = [
                "--item",
                "1",
                item,
                "app.txt CLI input",
                "--validation-only-from",
                source,
                head,
            ];
            refused(&w.call(&["round", "stamp"], "new", &args), key);
            assert!(!w.round_path("new").exists(), "{source} {head}");
        }
        fs::write(w.wt.join("uncommitted.txt"), "pending").unwrap();
        refused(
            &w.call(
                &["round", "stamp"],
                "new",
                &[
                    "--item",
                    "1",
                    "repair parser",
                    "app.txt CLI input",
                    "--validation-only-from",
                    "valid",
                    &approved,
                ],
            ),
            "validation-only-head",
        );
        assert!(!w.round_path("new").exists());
    }

    #[test]
    fn a_replacement_round_binds_its_changed_run_from_a_validated_ancestor() {
        let w = World::new();
        w.with_origin();
        let merge_base = w.head();
        w.commit("code.rs");
        let earlier = w.head();
        let earlier_run = w.range_run("earlier", &merge_base);
        fs::write(earlier_run.join("paths"), "code.rs\n").unwrap();
        let earlier_stage = World::ledger_stage(&earlier_run);
        let sibling = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &merge_base, "-m", "side"],
        );

        w.commit("notes.md");
        let round = w.begin_with(&json!({
            "op": "begin-round", "kind": "dev",
            "exception": {"by": "overseer", "id": "retained-fix", "excused": ["lint"]}
        }));
        w.stamp(&round);
        let run = w.range_run("changed", &earlier);
        let newer = w.range_run("newer", &earlier);
        // Validation classifies the range as docs-only and runs the range
        // command because the branch also contains code.
        for run in [&run, &newer] {
            fs::write(run.join("paths"), "notes.md\n").unwrap();
            w.record_start(run, "docs-only=true");
        }
        let off_line = w.range_run("off-line", &sibling);
        let wrong_tree = w.range_run("wrong-tree", &earlier);
        let earlier_tree = git(&w.wt, &["rev-parse", &format!("{earlier}^{{tree}}")]);
        w.record_start(&wrong_tree, &format!("tree={earlier_tree}"));

        let mut cited = World::ledger_stage(&run);
        let later = earlier_stage["end"].as_u64().unwrap() + 1;
        cited["round_id"] = json!(round);
        cited["start"] = json!(later);
        cited["end"] = json!(later + 1);
        let mut unrelated = cited.clone();
        unrelated["round_id"] = json!("r1");
        let mut unfinished_prior = earlier_stage.clone();
        unfinished_prior["end"] = json!(later + 1);
        let same_round_stage = |run: &Path| {
            let mut stage = World::ledger_stage(run);
            for key in ["round_id", "start", "end"] {
                stage[key] = cited[key].clone();
            }
            stage
        };
        let mut newer = same_round_stage(&newer);
        newer["start"] = json!(later + 2);
        newer["end"] = json!(later + 3);
        let before = w.doc();
        let ledger = |stages: &[&Value]| {
            let mut doc = before.clone();
            doc["stages"]
                .as_array_mut()
                .unwrap()
                .extend(stages.iter().map(|stage| (*stage).clone()));
            fs::write(w.item(), doc.to_string()).unwrap();
        };
        for (run, stages) in [
            (&run, vec![&cited]),
            (&run, vec![&unfinished_prior, &cited]),
            (&run, vec![&earlier_stage]),
            (&run, vec![&earlier_stage, &unrelated]),
            (
                &off_line,
                vec![&earlier_stage, &same_round_stage(&off_line)],
            ),
            (
                &wrong_tree,
                vec![&earlier_stage, &same_round_stage(&wrong_tree)],
            ),
            (&run, vec![&earlier_stage, &cited, &newer]),
        ] {
            ledger(&stages);
            refused(&w.range_write(&round, run), "run-off-round");
        }

        ledger(&[&earlier_stage, &cited]);
        let receipt = result(&w.range_write(&round, &run));
        let check = w.check(&round);
        assert_eq!(check["verdict"], "accept", "{check}");
        assert_eq!(check["path"], receipt["path"]);
    }

    /// A fix round rebased twice by plain `git rebase`, so no rebase map
    /// records where it began, binds the cited range pass from the receipt
    /// commit's merge base with `origin/main`.
    #[test]
    fn a_range_run_from_the_merge_base_binds_a_round_rebased_without_a_map() {
        let w = World::new();
        w.with_origin();
        w.commit("first.txt");
        let round_base = w.head();
        w.stamp("r1");
        for path in ["up1.txt", "up2.txt"] {
            w.upstream(path);
            git(&w.wt, &["rebase", "-q", "origin/main"]);
        }
        let rebased_first = w.head();
        w.commit("fix.txt");
        let head = w.head();
        let contains = program("git")
            .arg("-C")
            .arg(&w.wt)
            .args(["merge-base", "--is-ancestor", &round_base, &head])
            .status()
            .unwrap();
        assert_eq!(contains.code(), Some(1), "the rebases moved the round base");
        let merge_base = git(&w.wt, &["merge-base", &head, "origin/main"]);
        let run = w.range_run("merge-base", &merge_base);

        // Beside an uncited pass from the merge base, a cited run from
        // another base binds nothing.
        let before = w.doc();
        let mut doc = before.clone();
        let uncited = w.range_run("uncited", &merge_base);
        doc["stages"]
            .as_array_mut()
            .unwrap()
            .push(World::ledger_stage(&uncited));
        fs::write(w.item(), doc.to_string()).unwrap();
        let off_base = w.range_run("off-base", &rebased_first);
        refused(&w.range_write("r1", &off_base), "run-off-round");
        fs::write(w.item(), before.to_string()).unwrap();

        // A local base branch names no merge base to bind from, though its
        // merge base here is the run's.
        let tracking = git(&w.wt, &["rev-parse", "refs/remotes/origin/main"]);
        git(&w.wt, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(git(&w.wt, &["merge-base", &head, "main"]), merge_base);
        refused(&w.range_write("r1", &run), "run-off-round");
        git(
            &w.wt,
            &["update-ref", "refs/remotes/origin/main", &tracking],
        );
        assert!(!w.receipt_path("r1").exists());

        let written = result(&w.range_write("r1", &run));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(written["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt["commit"], head);
        assert_eq!(receipt["validate"], "pass");
    }

    #[test]
    fn a_range_run_from_the_privately_mapped_round_base_binds_without_a_prior_pass() {
        let w = World::new();
        w.with_origin();
        w.commit("round-base.txt");
        let round_base = w.head();
        w.stamp("r1");
        w.commit("restack.txt");
        let old_child = w.head();
        w.upstream("upstream.txt");
        git(&w.wt, &["rebase", "-q", "origin/main"]);
        let child = w.head();
        let mapped = git(&w.wt, &["rev-parse", "HEAD^"]);
        let merge_base = git(&w.wt, &["rev-parse", "origin/main"]);
        assert_ne!(mapped, merge_base);
        w.commit("fix.txt");

        let run = w.range_run("mapped", &mapped);
        let from_child = w.range_run("child", &child);
        let map = w.wt.join(git(
            &w.wt,
            &["rev-parse", "--git-path", "kendex-rebase-map"],
        ));
        refused(&w.range_write("r1", &run), "run-off-round");
        let entry = format!("rebase-map: {round_base} {mapped}\n");
        for invalid_boundary in [
            entry.clone(),
            format!("rebase-hop:\n{entry}rebase-map: {old_child} {mapped}\n"),
        ] {
            fs::write(&map, invalid_boundary).unwrap();
            refused(&w.range_write("r1", &run), "run-off-round");
        }
        // The restack records this hop in git while the fix round is open.
        let private_map = format!("rebase-hop:\n{entry}rebase-map: {old_child} {child}\n");
        fs::write(&map, &private_map).unwrap();
        refused(&w.range_write("r1", &from_child), "run-off-round");

        let write_and_check = || {
            let written = result(&w.range_write("r1", &run));
            let check = w.check("r1");
            assert_eq!(check["verdict"], "accept", "{check}");
            assert_eq!(check["path"], written["path"]);
            PathBuf::from(written["path"].as_str().unwrap())
        };
        // The ad-hoc range run has a run directory and no ledger row.
        // Remove its receipt so the admitted attempts start with a fresh path.
        let unadmitted = write_and_check();
        fs::remove_file(unadmitted).unwrap();

        // Two admitted attempts stand for the same tree. The later one's
        // coverage starts at the merge base, so it wins receipt selection
        // even though it cannot prove the tree from the mapped boundary.
        let later = w.range_run("later", &merge_base);
        w.record_start(&later, "start=2");
        let mut doc = w.doc();
        let stages = doc["stages"].as_array_mut().unwrap();
        stages.push(World::ledger_stage(&run));
        let current = doc.clone();
        doc["stages"]
            .as_array_mut()
            .unwrap()
            .push(World::ledger_stage(&later));
        fs::write(w.item(), doc.to_string()).unwrap();
        refused(&w.range_write("r1", &run), "run-off-round");

        fs::write(w.item(), current.to_string()).unwrap();
        write_and_check();
        assert_eq!(fs::read_to_string(&map).unwrap(), private_map);
        assert!(w.doc().get("rebase_map").is_none());
    }

    #[test]
    fn a_changed_run_binds_to_a_range_pass_on_the_rounds_rebased_line() {
        let w = World::new();
        w.with_origin();
        w.commit("round-base.txt");
        let round_base = w.head();
        w.stamp("r1");
        w.upstream("upstream.txt");
        git(&w.wt, &["rebase", "-q", "origin/main"]);
        let mapped_base = w.head();
        let merge_base = git(&w.wt, &["rev-parse", "origin/main"]);
        w.commit("restack.txt");
        let restacked = w.head();
        // The same committed tree on a sibling makes a usable proof by
        // tree, but cannot make that sibling part of the round's line.
        let sibling = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &mapped_base, "-m", "side"],
        );
        let mut prior = World::ledger_stage(&w.range_run("restack", &merge_base));
        prior["round_id"] = Value::Null;
        prior["reason"] = json!("restack");
        let before = w.doc();
        let ledger = |mapped: bool, stages: &[&Value]| {
            let mut doc = before.clone();
            if mapped {
                doc["rebase_map"] = json!({round_base.as_str(): mapped_base.as_str()});
            }
            doc["stages"]
                .as_array_mut()
                .unwrap()
                .extend(stages.iter().map(|s| (*s).clone()));
            fs::write(w.item(), doc.to_string()).unwrap();
        };

        w.commit("fix.txt");
        let changed = w.range_run("changed", &restacked);
        let off_line = w.range_run("off-line", &sibling);
        let newer = w.range_run("newer", &merge_base);
        w.record_start(&newer, "start=2");
        let newer = World::ledger_stage(&newer);
        let mut red = prior.clone();
        red["run_dir"] = json!(w.wt.join("tmp/dev-validate-red"));
        red["outcome"] = json!("fail");
        let mut docs = prior.clone();
        docs["proof"]["docs_only"] = json!(true);
        for (mapped, stages, run) in [
            (false, vec![&prior], &changed),
            (true, vec![], &changed),
            (true, vec![&prior, &red], &changed),
            (true, vec![&docs], &changed),
            (true, vec![&prior], &off_line),
            (true, vec![&prior, &newer], &changed),
        ] {
            ledger(mapped, &stages);
            refused(&w.range_write("r1", run), "run-off-round");
        }

        ledger(true, &[&prior]);
        let written = result(&w.range_write("r1", &changed));
        let check = w.check("r1");
        assert_eq!(check["verdict"], "accept", "{check}");
        assert_eq!(check["path"], written["path"]);
    }

    /// Base preparation folds the round onto `origin/main`, and the overseer
    /// runs the confined lane's validation from the prepared base: the round
    /// binds that run, and the check accepts its receipt.
    #[test]
    fn an_overseer_range_run_from_the_prepared_base_binds_a_folded_round() {
        let w = World::new();
        w.with_origin();
        w.commit("first.txt");
        let round_base = w.head();
        w.stamp("r1");
        w.upstream("up.txt");
        let prepared_base = git(&w.wt, &["rev-parse", "origin/main"]);
        w.commit("fix.txt");
        let fixed = w.head();
        git(&w.wt, &["rebase", "-q", "origin/main"]);
        git(&w.wt, &["reset", "-q", "--soft", "origin/main"]);
        git(&w.wt, &["commit", "-qm", "fold"]);
        let fold = w.head();
        // The fold's record as base preparation writes it: every folded
        // commit maps to the fold.
        let mut doc = w.doc();
        doc["rebase_map"] = json!({ round_base: fold, fixed: fold });

        // A docs-only snapshot that ran the range command from the prepared
        // base, the only pass at the tree, proves no code.
        let docs = w.range_run("docs", &prepared_base);
        w.record_start(&docs, "docs-only=true");
        doc["stages"]
            .as_array_mut()
            .unwrap()
            .push(World::ledger_stage(&docs));
        fs::write(w.item(), doc.to_string()).unwrap();
        refused(&w.range_write("r1", &docs), "run-off-round");

        // A reuse is cited in place of the overseer's run beside it. The
        // overseer's run reaches the ledger as `record-restack-validation`
        // imports it, naming no round.
        let overseer = w.range_run("overseer", &prepared_base);
        let reused = w.range_run("reused", &prepared_base);
        w.record_start(&reused, &format!("pass-run={}", overseer.display()));
        let mut imported = World::ledger_stage(&overseer);
        imported["round_id"] = Value::Null;
        imported["reason"] = json!("restack");
        let stages = doc["stages"].as_array_mut().unwrap();
        stages.push(World::ledger_stage(&reused));
        stages.push(imported);
        fs::write(w.item(), doc.to_string()).unwrap();
        refused(&w.range_write("r1", &reused), "run-off-round");

        let written = result(&w.range_write("r1", &overseer));
        // A newer round-less run this round's receipt is not keyed to
        // leaves the selection where it was.
        let mut later = World::ledger_stage(&w.range_run("later", &prepared_base));
        later["round_id"] = Value::Null;
        doc["stages"].as_array_mut().unwrap().push(later);
        fs::write(w.item(), doc.to_string()).unwrap();
        let check = w.check("r1");
        assert_eq!(check["reason"], "valid", "{check}");
        assert_eq!(check["verdict"], "accept");
        assert_eq!(check["path"], written["path"]);
    }

    /// Base preparation rebases the branch and then folds it, so no commit in
    /// HEAD's history marks where the round began: the check reads from the
    /// round base's image before the fold, through the item record and
    /// through the worktree's map, while the fold is HEAD and after one more
    /// commit. A protected file the round added or restored without
    /// authority stays unattributed, an authorized one checks valid, and one
    /// an earlier round left standing is not the round's.
    #[test]
    fn a_folded_round_reads_its_protected_additions_from_its_start() {
        struct Row {
            case: &'static str,
            before: fn(&World),
            work: &'static str,
            in_fold_parent: bool,
            unauthorized: &'static str,
        }
        let rows = [
            Row {
                case: "an addition",
                before: |_| {},
                work: "tools/new",
                in_fold_parent: false,
                unauthorized: "additions_unattributable",
            },
            Row {
                case: "a restoration of a file the branch deleted",
                before: |w| {
                    git(&w.wt, &["rm", "-q", "tools/kept"]);
                    git(&w.wt, &["commit", "-qm", "drop"]);
                },
                work: "tools/kept",
                in_fold_parent: true,
                unauthorized: "additions_unattributable",
            },
            Row {
                case: "an earlier round's addition",
                before: |w| w.commit("tools/earlier"),
                work: "fix.txt",
                in_fold_parent: false,
                unauthorized: "valid",
            },
        ];
        for row in rows {
            let w = World::new();
            w.with_origin();
            w.upstream("tools/kept");
            git(&w.wt, &["rebase", "-q", "origin/main"]);
            w.commit("first.txt");
            (row.before)(&w);
            w.stamp("r1");
            result(&w.call(
                &["round", "stamp"],
                "adds",
                &["--item", "1", "repair", "app CLI", "--adds", row.work],
            ));
            w.upstream("up.txt");
            w.commit(row.work);
            let commits = |range: &str| -> Vec<String> {
                git(&w.wt, &["rev-list", "--reverse", range])
                    .lines()
                    .map(str::to_owned)
                    .collect()
            };
            let branch = commits("origin/main..HEAD");
            git(&w.wt, &["rebase", "-q", "origin/main"]);
            let rebased = commits("origin/main..HEAD");
            git(&w.wt, &["reset", "-q", "--soft", "origin/main"]);
            git(&w.wt, &["commit", "-qm", "fold"]);
            let fold = w.head();
            let parent = git(&w.wt, &["ls-tree", "--name-only", "HEAD^", row.work]);
            assert_eq!(!parent.is_empty(), row.in_fold_parent, "{}", row.case);
            let hops = [
                branch.iter().zip(&rebased).collect::<Vec<_>>(),
                rebased.iter().map(|c| (c, &fold)).collect(),
            ];
            let mut record = serde_json::Map::new();
            let mut text = String::new();
            for hop in &hops {
                text.push_str("rebase-hop:\n");
                for (old, new) in hop {
                    record.insert((*old).clone(), json!(new));
                    text.push_str(&format!("rebase-map: {old} {new}\n"));
                }
            }
            let map = PathBuf::from(git(
                &w.wt,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "kendex-rebase-map",
                ],
            ));
            let unmapped = w.doc();
            let mut mapped = unmapped.clone();
            mapped["rebase_map"] = Value::Object(record);
            for later in [None, Some("after.txt")] {
                if let Some(path) = later {
                    w.commit(path);
                }
                w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
                w.plant_receipt("adds", &w.failing_receipt("adds", "fix"));
                for source in ["item record", "worktree map"] {
                    if source == "item record" {
                        fs::write(w.item(), mapped.to_string()).unwrap();
                    } else {
                        fs::write(w.item(), unmapped.to_string()).unwrap();
                        fs::write(&map, &text).unwrap();
                    }
                    let at = format!("{} via {source} after {later:?}", row.case);
                    assert_eq!(w.check("r1")["reason"], row.unauthorized, "{at}");
                    assert_eq!(w.check("adds")["reason"], "valid", "{at}");
                }
                fs::remove_file(&map).unwrap();
            }
        }
    }

    /// A fix round's red run over staged work keeps its result against the
    /// tree that ran, with no commit between, while a pass still proves only
    /// the committed tree.
    #[test]
    fn a_failing_run_over_staged_work_binds_with_its_tree_and_a_staged_pass_does_not() {
        let w = World::new();
        w.stamp("r1");
        fs::write(w.wt.join("app.txt"), "staged\n").unwrap();
        git(&w.wt, &["add", "app.txt"]);
        let staged = git(&w.wt, &["write-tree"]);
        let run = |name: &str, exit: u8| {
            let dir = w.finished_run(name, "full");
            fs::write(
                dir.join("exit"),
                format!("guard-exit={exit} at=2026-01-01T00:00:01Z\n"),
            )
            .unwrap();
            w.record_start(&dir, &format!("tree={staged}"));
            dir
        };
        let write = |validate: &str, dir: &Path| {
            let dir = dir.to_str().unwrap();
            w.write(
                "r1",
                "fix",
                validate,
                &["--validate-run-dir", dir, "--item", "1", "Applied", "x"],
            )
        };
        refused(&write("pass", &run("staged-pass", 0)), "run-off-round");
        let written = result(&write("FAILING: lint", &run("staged-red", 1)));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(written["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt["validate_tree"], staged.as_str());
        assert_eq!(receipt["commit"], w.head());
        assert_ne!(staged, w.tree());
    }

    /// A push consumes the worktree's map into the item record's
    /// `rebase_map`: the round base then projects through the recorded
    /// hops, each followed until one the work contains, and a base no hop
    /// maps still binds nothing.
    #[test]
    fn a_consumed_map_projects_the_round_base_from_the_item_record() {
        let w = World::new();
        w.commit("old.txt");
        let old = w.head();
        w.stamp("r1");
        git(&w.wt, &["switch", "-qc", "replacement", "main"]);
        let main = w.head();
        let side = git(
            &w.wt,
            &["commit-tree", &w.tree(), "-p", &main, "-m", "side"],
        );
        w.commit("new.txt");
        let new = w.head();
        w.commit("tools/new");
        let head = w.head();
        w.plant_receipt("r1", &w.failing_receipt("r1", "fix"));
        let recorded = |map: Value| {
            let mut doc = w.doc();
            doc["rebase_map"] = map;
            fs::write(w.item(), doc.to_string()).unwrap();
        };
        recorded(json!({ side.as_str(): new.as_str() }));
        assert_eq!(w.check("r1")["reason"], "additions_unattributable");
        refused(&w.bound_pass("r1", "unmapped", &head), "run-off-round");
        recorded(json!({ old: side, side: new }));
        assert_eq!(w.check("r1")["reason"], "unapproved_additions");
        result(&w.bound_pass("r1", "mapped", &head));
    }

    #[test]
    fn receipt_cost_and_findings_are_recorded_once_even_when_another_gate_retries() {
        let w = World::new();
        w.stamp("r1");
        w.commit("tools/new");
        let mut value = w.failing_receipt("r1", "fix");
        value["validate_mode"] = json!("full");
        value["validate_time"] = json!({"started_at":"2026-01-01T00:00:00Z","ended_at":"2026-01-01T00:00:01Z","seconds":1});
        w.plant_receipt("r1", &value);
        assert_eq!(w.check("r1")["reason"], "unapproved_additions");
        let before = w.doc();
        assert_eq!(before["stages"][0]["kind"], "fix");
        assert!(before["stages"][0]["end"].is_null());
        assert_eq!(before["validate_rounds"][0]["seconds"], 1);
        assert_eq!(before["finding_occurrences"]["records"][0]["check"], "lint");
        w.check("r1");
        assert_eq!(w.doc(), before);
        let state = w.item();
        let lock = state.with_file_name("workflow-state-issue-8.json.lock");
        if lock.exists() {
            fs::remove_file(&lock).unwrap();
        }
        fs::set_permissions(
            state.parent().unwrap(),
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o555),
        )
        .unwrap();
        let out = w.call(
            &["dev-return", "check"],
            "r1",
            &["--expect-items-from-round"],
        );
        fs::set_permissions(
            state.parent().unwrap(),
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .unwrap();
        let answer = result(&out);
        assert_eq!(answer["reason"], "unapproved_additions");
        assert!(answer["record_warning"].is_string());
    }

    /// Each check a `FAILING:` list names is its own finding record, and an
    /// exception excuses it by that name. A list the writer cannot store
    /// name by name refuses unwritten: a text split by a semicolon would
    /// store two failed checks as one, and the list form takes
    /// `--validate FAILING` with at least one name an exception could hold.
    #[test]
    fn a_failing_list_records_each_named_check_and_an_unstorable_list_is_refused() {
        let w = World::new();
        w.stamp("r1");
        let items = ["--item", "1", "Applied", "x"];
        // (validate, the --failing names)
        let refusals: [(&str, &[&str]); 4] = [
            ("FAILING: lint; unit", &[]),
            ("FAILING: lint", &["lint"]),
            ("FAILING", &[]),
            ("FAILING", &[" lint"]),
        ];
        for (validate, names) in refusals {
            let mut args: Vec<&str> = names.iter().flat_map(|n| ["--failing", *n]).collect();
            args.extend(items);
            refused(&w.write("r1", "fix", validate, &args), "invalid-validate");
            assert!(!w.receipt_path("r1").exists(), "{validate} {names:?}");
        }
        result(&w.write("r1", "fix", "FAILING: lint, unit", &items));
        w.check("r1");
        let records = w.doc()["finding_occurrences"]["records"].clone();
        let checks: Vec<&Value> = records
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["check"])
            .collect();
        assert_eq!(checks, [&json!("lint"), &json!("unit")], "{records}");
    }

    #[test]
    fn the_text_entries_answer_plainly_and_read_a_leading_hyphen_as_a_value() {
        let w = World::new();
        w.stamp("r1");
        let out = w.call(
            &["dev-return", "--text", "check"],
            "r1",
            &["--expect-items-from-round"],
        );
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["verdict"], "wait");
        // A value that begins with a hyphen is prose, not a flag.
        let out = w.call(
            &["round", "--text", "stamp"],
            "dash",
            &["--item", "1", "- the parser drops input", "- CLI input"],
        );
        assert!(out.status.success(), "{}", stderr(&out));
        let round: Value = serde_json::from_str(
            &fs::read_to_string(String::from_utf8_lossy(&out.stdout).trim()).unwrap(),
        )
        .unwrap();
        assert_eq!(round["items"][0]["text"], "- the parser drops input");
        let head = w.head();
        let out = w.call(
            &["dev-return", "--text", "write"],
            "dash",
            &[
                "--kind",
                "fix",
                "--branch",
                "work",
                "--commit",
                &head,
                "--validate",
                "FAILING: lint",
                "--validate-note",
                "-y caveat",
                "--summary",
                "-x summary",
                "--no-summary",
                "--item",
                "1",
                "Skipped",
                "-- not reproducible",
            ],
        );
        assert!(out.status.success(), "{}", stderr(&out));
        let receipt: Value = serde_json::from_str(
            &fs::read_to_string(String::from_utf8_lossy(&out.stdout).trim()).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["items"][0]["reasoning"], "-- not reproducible");
        assert_eq!(receipt["summary"], "-x summary");
        assert_eq!(receipt["validate_note"], "-y caveat");
    }

    #[test]
    fn the_receipt_reads_the_real_byte_ceiling_probe_and_keeps_an_unread_probe_unknown() {
        let w = World::new();
        fs::create_dir_all(w.wt.join(".agents/skills")).unwrap();
        std::os::unix::fs::symlink(
            scripts()
                .join("../../commit-guards")
                .canonicalize()
                .unwrap(),
            w.wt.join(".agents/skills/commit-guards"),
        )
        .unwrap();
        fs::write(w.wt.join("asset.bin"), vec![0u8; 950]).unwrap();
        git(&w.wt, &["add", "asset.bin"]);
        git(&w.wt, &["commit", "-qm", "asset"]);
        let args = [
            "dev-return",
            "write",
            "--worktree",
            w.wt.to_str().unwrap(),
            "--issue",
            "issue-8",
            "--round-id",
            "asset",
            "--kind",
            "implement",
            "--branch",
            "work",
            "--commit",
            &w.head(),
            "--validate",
            "FAILING: test",
            "--near-ceiling-base",
            "main",
        ];
        let answer = result(
            &w.command()
                .env("COMMIT_GUARDS_BYTE_CEILING_KB", "1")
                .args(args)
                .output()
                .unwrap(),
        );
        let value: Value =
            serde_json::from_str(&fs::read_to_string(answer["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(value["baseline_lines"], 1);
        assert!(
            value["near_ceiling"][0]
                .as_str()
                .unwrap()
                .starts_with("byte-ceiling: near-ceiling=asset.bin:950:1024:")
        );
        let mut bad_args = args;
        bad_args[7] = "bad-probe";
        let answer = result(
            &w.command()
                .env("COMMIT_GUARDS_BYTE_CEILING_KB", "invalid")
                .args(bad_args)
                .output()
                .unwrap(),
        );
        let value: Value =
            serde_json::from_str(&fs::read_to_string(answer["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert!(value["near_ceiling"].is_null());
        assert!(
            value["near_ceiling_error"]
                .as_str()
                .unwrap()
                .starts_with("byte-ceiling exit 2: "),
            "{value}"
        );
        // Each receipt records what the lane answered, or why it has no answer.
        let probe = |w: &World, round: &str, extra: &[&str], env: &[(&str, &str)]| {
            let head = w.head();
            let out = w
                .command()
                .env("COMMIT_GUARDS_BYTE_CEILING_KB", "1")
                .envs(env.iter().copied())
                .args(["dev-return", "write"])
                .args(w.identity(round))
                .args(["--kind", "implement", "--branch", "work", "--commit", &head])
                .args(["--validate", "FAILING: test"])
                .args(extra)
                .output()
                .unwrap();
            let answer = result(&out);
            let value: Value = serde_json::from_str(
                &fs::read_to_string(answer["path"].as_str().unwrap()).unwrap(),
            )
            .unwrap();
            (
                value["near_ceiling"].clone(),
                value["near_ceiling_error"].clone(),
            )
        };
        let base = ["--near-ceiling-base", "main"];
        let (near, _) = probe(&w, "one", &base, &[]);
        assert_eq!(near.as_array().unwrap().len(), 1, "{near}");
        fs::write(w.wt.join("big.bin"), vec![0u8; 2000]).unwrap();
        git(&w.wt, &["add", "big.bin"]);
        git(&w.wt, &["commit", "-qm", "big"]);
        let (near, error) = probe(&w, "over", &base, &[]);
        assert!(error.is_null(), "{error}");
        assert!(
            near[0]
                .as_str()
                .unwrap()
                .starts_with("byte-ceiling: near-ceiling=asset.bin:"),
            "{near}"
        );
        let w = World::new();
        assert_eq!(
            probe(&w, "unprobed", &[], &[]),
            (
                Value::Null,
                json!("byte-ceiling not probed: no --near-ceiling-base")
            )
        );
        assert_eq!(probe(&w, "absent", &base, &[]), (json!([]), Value::Null));
        let skills = w.wt.join(".agents/skills");
        fs::create_dir_all(&skills).unwrap();
        std::os::unix::fs::symlink(w.root.join("gone"), skills.join("commit-guards")).unwrap();
        assert_eq!(
            probe(&w, "broken", &base, &[]),
            (
                Value::Null,
                json!(format!(
                    "byte-ceiling broken link: {}",
                    skills.join("commit-guards").display()
                ))
            )
        );
        fs::remove_file(skills.join("commit-guards")).unwrap();
        let lane = skills.join("commit-guards/scripts/byte-ceiling");
        fs::create_dir_all(lane.parent().unwrap()).unwrap();
        fs::write(&lane, "#!/bin/sh\n").unwrap();
        let unexecutable = (
            Value::Null,
            json!(format!("byte-ceiling not executable: {}", lane.display())),
        );
        assert_eq!(probe(&w, "plain", &base, &[]), unexecutable);
        fs::remove_file(&lane).unwrap();
        std::os::unix::fs::symlink(w.root.join("gone"), &lane).unwrap();
        assert_eq!(probe(&w, "dangling", &base, &[]), unexecutable);
        // A baseline the shared measurement cannot read refuses the receipt.
        let head = w.head();
        refused(
            &w.command()
                .env("WORKTREE_DEFAULT_BRANCH", "absent")
                .args(["dev-return", "write"])
                .args(w.identity("unmeasured"))
                .args(["--kind", "implement", "--branch", "work", "--commit", &head])
                .args(["--validate", "FAILING: test"])
                .output()
                .unwrap(),
            "baseline-read",
        );
    }

    #[test]
    fn recovery_discards_a_return_before_the_last_delegation_marker() {
        let w = World::new();
        w.stamp("r1");
        let file = w.transcript(
            "r1",
            "| 1 | Applied | parser fixed |\nCommits: none\nValidate: FAILING: lint",
            "claude",
        );
        let mut transcript = fs::read_to_string(&file).unwrap();
        transcript.push('\n');
        transcript.push_str(
            &json!({"message":{"role":"user","content":"Round ID: r1\nReplacement instruction"}})
                .to_string(),
        );
        fs::write(&file, transcript).unwrap();
        let answer = result(&w.call(
            &["round", "recover"],
            "r1",
            &["--transcript", file.to_str().unwrap()],
        ));
        assert_eq!(answer["reason"], "no-report");
        assert!(!w.receipt_path("r1").exists());
    }

    #[test]
    fn recovery_redelegates_without_a_report_and_keeps_dirty_work() {
        let w = World::new();
        w.stamp("r1");
        let pending_edit = "unfinished fix\n";
        fs::write(w.wt.join("app.txt"), pending_edit).unwrap();
        let mut leftover = Owned(
            program("sleep")
                .current_dir(&w.wt)
                .arg("600")
                .spawn()
                .unwrap(),
        );
        let transcript = w.root.join("transcript.jsonl");
        let progress = format!(
            "{}\n{}\n",
            json!({"message":{"role":"user","content":"Round ID: r1"}}),
            json!({"message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{"command":"sleep 30"}}]}})
        );
        fs::write(&transcript, &progress).unwrap();
        w.assert_watchdog_wait("r1", &["--expect-items-from-round"]);
        assert!(leftover.0.try_wait().unwrap().is_none());

        let out = w.call(
            &["round", "recover"],
            "r1",
            &["--transcript", transcript.to_str().unwrap()],
        );
        assert_eq!(out.status.code(), Some(3));
        let answer = result(&out);
        assert_eq!(answer["state"], "redelegate", "{answer}");
        assert_eq!(answer["reason"], "no-report");
        assert_ne!(answer["round_id"], "r1");
        assert_eq!(w.doc()["dev_round_id"], answer["round_id"]);
        assert!(!w.receipt_path("r1").exists());
        assert_eq!(fs::read_to_string(&transcript).unwrap(), progress);
        assert_eq!(
            fs::read_to_string(w.wt.join("app.txt")).unwrap(),
            pending_edit
        );
        assert_eq!(git(&w.wt, &["diff", "--name-only"]), "app.txt");
        assert!(leftover.0.try_wait().unwrap().is_none());
    }

    #[test]
    fn recovery_waits_on_a_real_running_validation_and_stops_it_before_replacement() {
        let w = World::new();
        let hold = w.root.join("hold");
        let ready = w.root.join("ready");
        assert!(program("mkfifo").arg(&hold).status().unwrap().success());
        let started=result(&w.command().env("ARTIFACT_HOLD",&hold).env("ARTIFACT_READY",&ready).env("DEV_VALIDATE_CMD","printf ready > \"$ARTIFACT_READY\"; exec 9<>\"$ARTIFACT_HOLD\"; read -r -t 30 -u 9 release").args(["validate","start","--item","issue-8","--round","r1","--base","main","--mode","full","--poll","1"]).output().unwrap());
        let run = Validation(&w, started["run_dir"].as_str().unwrap().to_owned());
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !ready.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "validation did not reach its barrier"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        w.assert_watchdog_wait("r1", &[]);
        let out = w.call(&["round", "recover"], "r1", &[]);
        assert_eq!(out.status.code(), Some(4));
        assert_eq!(result(&out)["state"], "round-live");
        let answer = result(&w.call(&["round", "recover"], "r1", &["--directive-unconfirmed"]));
        assert_eq!(answer["state"], "redelegate");
        assert_eq!(answer["reason"], "directive-unconfirmed");
        // The run was ended through its stage's stop before the replacement
        // was minted: the stop recorded, the stage closed `stopped`.
        let doc = w.doc();
        let stage = doc["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["run_dir"] == run.1)
            .unwrap()
            .clone();
        assert!(stage["stop"].is_object(), "{stage}");
        assert!(stage["end"].is_u64(), "{stage}");
        assert_eq!(stage["outcome"], "stopped", "{stage}");
        assert_ne!(doc["dev_round_id"], "r1");
        assert!(doc["recovery_round_id"].is_null());
    }

    #[test]
    fn a_missing_receipt_wait_ends_at_its_budget_on_the_injected_clock() {
        if !support::isolated_row(
            "dev_artifacts::a_missing_receipt_wait_ends_at_its_budget_on_the_injected_clock",
        ) {
            return;
        }
        let w = World::new();
        let flags = Flags {
            state_dir: Some(w.state.clone()),
            private_env: false,
        };
        let roots = Roots {
            project: w.wt.clone(),
            common: w.wt.clone(),
        };
        let settings = settings::load(&roots, &[], &flags).unwrap();
        let request = CheckReturn {
            file: None,
            worktree: Some(w.wt.clone()),
            issue: Some("issue-8".into()),
            round_id: Some("r1".into()),
            expect_items: None,
            expect_items_from_round: false,
            wait: 3,
            interval: 2,
        };
        let clock = Arc::new(support::FakeClock::new());
        let c = clock.clone();
        let thread = std::thread::spawn(move || receipt::check(&settings, &request, &*c).unwrap());
        clock.await_sleepers(1);
        clock.pass(Duration::from_secs(2));
        clock.release(Duration::from_secs(1));
        let answer = thread.join().unwrap();
        assert_eq!(answer.value["verdict"], "wait");
        assert_eq!(clock.elapsed(), Duration::from_secs(3));
        // A receipt that is there answers at once, whatever the budget left.
        w.plant_receipt("r1", &w.failing_receipt("r1", "implement"));
        let settings = settings::load(&roots, &[], &flags).unwrap();
        let request = CheckReturn {
            file: None,
            worktree: Some(w.wt.clone()),
            issue: Some("issue-8".into()),
            round_id: Some("r1".into()),
            expect_items: None,
            expect_items_from_round: false,
            wait: 3,
            interval: 2,
        };
        let clock = Arc::new(support::FakeClock::new());
        let c = clock.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(receipt::check(&settings, &request, &*c).unwrap());
        });
        let answer = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("a present receipt answers without waiting");
        assert_eq!(answer.value["reason"], "valid");
        assert_eq!(clock.elapsed(), Duration::ZERO);
    }

    /// The item's sentence that lets a round end with no change, as the
    /// worker quotes it from the description.
    const PERMIT: &str = "If no change is needed, record the comparison on the item and make no commit, test or pull request.";

    impl World {
        /// A Linear item keyed `key` whose round `r1` was delegated at the
        /// current HEAD, and, where `body` is given, the tracker's GraphQL
        /// answer for it with that description.
        fn linear_item(&self, key: &str, body: Option<&str>) {
            fs::write(
                support::item_record(&self.state, key),
                json!({"worktree": self.wt, "branch": "work", "dev_round_id": "r1",
                       "pre_delegate_sha": self.head(),
                       "stages": [{"kind": "dev", "round_id": "r1", "start": 1, "end": null}]})
                .to_string(),
            )
            .unwrap();
            let items = self.root.join("items");
            fs::create_dir_all(&items).unwrap();
            if let Some(body) = body {
                let node = json!({"issue": {
                    "id": format!("uuid-{key}"), "identifier": key, "title": key,
                    "description": body, "state": {"name": "In Progress", "type": "started"},
                    "parent": null, "labels": {"nodes": []}, "children": {"nodes": []},
                    "relations": {"nodes": []}, "inverseRelations": {"nodes": []},
                }});
                fs::write(items.join(format!("{key}.json")), node.to_string()).unwrap();
            }
        }
        /// The command with the tracker CLI as the linear package's item
        /// read, its real bundle formatter over the planted answers, and
        /// `gh` as the GitHub item's fake (`gh-issue`) over the same
        /// directory.
        fn tracked(&self) -> Command {
            let mut command = self.command();
            command
                .env(
                    "OVERSEE_WATCH_TRACKER",
                    fixtures().join("linear-items/linear.sh"),
                )
                .env("LINEAR_ITEMS_DIR", self.root.join("items"))
                .env(
                    "LINEAR_FORMATTERS",
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../linear/scripts/lib/formatters.sh"),
                )
                .env("LINEAR_FAKE_LOG", self.root.join("linear.log"))
                .env(
                    "PATH",
                    support::tool_path(&[fixtures().join("gh-issue").as_path()]),
                )
                .env("GH_ISSUES_DIR", self.root.join("items"))
                .env("GH_FAKE_LOG", self.root.join("gh.log"));
            command
        }
        /// The GitHub issue 8 of `o/r`, the world's own item, delegated at
        /// the current HEAD, its description `body`; the checkout's origin
        /// names the repository where `origin` holds.
        fn github_item(&self, body: &str, origin: bool) {
            self.linear_item("issue-8", None);
            fs::write(
                self.root.join("items/8.json"),
                json!({"body": body, "labels": []}).to_string(),
            )
            .unwrap();
            if origin {
                git(
                    &self.wt,
                    &["remote", "add", "origin", "https://github.com/o/r.git"],
                );
            }
        }
        /// `op accept-result` of round `r1` of issue 8 with `outcome`,
        /// naming `summary` as its summary file where given, under `gh`
        /// as the GitHub item's fake with `env` added.
        fn accept_github(
            &self,
            outcome: &str,
            summary: Option<&Path>,
            env: &[(&str, &str)],
        ) -> Output {
            let mut request = json!({"op": "accept-result", "round_id": "r1", "outcome": outcome});
            if let Some(summary) = summary {
                request["summary_file"] = json!(summary);
            }
            let mut command = self.tracked();
            command.args([
                "op",
                "--item",
                "issue-8",
                "--request-json",
                &request.to_string(),
            ]);
            command.envs(env.iter().copied());
            command.output().unwrap()
        }
        /// The fake `gh`'s calls, one argument line each.
        fn gh_calls(&self) -> Vec<String> {
            fs::read_to_string(self.root.join("gh.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
        /// The comments the fake `gh` holds on issue 8, as GitHub answered
        /// their posts.
        fn issue_comments(&self) -> Vec<Value> {
            fs::read_to_string(self.root.join("items/8.comments"))
                .unwrap_or_default()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
        /// `dev-return --text write` of round `r1` of `key` at HEAD, its
        /// comparison as the summary, quoting `clause`.
        fn no_change(
            &self,
            key: &str,
            kind: &str,
            validate: &str,
            clause: &str,
            extra: &[&str],
        ) -> Output {
            let summary = self.wt.join(format!("tmp/completion-summary-{key}.md"));
            fs::write(
                &summary,
                "## Completion Summary\n\nThe comparison found the two equal.\n",
            )
            .unwrap();
            self.tracked()
                .args(["dev-return", "--text", "write", "--worktree"])
                .arg(&self.wt)
                .args(["--issue", key, "--round-id", "r1", "--kind", kind])
                .args(["--branch", "work", "--commit", &self.head()])
                .args(["--validate", validate, "--no-change", clause])
                .args(["--no-labels", "--summary-file"])
                .arg(&summary)
                .args(extra)
                .output()
                .unwrap()
        }
    }

    /// A round whose item permits ending with no change ends on its own:
    /// the receipt names the unmoved HEAD, the comparison and no check, the
    /// check answers `no-change`, and the round's close records that word.
    /// The defect: such a round could write no accepting receipt, so it
    /// ended only by asking its overseer.
    #[test]
    fn a_permitted_no_change_round_is_written_checked_and_closed_with_that_word() {
        let w = World::new();
        w.linear_item(
            "KEN-9",
            Some(
                "Compare the two.\n\nIf no change is needed, record the comparison on the item\nand make no commit, test or pull request.\n",
            ),
        );
        // The static provider marker alone leaves a mirror on the usual
        // route when there is no approved checklist.
        fs::write(w.wt.join(".git/lane-host-item"), "KEN-9").unwrap();
        let head = w.head();
        let out = w.no_change("KEN-9", "implement", "not-run", PERMIT, &[]);
        assert!(out.status.success(), "{}", stderr(&out));
        let receipt: Value = serde_json::from_str(
            &fs::read_to_string(w.wt.join("tmp/dev-return-KEN-9-r1.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["validate"], "not-run");
        assert_eq!(receipt["validate_mode"], Value::Null);
        assert_eq!(receipt["validate_time"], Value::Null);
        assert_eq!(receipt["commit"], head.as_str());
        assert_eq!(receipt["no_change"], PERMIT);
        let check = |w: &World| {
            result(
                &w.command()
                    .args(["dev-return", "check", "--worktree"])
                    .arg(&w.wt)
                    .args(["--issue", "KEN-9", "--round-id", "r1"])
                    .output()
                    .unwrap(),
            )
        };
        let answer = check(&w);
        assert_eq!(answer["verdict"], "no-change", "{answer}");
        assert_eq!(answer["ok"], true);
        assert_eq!(answer["validate"], "not-run");
        assert_eq!(answer["no_change"], PERMIT);
        let request = write(
            &w.root,
            "close.json",
            r#"{"op": "accept-result", "round_id": "r1", "outcome": "no-change"}"#,
        );
        let closed = result(
            &w.command()
                .args(["op", "--item", "KEN-9", "--request"])
                .arg(&request)
                .output()
                .unwrap(),
        );
        assert_eq!(closed["report"]["outcome"], "no-change", "{closed}");
        let state: Value = serde_json::from_str(
            &fs::read_to_string(support::item_record(&w.state, "KEN-9")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["stages"][0]["kind"], "implement");
        assert_eq!(state["stages"][0]["outcome"], "no-change");
        assert!(state.get("validate_rounds").is_none(), "{state}");
        // A commit after the receipt moves the HEAD it named: the answer
        // that ends the item no longer holds.
        w.commit("app.txt");
        let answer = check(&w);
        assert_eq!(answer["verdict"], "retry");
        assert_eq!(answer["reason"], "head_moved");
    }

    /// A round that should have changed something cannot end as one that
    /// needed none: the item's text without the quoted sentence, a HEAD
    /// moved since the delegation, a dirty tree, a run or record beside the
    /// receipt, a fix round and an item the tracker did not answer each
    /// refuse with their key and write no receipt.
    #[test]
    fn a_no_change_receipt_is_refused_without_the_items_permission_beside_a_move_a_run_or_dirt() {
        let permitting = format!("Compare the two.\n\n{PERMIT}\n");
        let nothing: fn(&World) = |_| {};
        let moved: fn(&World) = |w| w.commit("app.txt");
        let dirty: fn(&World) = |w| fs::write(w.wt.join("stray.txt"), "stray\n").unwrap();
        // (key, the tracker's description, kind, validate, extra flags, the
        // world's change before the write, the refusal key)
        type Case<'a> = (
            &'a str,
            Option<&'a str>,
            &'a str,
            &'a str,
            &'a [&'a str],
            fn(&World),
            &'a str,
        );
        let cases: [Case<'_>; 7] = [
            (
                "KEN-9",
                Some("Compare the two and land the fix.\n"),
                "implement",
                "not-run",
                &[],
                nothing,
                "no-change-unpermitted",
            ),
            (
                "KEN-9",
                Some(&permitting),
                "implement",
                "not-run",
                &[],
                moved,
                "no-change-moved",
            ),
            (
                "KEN-9",
                Some(&permitting),
                "implement",
                "not-run",
                &[],
                dirty,
                "no-change-dirty",
            ),
            (
                "KEN-9",
                Some(&permitting),
                "implement",
                "pass",
                &[],
                nothing,
                "no-change-run",
            ),
            (
                "KEN-9",
                Some(&permitting),
                "implement",
                "not-run",
                &["--validate-record", "/nonexistent/record"],
                nothing,
                "no-change-run",
            ),
            (
                "KEN-9",
                Some(&permitting),
                "fix",
                "not-run",
                &[],
                nothing,
                "no-change-kind",
            ),
            (
                "KEN-9",
                None,
                "implement",
                "not-run",
                &[],
                nothing,
                "item-unread",
            ),
        ];
        for (key, body, kind, validate, extra, setup, want) in cases {
            let w = World::new();
            w.linear_item(key, body);
            setup(&w);
            let out = w.no_change(key, kind, validate, PERMIT, extra);
            assert_eq!(out.status.code(), Some(2), "{want}: {}", stderr(&out));
            assert!(
                stderr(&out).starts_with(&format!("dev-return: {want} ")),
                "{want}: {}",
                stderr(&out)
            );
            let receipts: Vec<_> = fs::read_dir(w.wt.join("tmp"))
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with("dev-return-"))
                .collect();
            assert!(receipts.is_empty(), "{want}: {receipts:?}");
        }
    }

    #[test]
    fn hosted_approved_no_change_requires_fleet_proof_and_reconciles_a_lost_close_reply() {
        const KEY: &str = "KEN-9";
        let controller = World::new();
        let mut hosted = World::new();
        hosted.state = hosted.wt.join("tmp");
        let body = format!("**Location**: `app.txt`\n\n{PERMIT}\n");
        const BRANCH: &str = "ken-9";
        hosted.linear_item(KEY, Some("Use the synced description for tracker state."));
        let marker = hosted.wt.join(".git/lane-host-item");
        fs::write(&marker, KEY).unwrap();
        let scope = hosted
            .wt
            .join(format!("tmp/approved-triage-scope-{KEY}.json"));
        fs::write(
            &scope,
            json!({"uuid": "uuid-KEN-9", "body": body}).to_string(),
        )
        .unwrap();
        let written = hosted.no_change(KEY, "implement", "not-run", PERMIT, &[]);
        assert!(written.status.success(), "{}", stderr(&written));

        let host_path = support::item_record(&hosted.state, KEY);
        git(&hosted.wt, &["branch", "-m", BRANCH]);
        let mut open = object(&host_path);
        open.insert("dev_round_attempt".to_owned(), json!("attempt-1"));
        fs::write(&host_path, Value::Object(open.clone()).to_string()).unwrap();
        let controller_path = support::item_record(&controller.state, KEY);
        let accepts = |mode: Value, round: &str| {
            json!({"op":"accept-result","round_id":round,"outcome":"no-change",
                   "end":{"hosted_no_change": mode}})
        };
        let worker_on_attempt = |attempt: &str, request: &Value| {
            let request = write(&hosted.root, "accept-request.json", &request.to_string());
            hosted
                .tracked()
                .args(["op", "--item", KEY, "--request"])
                .arg(request)
                .env("KENDEX_LANE_ATTEMPT", attempt)
                .output()
                .unwrap()
        };
        let worker_op = |request: &Value| worker_on_attempt("attempt-1", request);
        let raw = worker_op(&json!({"op":"accept-result","round_id":"r1","outcome":"no-change"}));
        refused(&raw, "hosted-no-change-controller-required");
        fs::remove_file(&marker).unwrap();
        refused(
            &worker_op(&json!({"op":"accept-result","round_id":"r1","outcome":"no-change"})),
            "hosted-no-change-controller-required",
        );
        fs::write(&marker, KEY).unwrap();
        let fabricated = worker_op(&accepts(
            json!({"mode": "inspect-local", "worktree": hosted.wt,
            "controller_approved": true}),
            "r1",
        ));
        assert!(!fabricated.status.success());
        assert!(object(&host_path)["stages"][0]["end"].is_null());
        let receipt_path = hosted.wt.join("tmp/dev-return-KEN-9-r1.json");
        let mut receipt = Value::Object(object(&receipt_path));
        receipt["summary"] = json!("The comparison found the two equal.");
        receipt["branch"] = json!(BRANCH);
        fs::write(&receipt_path, receipt.to_string()).unwrap();
        // Removing the candidate file cannot turn an unread fleet approval
        // into a controller-approved result.
        fs::remove_file(scope).unwrap();
        let ordinary =
            worker_op(&json!({"op":"accept-result","round_id":"r1","outcome":"no-change"}));
        assert_eq!(result(&ordinary)["report"]["outcome"], "no-change");
        fs::write(&host_path, Value::Object(open.clone()).to_string()).unwrap();

        let ssh = controller.root.join("ssh");
        support::write_executable(
            &ssh,
            r#"#!/bin/bash
while [[ "$1" != -- ]]; do shift; done
shift 2
exec bash -c "$1"
"#,
        );
        let hosted_scripts = hosted.wt.join(".agents/skills");
        for package in ["orch", "worktree"] {
            let dir = hosted_scripts.join(package);
            fs::remove_file(&dir).unwrap();
            fs::create_dir_all(dir.join("scripts")).unwrap();
        }
        support::write_executable(
            &hosted_scripts.join("worktree/scripts/worktree"),
            r#"#!/bin/bash
test "$1" = path || exit 1
pwd -P
"#,
        );
        // Drop one reply after the actual hosted runtime commits it.
        support::write_executable(
            &hosted_scripts.join("orch/scripts/orch-runtime"),
            r#"#!/bin/bash
set -euo pipefail
request=$(cat)
printf '%s\n' 'settings-skipped: fixture notice' >&2
reply=$(printf '%s' "$request" | "$HOST_BINARY" --no-private-env "$@") || {
    status=$?
    printf '%s\n' "$reply"
    exit "$status"
}
if [[ -f "$LOSE_REPLY" ]] && jq -e '.end.hosted_no_change.mode == "close-local"' <<< "$request" >/dev/null; then
    rm -- "$LOSE_REPLY"
    exit 255
fi
if [[ -f "${BAD_READBACK:-}" ]] && jq -e '.result.report.state == "inspected" and .result.report.end != null' <<< "$reply" >/dev/null; then
    case "$(< "$BAD_READBACK")" in
        end) jq '.result.report.end += 1' <<< "$reply" ;;
        proof) jq '.result.report.proof.round_id = "other-round"' <<< "$reply" ;;
        *) exit 2 ;;
    esac
    exit
fi
printf '%s\n' "$reply"
"#,
        );
        let inventory = write(&controller.root, "inventory.json", &json!([{
            "repo": "o/r", "item": KEY, "target": "fixture", "clone": hosted.wt, "account": "/fixture",
        }]).to_string());
        let provider = scripts().join("lane-host-ssh");
        let fleet =
            orch_runtime::state::item_path(&controller.state, orch_runtime::state::FLEET_KEY);
        let launch_intent = |id: &str| {
            json!({
                "id": id, "op": "launch-session", "target": KEY,
                "created_at": "2026-12-04T00:00:00Z", "outcome": "confirmed"
            })
        };
        let mut state = json!({"lanes": [{
            "item": KEY, "tracker": "linear", "status": "running", "repo": "o/r",
            "host": provider, "mail_root": hosted.wt, "mail_root_confirmed": true,
            "launch_attempt": "attempt-1", "session_since": "2026-12-04T00:00:00Z"
        }], "intents": [launch_intent("attempt-1")]});
        fs::write(&fleet, state.to_string()).unwrap();

        let tracker = controller.root.join("linear");
        support::write_executable(
            &tracker,
            r#"#!/bin/bash
set -euo pipefail
if [[ "$1" == issues && "$2" == get && "$3" == KEN-9 ]]; then
    if [[ "${4:-}" == --approved-triage-file ]]; then
        if [[ -f "$REFUSE_APPROVED" ]]; then
            printf '%s\n' '{"error":"approved-triage-binding-unverified"}' >&2
            exit 1
        fi
        jq -e '.uuid == "uuid-KEN-9" and .ask == "ask-1" and .answer == "answer-1"' "$5" >/dev/null
    fi
    printf '%s\n' '{"uuid":"uuid-KEN-9","description":"If no change is needed, record the comparison on the item and make no commit, test or pull request."}'
elif [[ "$1 $2" == 'comments bulk-list' ]]; then
    [[ "$3" == KEN-9 && "$4" == --format=safe ]]
    jq '{ "KEN-9": . }' "$TRACKER_COMMENT"
elif [[ "$1 $2" == 'comments create' ]]; then
    [[ "$6" == --no-attribution && "$7" == --id ]]
    reply=$("$COMMENTS" "${@:1:5}")
    reply=$(jq --arg id "$8" '.data.comment.id = $id' <<< "$reply")
    jq --argjson reply "$reply" '. + [$reply.data.comment + {created_at: "2026-12-04T00:00:00Z", bot_actor_id: "verifier", user_id: ""}]' \
        "$TRACKER_COMMENT" > "$TRACKER_COMMENT.next"
    mv -- "$TRACKER_COMMENT.next" "$TRACKER_COMMENT"
    printf '%s\n' "$reply"
elif [[ "$1 $2 $3" == 'issues complete KEN-9' ]]; then
    [[ "$4" == --approved-triage-file && "$6" == --done-when-met && "$7" == 1 && "$8" == --evidence-file ]]
    jq -e '.uuid == "uuid-KEN-9" and .verification.actor == "verifier"' "$5" >/dev/null
    id=$(jq -er '[.[] | select(.bot_actor_id == "verifier")][0].id' "$TRACKER_COMMENT")
    grep -Fx "1: Comparison met the box (Completion Summary $id)" "$9" >/dev/null
    printf '%s\n' 'complete KEN-9' >> "$LINEAR_LOG"
    printf '%s\n' '{"success":true,"identifier":"KEN-9","action":"completed","state":"Done"}'
else
    exec "$COMMENTS" "$@"
fi
"#,
        );
        let transport_loss = controller.root.join("lose-reply");
        let bad_readback = controller.root.join("bad-readback");
        let refuse_approved = controller.root.join("refuse-approved");
        let log = controller.root.join("tracker.log");
        let comment_path = write(
            &controller.root,
            "posted-comment.json",
            &json!([{
                "id": "worker-summary",
                "created_at": "2026-12-04T01:00:00Z",
                "user_id": "worker",
                "bot_actor_id": null,
                "body": "## Completion Summary\n\nThe comparison found the two equal.\n\n![capture](https://example.test/capture.png)"
            }, {
                "id": "worker-exact-body",
                "created_at": "2026-12-04T02:00:00Z",
                "user_id": "worker",
                "bot_actor_id": null,
                "body": "## Completion Summary\n\nThe comparison found the two equal."
            }]).to_string(),
        );
        let baseline = hosted.head();
        let default_tip = write(&controller.root, "default-tip", &baseline);
        let published_tip = controller.root.join("published-tip");
        let default_ancestor = controller.root.join("default-ancestor");
        support::write_executable(
            &controller.root.join("gh"),
            r#"#!/bin/bash
set -euo pipefail
[[ "$1" == api ]]
case "$2" in
repos/o/r) printf '%s\n' '{"default_branch":"main"}' ;;
repos/o/r/branches/main) jq -n --arg sha "$(< "$DEFAULT_TIP")" '{commit:{sha:$sha}}' ;;
repos/o/r/compare/*)
    if [[ -f "$DEFAULT_ANCESTOR" && "$2" == "repos/o/r/compare/$(< "$DEFAULT_ANCESTOR")...$(< "$DEFAULT_TIP")" ]]; then
        printf '%s\n' '{"status":"ahead"}'
    else
        printf '%s\n' '{"status":"diverged"}'
    fi
    ;;
repos/o/r/branches/ken-9)
    if [[ -f "$PUBLISHED_TIP" ]]; then
        jq -n --arg sha "$(< "$PUBLISHED_TIP")" '{commit:{sha:$sha}}'
    else
        printf '%s\n' 'gh: Not Found (HTTP 404)' >&2
        exit 1
    fi
    ;;
*) exit 2 ;;
esac
"#,
        );
        let control = |request: Value| {
            let request = write(
                &controller.root,
                "accept-request.json",
                &request.to_string(),
            );
            controller
                .command()
                .args(["op", "--item", KEY, "--request"])
                .arg(request)
                .env("PATH", support::tool_path(&[&controller.root]))
                .env("OVERSEE_WATCH_TRACKER", &tracker)
                .env("LANE_HOST_SSH_INVENTORY", &inventory)
                .env("HOST_BINARY", support::binary())
                .env("LOSE_REPLY", &transport_loss)
                .env("BAD_READBACK", &bad_readback)
                .env("REFUSE_APPROVED", &refuse_approved)
                .env("DEFAULT_TIP", &default_tip)
                .env("PUBLISHED_TIP", &published_tip)
                .env("DEFAULT_ANCESTOR", &default_ancestor)
                .env("COMMENTS", fixtures().join("linear-comments/linear.sh"))
                .env("LINEAR_LOG", &log)
                .env("TRACKER_COMMENT", &comment_path)
                .output()
                .unwrap()
        };
        let verify = accepts(json!({"mode": "verify"}), "r1");
        refused(
            &control(verify.clone()),
            "hosted-no-change-authority-unread",
        );
        assert!(object(&host_path)["stages"][0]["end"].is_null());
        assert!(!controller_path.exists());
        let complete = |commit: &str| {
            accepts(
                json!({
                    "mode": "complete", "commit": commit, "evidence": {"1": "Comparison met the box"}
                }),
                "r1",
            )
        };
        let inspect_local = accepts(json!({"mode":"inspect-local", "worktree": hosted.wt}), "r1");
        let initial = result(&worker_op(&inspect_local));
        let candidate = write(
            &controller.root,
            "candidate.json",
            &initial["report"]["proof"].to_string(),
        );
        let hosted_call = program("bash")
            .args(["-c", "exec \"$@\" < \"$CANDIDATE\"", "host-call"])
            .arg(&provider)
            .args([
                "no-change-round",
                "close",
                "--item",
                KEY,
                "--repo",
                "o/r",
                "--worktree",
            ])
            .arg(&hosted.wt)
            .args(["--round-id", "r1"])
            .env("PATH", support::tool_path(&[&controller.root]))
            .env("LANE_HOST_SSH_INVENTORY", &inventory)
            .env("HOST_BINARY", support::binary())
            .env("LOSE_REPLY", &transport_loss)
            .env("CANDIDATE", candidate)
            .output()
            .unwrap();
        assert_eq!(result(&hosted_call)["report"]["state"], "closed");
        refused(
            &control(complete(&baseline)),
            "hosted-no-change-confirmation-required",
        );
        refused(
            &worker_op(&complete(&baseline)),
            "hosted-no-change-lane-unread",
        );
        assert!(
            !log.exists(),
            "the provisional stage triggered a tracker call"
        );
        fs::write(&host_path, Value::Object(open.clone()).to_string()).unwrap();

        state["triage_decisions"][KEY] = json!({
            "phase": "verified", "uuid": "wrong-uuid", "launch": {
                "kind": "approved", "body": body, "ask": "ask-1", "answer": "answer-1",
                "repo": "o/r", "number": 8,
                "verification": {"actor": "verifier", "kind": "bot", "digest": "a".repeat(64)}
            }
        });
        fs::write(&fleet, state.to_string()).unwrap();
        refused(
            &control(verify.clone()),
            "hosted-no-change-delegation-unread",
        );
        let bind = accepts(json!({"mode":"bind"}), "r1");
        refused(&control(bind.clone()), "hosted-no-change-identity-mismatch");
        state["triage_decisions"][KEY]["uuid"] = json!("uuid-KEN-9");
        fs::write(&fleet, state.to_string()).unwrap();
        let wrong_round = control(accepts(json!({"mode":"bind"}), "foreign-round"));
        refused(&wrong_round, "hosted-no-change-provider-refused");
        assert!(
            reply(&wrong_round)["refusal"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|field| {
                    field[0] == "cause"
                        && field[1].as_str().is_some_and(|cause| {
                            cause.starts_with("hosted-no-change-round-mismatch")
                        })
                })
        );
        // A no-landing close records Stopped while retaining the launch
        // identity and mail root when its sandbox stays on the host.
        let mut stopped = state.clone();
        stopped["lanes"][0]["status"] = json!("stopped");
        fs::write(&fleet, stopped.to_string()).unwrap();
        refused(&control(bind.clone()), "hosted-no-change-launch-inactive");
        assert_eq!(Value::Object(object(&fleet)), stopped);
        fs::write(&fleet, state.to_string()).unwrap();
        let bound = result(&control(bind.clone()));
        assert_eq!(bound["report"]["delegation"]["commit"], baseline);
        state = Value::Object(object(&fleet));
        state["triage_decisions"][KEY]["uuid"] = json!("wrong-uuid");
        fs::write(&fleet, state.to_string()).unwrap();
        refused(&control(bind.clone()), "hosted-no-change-identity-mismatch");
        state = Value::Object(object(&fleet));
        state["triage_decisions"][KEY]["uuid"] = json!("uuid-KEN-9");
        fs::write(&fleet, state.to_string()).unwrap();
        fs::write(&refuse_approved, "").unwrap();
        refused(
            &control(verify.clone()),
            "hosted-no-change-authority-unread",
        );
        fs::remove_file(&refuse_approved).unwrap();
        state["triage_decisions"][KEY]["launch"]["body"] =
            json!("The approved scope needs a patch.");
        fs::write(&fleet, state.to_string()).unwrap();
        refused(&control(verify.clone()), "no-change-unpermitted");
        state["triage_decisions"][KEY]["launch"]["body"] = json!(body);
        fs::write(&fleet, state.to_string()).unwrap();

        hosted.commit("app.txt");
        let moved = hosted.head();
        let mut rebased = open.clone();
        rebased.insert("pre_delegate_sha".to_owned(), json!(moved));
        fs::write(&host_path, Value::Object(rebased).to_string()).unwrap();
        let mut moved_receipt = receipt.clone();
        moved_receipt["commit"] = json!(moved);
        fs::write(&receipt_path, moved_receipt.to_string()).unwrap();
        assert_eq!(
            result(&worker_op(&inspect_local))["report"]["proof"]["commit"],
            moved
        );
        assert_eq!(result(&control(bind.clone())), bound);
        refused(
            &control(verify.clone()),
            "hosted-no-change-delegation-mismatch",
        );
        assert!(object(&host_path)["stages"][0]["end"].is_null());
        git(&hosted.wt, &["reset", "--hard", &baseline]);
        fs::write(&host_path, Value::Object(open).to_string()).unwrap();
        fs::write(&receipt_path, receipt.to_string()).unwrap();

        let verified = result(&control(verify));
        assert_eq!(verified["report"]["state"], "verified");
        assert_eq!(verified["report"]["proof"]["commit"], hosted.head());
        let request = accepts(
            json!({"mode":"accept", "proof": verified["report"]["proof"]}),
            "r1",
        );
        let mut wrong_head = request.clone();
        wrong_head["end"]["hosted_no_change"]["proof"]["commit"] = json!("0".repeat(40));
        refused(&control(wrong_head), "hosted-no-change-proof-changed");
        let mut replacement = receipt.clone();
        replacement["summary"] = json!("A different comparison.");
        fs::write(&receipt_path, replacement.to_string()).unwrap();
        let close_local = accepts(
            json!({
                "mode": "close-local", "worktree": hosted.wt, "proof": verified["report"]["proof"],
            }),
            "r1",
        );
        refused(&worker_op(&close_local), "hosted-no-change-proof-changed");
        assert!(object(&host_path)["stages"][0]["end"].is_null());
        fs::write(&receipt_path, receipt.to_string()).unwrap();
        assert!(!controller_path.exists());
        fs::write(&transport_loss, "").unwrap();
        refused(&control(request.clone()), "hosted-no-change-unconfirmed");
        let closed = object(&host_path);
        assert_eq!(closed["stages"][0]["outcome"], "no-change");
        refused(
            &control(complete(&baseline)),
            "hosted-no-change-confirmation-required",
        );
        assert!(!controller_path.exists());

        let current_launch = Value::Object(object(&fleet));
        let mut changed_owner = current_launch.clone();
        changed_owner["lanes"][0]["repo"] = json!("o/other");
        fs::write(&fleet, changed_owner.to_string()).unwrap();
        refused(&control(request.clone()), "hosted-no-change-owner-changed");

        let mut changed_scope = current_launch.clone();
        changed_scope["triage_decisions"][KEY]["launch"]["verification"]["digest"] =
            json!("b".repeat(64));
        fs::write(&fleet, changed_scope.to_string()).unwrap();
        refused(&control(request.clone()), "hosted-no-change-scope-changed");
        refused(&control(bind.clone()), "hosted-no-change-scope-changed");
        fs::write(&fleet, current_launch.to_string()).unwrap();

        let mut changed_proof = receipt.clone();
        changed_proof["summary"] = json!("Different evidence after the lost close.");
        fs::write(&receipt_path, changed_proof.to_string()).unwrap();
        refused(
            &control(accepts(json!({"mode":"verify"}), "r1")),
            "hosted-no-change-proof-changed",
        );
        fs::write(&receipt_path, receipt.to_string()).unwrap();

        fs::remove_file(&receipt_path).unwrap();
        refused(
            &control(request.clone()),
            "hosted-no-change-provider-refused",
        );
        fs::write(&receipt_path, receipt.to_string()).unwrap();

        // A new directory at the same location can have the same content,
        // owner marker, round and HEAD. It is still a different sandbox.
        let retained = hosted.root.join("retained-worktree");
        fs::rename(&hosted.wt, &retained).unwrap();
        let copied = program("cp")
            .arg("-pR")
            .arg(&retained)
            .arg(&hosted.wt)
            .output()
            .unwrap();
        assert!(copied.status.success(), "{}", stderr(&copied));
        refused(
            &control(request.clone()),
            "hosted-no-change-sandbox-changed",
        );
        assert_eq!(Value::Object(object(&fleet)), current_launch);
        fs::remove_dir_all(&hosted.wt).unwrap();
        fs::rename(retained, &hosted.wt).unwrap();

        assert_eq!(result(&control(bind.clone())), bound);
        let accepted = result(&control(request.clone()));
        let completion = &accepted["report"]["completion"];
        assert_eq!(accepted["report"]["state"], "accepted");
        assert_eq!(
            accepted["report"]["summary"]["posted"], "created",
            "{accepted}"
        );
        assert_eq!(completion["end"], closed["stages"][0]["end"]);
        assert_eq!(completion["commit"], hosted.head());
        let summary_id = accepted["report"]["summary"]["id"].as_str().unwrap();
        assert_ne!(summary_id, "worker-summary");
        assert_ne!(summary_id, "worker-exact-body");
        assert_eq!(
            object(&fleet)["lanes"][0]["hosted_no_change"]["confirmed"]["summary_id"],
            summary_id
        );
        let repeated = result(&control(request.clone()));
        assert_eq!(repeated, accepted);
        let comments = fs::read_to_string(&comment_path).unwrap();
        let mut listed: Value = serde_json::from_str(&comments).unwrap();
        let posted = listed
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|comment| comment["id"] == summary_id)
            .unwrap();
        assert_eq!(posted["bot_actor_id"], "verifier");
        assert_eq!(
            posted["body"].as_str().unwrap().trim_end(),
            "## Completion Summary\n\nThe comparison found the two equal."
        );
        posted["bot_actor_id"] = Value::Null;
        posted["user_id"] = json!("worker");
        fs::write(&comment_path, listed.to_string()).unwrap();
        refused(
            &control(complete(&baseline)),
            "hosted-no-change-summary-unconfirmed",
        );
        fs::write(&comment_path, &comments).unwrap();

        // Recover a live controller post whose reply never reached the
        // stored confirmation. Its reserved ID survived the interruption.
        let mut confirming = Value::Object(object(&fleet));
        confirming["lanes"][0]["hosted_no_change"]["confirmed"]["summary"] = Value::Null;
        fs::write(&fleet, confirming.to_string()).unwrap();
        let recovered = result(&control(request));
        assert_eq!(recovered, accepted);
        assert_eq!(fs::read_to_string(&comment_path).unwrap(), comments);
        refused(
            &control(complete(&"0".repeat(40))),
            "hosted-no-change-confirmation-required",
        );
        let current_launch = Value::Object(object(&fleet));
        let mut stopped = current_launch.clone();
        stopped["lanes"][0]["status"] = json!("stopped");
        fs::write(&fleet, stopped.to_string()).unwrap();
        refused(
            &control(complete(&baseline)),
            "hosted-no-change-launch-inactive",
        );
        assert!(!fs::read_to_string(&log).unwrap().contains("complete KEN-9"));
        let mut relaunched = current_launch.clone();
        relaunched["lanes"][0]["launch_attempt"] = json!("attempt-2");
        relaunched["intents"]
            .as_array_mut()
            .unwrap()
            .push(launch_intent("attempt-2"));
        fs::write(&fleet, relaunched.to_string()).unwrap();
        refused(&control(complete(&baseline)), "hosted-no-change-relaunch");
        fs::write(&fleet, current_launch.to_string()).unwrap();
        let mut changed_end = Value::Object(closed.clone());
        changed_end["stages"][0]["end"] = json!(completion["end"].as_u64().unwrap() + 1);
        fs::write(&host_path, changed_end.to_string()).unwrap();
        refused(
            &control(complete(&baseline)),
            "hosted-no-change-proof-changed",
        );
        fs::write(&host_path, Value::Object(closed.clone()).to_string()).unwrap();
        let complete_reply = result(&control(complete(&baseline)));
        assert_eq!(complete_reply["report"]["state"], "completed");
        assert_eq!(complete_reply["report"]["completion"], *completion);
        assert_eq!(complete_reply["report"]["tracker"]["state"], "Done");
        assert!(!controller_path.exists());
        assert_eq!(object(&host_path), closed);
        let tracker_calls = fs::read_to_string(&log).unwrap();
        assert_eq!(tracker_calls.matches("comments create ").count(), 1);
        assert!(!tracker_calls.contains("comments update "));
        assert_eq!(tracker_calls.matches("complete KEN-9").count(), 1);

        let checkpoint = result(&worker_op(&json!({
            "op": "begin-round", "kind": "dev", "checkpoint_base": baseline,
        })));
        refused(
            &control(accepts(
                json!({"mode":"bind"}),
                checkpoint["report"]["round_id"].as_str().unwrap(),
            )),
            "hosted-no-change-provider-refused",
        );
        let mark_delegated = json!({"op":"record-round","step":"delegated","round":"dev"});
        assert!(worker_op(&mark_delegated).status.success());

        let next = result(&worker_op(&json!({"op": "begin-round", "kind": "dev"})));
        let next_round = next["report"]["round_id"].as_str().unwrap();
        let next_bind = accepts(json!({"mode":"bind"}), next_round);
        result(&control(next_bind.clone()));
        let before_delegate = Value::Object(object(&fleet));
        let mut successor = before_delegate.clone();
        successor["lanes"][0]["launch_attempt"] = json!("attempt-2");
        let mut retained = launch_intent("attempt-2");
        retained["kept_mail_root"] = json!(hosted.wt);
        successor["intents"].as_array_mut().unwrap().push(retained);
        fs::write(&fleet, successor.to_string()).unwrap();
        refused(&control(next_bind), "hosted-no-change-relaunch");
        fs::write(&fleet, before_delegate.to_string()).unwrap();
        assert!(worker_op(&mark_delegated).status.success());
        // A global delegation timestamp can equal the replacement's start.
        // Force it ahead so the fixture cannot pass by crossing a second.
        let mut delegated = Value::Object(object(&host_path));
        delegated["dev_delegated_at"] = json!(u64::MAX);
        fs::write(&host_path, delegated.to_string()).unwrap();
        let recovered = hosted
            .tracked()
            .args(["round", "recover", "--worktree"])
            .arg(&hosted.wt)
            .args([
                "--issue",
                KEY,
                "--round-id",
                next_round,
                "--directive-unconfirmed",
            ])
            .env("KENDEX_LANE_ATTEMPT", "attempt-1")
            .output()
            .unwrap();
        let recovered = result(&recovered);
        assert_eq!(recovered["state"], "redelegate");
        let replacement_round = recovered["round_id"].as_str().unwrap();
        assert!(!object(&host_path).contains_key("dev_delegated_at"));
        fs::write(hosted.wt.join("app.txt"), "Interrupted local edit\n").unwrap();
        refused(
            &control(accepts(json!({"mode":"bind"}), replacement_round)),
            "hosted-no-change-provider-refused",
        );
        git(&hosted.wt, &["restore", "--", "app.txt"]);
        let replacement_bound =
            result(&control(accepts(json!({"mode":"bind"}), replacement_round)));
        assert_eq!(
            replacement_bound["report"]["delegation"]["round_id"],
            replacement_round
        );
        assert_eq!(
            replacement_bound["report"]["delegation"]["commit"],
            baseline
        );
        assert!(worker_op(&mark_delegated).status.success());
        let mut replacement_receipt = receipt;
        replacement_receipt["round_id"] = json!(replacement_round);
        fs::write(
            hosted
                .wt
                .join(format!("tmp/dev-return-{KEY}-{replacement_round}.json")),
            replacement_receipt.to_string(),
        )
        .unwrap();
        let ready = result(&control(accepts(
            json!({"mode":"verify"}),
            replacement_round,
        )));
        assert_eq!(ready["report"]["state"], "verified");
        let standing = Value::Object(object(&host_path));
        // A hosted account can present the previous token again. The fleet
        // still owns the newer delegation and remembers the retired token.
        let mut stale = Value::Object(closed);
        stale["stages"][0]["end"] = Value::Null;
        stale["stages"][0]["outcome"] = Value::Null;
        stale["stages"][0]["start"] = json!(u64::MAX);
        fs::write(&host_path, stale.to_string()).unwrap();
        refused(&control(bind), "hosted-no-change-delegation-stale");
        assert_eq!(
            object(&fleet)["lanes"][0]["hosted_no_change"]["delegation"]["round_id"],
            replacement_round
        );
        fs::write(&host_path, standing.to_string()).unwrap();

        // Rebase the retained checkout before the first binding on a new
        // attempt. An undelegated token minted by the predecessor stays
        // ineligible even when the controller has never seen it.
        let begin = json!({"op":"begin-round","kind":"dev"});
        let old = result(&worker_op(&begin));
        let old_round = old["report"]["round_id"].as_str().unwrap();
        git(&hosted.wt, &["switch", "--quiet", "main"]);
        hosted.commit("app.txt");
        git(&hosted.wt, &["switch", "--quiet", BRANCH]);
        git(&hosted.wt, &["rebase", "main"]);
        let rebased = hosted.head();
        assert_ne!(rebased, baseline);
        let old_host = Value::Object(object(&host_path));
        assert_eq!(old_host["dev_round_attempt"], "attempt-1");
        assert_eq!(old_host["pre_delegate_sha"], baseline);
        assert!(
            !hosted
                .wt
                .join(format!("tmp/dev-return-{KEY}-{old_round}.json"))
                .exists()
        );

        let mut relaunched = Value::Object(object(&fleet));
        relaunched["lanes"][0]["launch_attempt"] = json!("attempt-2");
        let mut retained = launch_intent("attempt-2");
        retained["kept_mail_root"] = json!(hosted.wt);
        relaunched["intents"].as_array_mut().unwrap().push(retained);
        fs::write(&fleet, relaunched.to_string()).unwrap();
        refused(
            &control(accepts(json!({"mode":"verify"}), replacement_round)),
            "hosted-no-change-relaunch",
        );
        relaunched["lanes"][0]
            .as_object_mut()
            .unwrap()
            .remove("hosted_no_change");
        fs::write(&fleet, relaunched.to_string()).unwrap();
        let old_bind = accepts(json!({"mode":"bind"}), old_round);
        // The old token cannot bind after its checkout rebases. The retained
        // workflow starts a whole new delegation from the current base.
        refused(
            &control(old_bind.clone()),
            "hosted-no-change-provider-refused",
        );
        assert_eq!(Value::Object(object(&host_path)), old_host);
        assert_eq!(Value::Object(object(&fleet)), relaunched);

        let mut failed = relaunched.clone();
        failed["lanes"][0]["mail_root_confirmed"] = json!(false);
        failed["intents"].as_array_mut().unwrap().pop();
        failed["intents"]
            .as_array_mut()
            .unwrap()
            .push(launch_intent("attempt-2"));
        fs::write(&fleet, failed.to_string()).unwrap();
        refused(&control(old_bind.clone()), "hosted-no-change-root-unread");
        failed["intents"][1]["outcome"] = json!("failed");
        fs::write(&fleet, failed.to_string()).unwrap();
        refused(&control(old_bind), "hosted-no-change-launch-unread");
        fs::write(&fleet, relaunched.to_string()).unwrap();

        let bind_round = |round: &str| accepts(json!({"mode":"bind"}), round);
        let accept_round = |round: &str, commit: &str| {
            let mut current_receipt = replacement_receipt.clone();
            current_receipt["round_id"] = json!(round);
            current_receipt["commit"] = json!(commit);
            fs::write(
                hosted.wt.join(format!("tmp/dev-return-{KEY}-{round}.json")),
                current_receipt.to_string(),
            )
            .unwrap();
            let proof = result(&control(accepts(json!({"mode":"verify"}), round)));
            accepts(
                json!({"mode":"accept","proof":proof["report"]["proof"]}),
                round,
            )
        };
        result(&worker_on_attempt(
            "attempt-2",
            &json!({"op":"record-round","step":"base","worktree":hosted.wt}),
        ));
        let fresh = result(&worker_on_attempt("attempt-2", &begin));
        let fresh_round = fresh["report"]["round_id"].as_str().unwrap();
        assert_eq!(object(&host_path)["dev_round_attempt"], "attempt-2");
        refused(
            &control(bind_round(fresh_round)),
            "hosted-no-change-head-unpublished",
        );
        assert_eq!(Value::Object(object(&fleet)), relaunched);

        git(&hosted.wt, &["switch", "--quiet", "main"]);
        hosted.commit("default-advanced.txt");
        fs::write(&default_tip, hosted.head()).unwrap();
        fs::write(&default_ancestor, &rebased).unwrap();
        git(&hosted.wt, &["switch", "--quiet", BRANCH]);
        let fresh_bound = result(&control(bind_round(fresh_round)));
        assert_eq!(fresh_bound["report"]["delegation"]["commit"], rebased);
        let fresh_request = accept_round(fresh_round, &rebased);
        fs::write(&transport_loss, "").unwrap();
        refused(
            &control(fresh_request.clone()),
            "hosted-no-change-unconfirmed",
        );
        assert_eq!(
            object(&host_path)["stages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["outcome"],
            "no-change"
        );

        // A successor must mint and settle again even when the stage closed
        // before the prior provider's response went missing.
        let mut successor = Value::Object(object(&fleet));
        successor["lanes"][0]["launch_attempt"] = json!("attempt-3");
        successor["intents"]
            .as_array_mut()
            .unwrap()
            .push(launch_intent("attempt-3"));
        fs::write(&fleet, successor.to_string()).unwrap();
        refused(&control(fresh_request), "hosted-no-change-relaunch");
        hosted.commit("lane-only.txt");
        let successor_head = hosted.head();
        result(&worker_on_attempt(
            "attempt-3",
            &json!({"op":"record-round","step":"base","worktree":hosted.wt}),
        ));
        let next = result(&worker_on_attempt("attempt-3", &begin));
        let next_round = next["report"]["round_id"].as_str().unwrap();
        // The default and item branch diverge after the rebase. A published
        // branch still pointing at the prior head proves nothing for this tip.
        fs::write(&published_tip, &rebased).unwrap();
        refused(
            &control(bind_round(next_round)),
            "hosted-no-change-head-unpublished",
        );
        assert_eq!(Value::Object(object(&fleet)), successor);
        fs::write(&published_tip, &successor_head).unwrap();
        let next_bound = result(&control(bind_round(next_round)));
        assert_eq!(
            next_bound["report"]["delegation"]["launch_attempt"],
            "attempt-3"
        );
        let next_request = accept_round(next_round, &successor_head);
        let before_close = fs::read(&host_path).unwrap();
        let before_close_fleet = fs::read(&fleet).unwrap();
        for corruption in ["end", "proof"] {
            fs::write(&host_path, &before_close).unwrap();
            fs::write(&fleet, &before_close_fleet).unwrap();
            fs::write(&bad_readback, corruption).unwrap();
            refused(
                &control(next_request.clone()),
                "hosted-no-change-close-unconfirmed",
            );
            assert!(object(&fleet)["lanes"][0]["hosted_no_change"]["confirmed"].is_null());
            assert_eq!(fs::read_to_string(&log).unwrap(), tracker_calls);
        }
        fs::remove_file(&bad_readback).unwrap();
        let settled = result(&control(next_request));
        assert_eq!(settled["report"]["completion"]["round_id"], next_round);
        assert_eq!(settled["report"]["completion"]["commit"], successor_head);
        let calls = fs::read_to_string(&log).unwrap();
        assert_eq!(calls.matches("comments create ").count(), 1);
        assert_eq!(calls.matches("complete KEN-9").count(), 1);
    }

    /// An unchanged result on a GitHub issue completes through the issue:
    /// the receipt quotes the issue's own sentence, read from the
    /// repository the checkout names, the check answers `no-change`, and
    /// the acceptance closes the round, posts the comparison on the issue,
    /// records the comment, and then closes the issue as completed. The
    /// defect: such a result was refused `no-change-tracker`, so a GitHub
    /// issue could end only through a fake change.
    #[test]
    fn an_unchanged_result_on_a_github_issue_posts_its_comparison_and_closes_the_issue() {
        let w = World::new();
        w.github_item(&format!("Compare the two.\n\n{PERMIT}\n"), true);
        let out = w.no_change("issue-8", "implement", "not-run", PERMIT, &[]);
        assert!(out.status.success(), "{}", stderr(&out));
        let read = "issue view 8 --repo o/r --json body,labels".to_owned();
        assert!(w.gh_calls().contains(&read), "{:?}", w.gh_calls());
        let answer = result(
            &w.command()
                .args(["dev-return", "check", "--worktree"])
                .arg(&w.wt)
                .args(["--issue", "issue-8", "--round-id", "r1"])
                .output()
                .unwrap(),
        );
        assert_eq!(answer["verdict"], "no-change", "{answer}");
        let summary = w.wt.join("tmp/completion-summary-issue-8.md");
        let closed = result(&w.accept_github("no-change", Some(&summary), &[]));
        let report = &closed["report"];
        assert_eq!(report["outcome"], "no-change", "{closed}");
        assert_eq!(report["closed_now"], true);
        assert_eq!(report["summary"]["posted"], "created", "{closed}");
        assert_eq!(report["summary"]["id"], "7001");
        assert_eq!(
            report["issue"],
            json!({"closed": "completed", "repo": "o/r", "number": 8}),
            "{closed}"
        );
        let comments = w.issue_comments();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["body"], fs::read_to_string(&summary).unwrap());
        let state = w.doc();
        assert_eq!(state["stages"][0]["outcome"], "no-change");
        assert_eq!(state["summary_comment"]["id"], "7001");
        let calls = w.gh_calls();
        let at = |call: &str| calls.iter().position(|c| c == call);
        let post = at("api --method POST repos/o/r/issues/8/comments --input -");
        let close = at("api --method PATCH repos/o/r/issues/8 --input -");
        assert!(
            matches!((post, close), (Some(p), Some(c)) if p < c),
            "{calls:?}"
        );
    }

    /// The issue's close is the acceptance's report, never its condition:
    /// an acceptance naming no comparison sends nothing to GitHub (`held`),
    /// a close GitHub refuses is reported in gh's words while the round
    /// stays closed `no-change`, and a later acceptance closes the issue
    /// with the comparison already on it, posting none again.
    #[test]
    fn a_github_close_held_or_refused_is_reported_and_the_acceptance_stands() {
        let w = World::new();
        w.github_item(&format!("Compare the two.\n\n{PERMIT}\n"), true);
        let out = w.no_change("issue-8", "implement", "not-run", PERMIT, &[]);
        assert!(out.status.success(), "{}", stderr(&out));
        let summary = w.wt.join("tmp/completion-summary-issue-8.md");
        let held = result(&w.accept_github("no-change", None, &[]));
        assert_eq!(held["report"]["closed_now"], true, "{held}");
        assert_eq!(
            held["report"]["issue"],
            json!({"closed": "held", "repo": "o/r", "number": 8, "cause": "summary-unnamed"}),
            "{held}"
        );
        assert!(
            !w.gh_calls().iter().any(|c| c.starts_with("api ")),
            "{:?}",
            w.gh_calls()
        );
        let refused = result(&w.accept_github(
            "no-change",
            Some(&summary),
            &[("GH_ISSUE_CLOSE", "refused")],
        ));
        let report = &refused["report"];
        assert_eq!(report["outcome"], "no-change", "{refused}");
        assert_eq!(report["summary"]["posted"], "created", "{refused}");
        assert_eq!(report["issue"]["closed"], "refused", "{refused}");
        assert!(
            report["issue"]["cause"]
                .as_str()
                .is_some_and(|c| c.contains("(HTTP 403)")),
            "{refused}"
        );
        assert_eq!(w.doc()["stages"][0]["outcome"], "no-change");
        let again = result(&w.accept_github("no-change", Some(&summary), &[]));
        assert_eq!(
            again["report"]["issue"],
            json!({"closed": "completed", "repo": "o/r", "number": 8}),
            "{again}"
        );
        assert!(again["report"].get("summary").is_none(), "{again}");
        assert_eq!(w.issue_comments().len(), 1);
    }

    /// A GitHub issue whose repository neither its key nor the checkout's
    /// repository identity names is refused `repo-unresolved`, by the
    /// receipt's writer before it reads the issue and by the acceptance
    /// before the round's close: no receipt, no change to the item's record
    /// and no GitHub call past the identity's own read.
    #[test]
    fn a_github_issue_whose_repository_cannot_be_read_is_refused_by_name_before_any_write() {
        let w = World::new();
        w.github_item(&format!("Compare the two.\n\n{PERMIT}\n"), false);
        let out = w.no_change("issue-8", "implement", "not-run", PERMIT, &[]);
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert!(
            stderr(&out).starts_with("dev-return: repo-unresolved item=issue-8 cause=unresolved"),
            "{}",
            stderr(&out)
        );
        assert!(!w.receipt_path("r1").exists());
        let before = fs::read_to_string(w.item()).unwrap();
        let summary = w.wt.join("tmp/completion-summary-issue-8.md");
        let out = w.accept_github("no-change", Some(&summary), &[]);
        refused(&out, "repo-unresolved");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            v["refusal"]["fields"],
            json!([["item", "issue-8"], ["cause", "unresolved"]]),
            "{v}"
        );
        assert_eq!(fs::read_to_string(w.item()).unwrap(), before);
        assert!(
            w.gh_calls().iter().all(|c| c.starts_with("repo view ")),
            "{:?}",
            w.gh_calls()
        );
    }

    /// An unchanged result on a GitHub issue a hosted lane works completes
    /// through the repository the lane's record names, as the close and the
    /// park read it: the item's recorded worktree is the provider's path,
    /// which this host does not hold, and the fleet's own checkout names no
    /// repository. The defect: the acceptance read the recorded worktree
    /// alone and refused `repo-unresolved`.
    #[test]
    fn a_hosted_lanes_unchanged_result_on_a_github_issue_completes_through_the_lanes_repository() {
        let w = World::new();
        w.github_item(&format!("Compare the two.\n\n{PERMIT}\n"), true);
        let out = w.no_change("issue-8", "implement", "not-run", PERMIT, &[]);
        assert!(out.status.success(), "{}", stderr(&out));
        git(&w.wt, &["remote", "remove", "origin"]);
        let provider = w.root.join("provider/issue-8");
        assert!(!provider.exists());
        let mut doc = w.doc();
        doc["worktree"] = json!(provider);
        fs::write(w.item(), doc.to_string()).unwrap();
        fs::write(
            w.state.join("workflow-state-oversee.json"),
            json!({
                "issue_id": "oversee", "triaged": [], "launch_queue": [], "fleet_log": [],
                "lanes": [{"item": "issue-8", "tracker": "github", "repo": "o/r",
                    "harness": "claude", "window": null, "host": "sandbox-1",
                    "mail_root": "/w/issue-8", "status": "running"}],
            })
            .to_string(),
        )
        .unwrap();
        let summary = w.wt.join("tmp/completion-summary-issue-8.md");
        let closed = result(&w.accept_github("no-change", Some(&summary), &[]));
        let report = &closed["report"];
        assert_eq!(report["closed_now"], true, "{closed}");
        assert_eq!(report["summary"]["posted"], "created", "{closed}");
        assert_eq!(
            report["issue"],
            json!({"closed": "completed", "repo": "o/r", "number": 8}),
            "{closed}"
        );
        assert_eq!(w.issue_comments().len(), 1);
        let calls = w.gh_calls();
        let at = |call: &str| calls.iter().position(|c| c == call);
        let post = at("api --method POST repos/o/r/issues/8/comments --input -");
        let close = at("api --method PATCH repos/o/r/issues/8 --input -");
        assert!(
            matches!((post, close), (Some(p), Some(c)) if p < c),
            "{calls:?}"
        );
    }

    /// The declared command a passing run runs, the world's own.
    const PASSING: &str = "printf 'validate: lanes=unit selection=battery\\n'";

    impl World {
        /// The delegating side's two steps through the runtime: a dev round
        /// begun, in `group` where given, and the checkout's HEAD recorded
        /// as its base. Returns the minted round.
        fn begin_round(&self, group: Option<(u32, u32)>) -> String {
            let mut request = json!({"op": "begin-round", "kind": "dev"});
            if let Some((n, of)) = group {
                request["group"] = json!({"n": n, "of": of});
            }
            self.begin_with(&request)
        }
        fn begin_with(&self, request: &Value) -> String {
            let begun = result(&self.run(&[
                "op",
                "--item",
                "issue-8",
                "--request-json",
                &request.to_string(),
            ]));
            let round = begun["report"]["round_id"].as_str().unwrap().to_owned();
            let base = json!({"op": "record-round", "step": "base", "worktree": self.wt});
            result(&self.run(&[
                "op",
                "--item",
                "issue-8",
                "--request-json",
                &base.to_string(),
            ]));
            round
        }
        fn op(&self, request: Value) -> Output {
            self.run(&[
                "op",
                "--item",
                "issue-8",
                "--request-json",
                &request.to_string(),
            ])
        }
        /// `read-proof` of the checkout's tree under the declared command
        /// `cmd`.
        fn read_proof(&self, cmd: &str, need: &str, extra: &[&str]) -> Value {
            let tree = self.tree();
            let mut args = vec![
                "read-proof",
                "--item",
                "issue-8",
                "--need",
                need,
                "--tree",
                &tree,
            ];
            args.extend_from_slice(extra);
            result(
                &self
                    .command()
                    .env("DEV_VALIDATE_CMD", cmd)
                    .args(&args)
                    .output()
                    .unwrap(),
            )
        }
        fn round_stage(&self, round: &str) -> Value {
            self.doc()["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["round_id"] == round && s["kind"] != "validate")
                .cloned()
                .unwrap()
        }
        /// A real validation run of `round` over the checkout under the
        /// declared command `cmd`, waited for until its job's last write to
        /// the item's record: the stage closed and its end notice marked
        /// with the send's word, never `owed`. Returns its run directory.
        fn validated(&self, round: &str, cmd: &str) -> PathBuf {
            self.awaited(
                &self
                    .command()
                    .env("DEV_VALIDATE_CMD", cmd)
                    .args([
                        "validate", "start", "--item", "issue-8", "--round", round, "--base",
                        "main", "--mode", "full", "--poll", "1",
                    ])
                    .output()
                    .unwrap(),
            )
        }
        /// The run a `validate start` answered with, waited for as
        /// `validated` waits.
        fn awaited(&self, started: &Output) -> PathBuf {
            let started = result(started);
            let dir = PathBuf::from(started["run_dir"].as_str().unwrap());
            let bound = std::time::Instant::now() + Duration::from_secs(90);
            // The job closes the stage with its notice `owed`, sends it, and
            // then marks it: an acceptance stored between the close and the
            // mark meets the mark's write and refuses `record-changed`.
            while !self.doc()["stages"].as_array().unwrap().iter().any(|s| {
                s["run_dir"] == dir.to_str().unwrap()
                    && s["end"].is_u64()
                    && s["notice"]["owner"].is_string()
                    && s["notice"]["owner"] != agent_runtime::intent::NOTICE_OWED
            }) {
                assert!(
                    std::time::Instant::now() < bound,
                    "{}",
                    fs::read_to_string(dir.join("log")).unwrap_or_default()
                );
                std::thread::sleep(Duration::from_millis(30));
            }
            dir
        }
    }

    /// A group that is not the last commits its part and its item
    /// decisions and hands them to the group after it with validation still
    /// pending: the check answers `hand-over`, never `accept`, the round's
    /// close records that word, and nothing reads it as proof of the tree.
    /// A redelegation of the round keeps the group it began with. The
    /// defect: such a group could return no truthful result, since every
    /// accepting receipt claimed a validation the later group owned.
    #[test]
    fn a_group_that_is_not_the_last_hands_its_committed_work_over_without_claiming_acceptance() {
        let w = World::new();
        let first = w.begin_round(Some((1, 2)));
        assert_eq!(w.round_stage(&first)["group"], json!({"n": 1, "of": 2}));
        let redelegated = result(&w.call(&["round", "recover"], &first, &[]));
        let round = redelegated["round_id"].as_str().unwrap().to_owned();
        assert_ne!(round, first, "{redelegated}");
        assert_eq!(w.round_stage(&round)["group"], json!({"n": 1, "of": 2}));
        w.commit("app.txt");
        result(&w.write(
            &round,
            "implement",
            "handed-over",
            &["--bundled", "--item", "1", "Applied", "group one's part"],
        ));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(w.receipt_path(&round)).unwrap()).unwrap();
        assert_eq!(receipt["validate"], "handed-over");
        assert_eq!(receipt["validate_mode"], Value::Null);
        assert_eq!(receipt["commit"], w.head().as_str());
        let answer = result(&w.run(&[
            "dev-return",
            "check",
            "--worktree",
            w.wt.to_str().unwrap(),
            "--issue",
            "issue-8",
            "--round-id",
            &round,
        ]));
        assert_eq!(answer["verdict"], "hand-over", "{answer}");
        assert_eq!(answer["validate"], "handed-over");
        let closed = result(
            &w.op(json!({"op": "accept-result", "round_id": round, "outcome": "handed-over"})),
        );
        assert_eq!(closed["report"]["outcome"], "handed-over", "{closed}");
        assert_eq!(w.round_stage(&round)["outcome"], "handed-over");
        assert!(w.doc().get("validate_rounds").is_none());
        assert_eq!(w.read_proof(PASSING, "submit", &[])["proof"], "missing");
    }

    /// A hand-over holds only from a group the round began in that is not
    /// the last, on a receipt that carries the group's decisions, past the
    /// round's base; each other case refuses with its key and writes no
    /// receipt, and a group outside its own count is refused at the begin.
    #[test]
    fn a_hand_over_is_refused_from_the_last_or_an_ungrouped_round_a_single_change_or_an_unmoved_head()
     {
        let itemized: &[&str] = &["--bundled", "--item", "1", "Applied", "part"];
        // (the round's group, the receipt's extra flags, commit first, the key)
        type Case<'a> = (Option<(u32, u32)>, &'a [&'a str], bool, &'a str);
        let cases: [Case<'_>; 4] = [
            (Some((2, 2)), itemized, true, "handover-final"),
            (None, itemized, true, "handover-final"),
            (Some((1, 2)), &[], true, "handover-kind"),
            (Some((1, 2)), itemized, false, "handover-unmoved"),
        ];
        for (group, extra, moved, want) in cases {
            let w = World::new();
            let round = w.begin_round(group);
            if moved {
                w.commit("app.txt");
            }
            let out = w.write(&round, "implement", "handed-over", extra);
            refused(&out, want);
            assert!(!w.receipt_path(&round).exists(), "{want}");
        }
        let w = World::new();
        refused(
            &w.op(json!({"op": "begin-round", "kind": "dev", "group": {"n": 3, "of": 2}})),
            "round-group",
        );
    }

    /// A round left at the HEAD it was delegated at, whose change that
    /// commit already holds, ends on that commit with a pass over its tree:
    /// the check accepts and the round's own proof is complete. No new
    /// commit is asked for.
    #[test]
    fn a_round_left_at_its_delegated_head_with_a_pass_over_that_tree_is_accepted() {
        let w = World::new();
        w.commit("app.txt");
        let round = w.begin_round(None);
        let dir = w.validated(&round, PASSING);
        result(&w.write(
            &round,
            "implement",
            "pass",
            &["--validate-run-dir", dir.to_str().unwrap()],
        ));
        let answer = result(&w.run(&[
            "dev-return",
            "check",
            "--worktree",
            w.wt.to_str().unwrap(),
            "--issue",
            "issue-8",
            "--round-id",
            &round,
        ]));
        assert_eq!(answer["verdict"], "accept", "{answer}");
        assert_eq!(w.doc()["pre_delegate_sha"], w.head().as_str());
        assert_eq!(w.read_proof(PASSING, "round", &[])["proof"], "complete");
    }

    #[test]
    fn a_fix_groups_hand_over_requires_a_commit_past_its_stamped_base() {
        let w = World::new();
        w.begin_round(None);
        let delegated = w.doc()["pre_delegate_sha"].clone();
        w.commit("implementation.txt");
        let begun =
            result(&w.op(json!({"op": "begin-round", "kind": "dev", "group": {"n": 1, "of": 2}})));
        let round = begun["report"]["round_id"].as_str().unwrap();
        w.stamp(round);
        assert_ne!(delegated, w.head());
        assert_eq!(w.doc()["pre_delegate_sha"], delegated);
        let extra = ["--item", "1", "Applied", "repair parser"];
        let unmoved = w.write(round, "fix", "handed-over", &extra);
        refused(&unmoved, "handover-unmoved");
        assert!(!w.receipt_path(round).exists());
        w.commit("fixed.txt");
        result(&w.write(round, "fix", "handed-over", &extra));
        assert_eq!(w.check(round)["verdict"], "hand-over");
    }

    /// A fix round of a project declaring a narrower mode may run the whole
    /// battery with its cause: the receipt written from that run is accepted
    /// and the round records that run once. A check that judged the mode by
    /// the declaration would refuse it and send the lane to run it again.
    #[test]
    fn a_fix_rounds_own_full_run_is_accepted_once_where_a_narrower_mode_is_declared() {
        let w = World::new();
        w.stamp("r1");
        w.commit("app.txt");
        let dir = w.awaited(
            &w.command()
                .env(
                    "DEV_VALIDATE_RANGE_CMD",
                    "printf 'validate: lanes=range selection=all\\n'",
                )
                .args([
                    "validate",
                    "start",
                    "--item",
                    "issue-8",
                    "--round",
                    "r1",
                    "--base",
                    "main",
                    "--mode",
                    "full",
                    "--cause",
                    "the range misses a shared fixture",
                    "--poll",
                    "1",
                ])
                .output()
                .unwrap(),
        );
        let written = result(&w.write(
            "r1",
            "fix",
            "pass",
            &[
                "--validate-run-dir",
                dir.to_str().unwrap(),
                "--item",
                "1",
                "Applied",
                "x",
            ],
        ));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(written["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt["validate_mode"], "full");
        let answer = w.check("r1");
        assert_eq!(answer["verdict"], "accept", "{answer}");
        let rounds = w.doc()["validate_rounds"].clone();
        assert_eq!(rounds.as_array().map(Vec::len), Some(1), "{rounds}");
        assert_eq!(rounds[0]["mode"], "full");
    }

    /// The declared command a red run runs: the battery reports its lanes
    /// and exits 1.
    const FAILING_RUN: &str = "printf 'validate: lanes=unit selection=battery\\n'; exit 1";

    #[test]
    fn an_unchanged_heads_begun_exception_proves_only_its_selected_ended_run_before_acceptance() {
        let w = World::new();
        let exception = json!({"by": "owner-directive", "id": "D-7", "excused": ["unit"]});
        let round =
            w.begin_with(&json!({"op": "begin-round", "kind": "dev", "exception": exception}));
        let head = w.head();
        let dir = w.validated(&round, FAILING_RUN);
        let cited = w.root.join("exception.json");
        fs::write(&cited, exception.to_string()).unwrap();
        result(&w.write(
            &round,
            "implement",
            "FAILING: unit",
            &[
                "--validate-run-dir",
                dir.to_str().unwrap(),
                "--exception-file",
                cited.to_str().unwrap(),
            ],
        ));
        let checked = result(&w.call(&["dev-return", "check"], &round, &[]));
        assert_eq!(checked["verdict"], "accept-excused", "{checked}");
        assert_eq!(w.head(), head);
        let extra = [
            "--round",
            &round,
            "--exception-file",
            cited.to_str().unwrap(),
        ];
        let proof = w.read_proof(FAILING_RUN, "round", &extra);
        assert_eq!(proof["proof"], "complete", "{proof}");
        assert_eq!(proof["rows"][0]["run_dir"], dir.to_str().unwrap());
        assert_eq!(proof["rows"][0]["excused"], exception["excused"]);
        assert_eq!(
            w.read_proof(FAILING_RUN, "submit", &extra)["proof"],
            "missing"
        );
        assert_eq!(w.read_proof(FAILING_RUN, "round", &[])["proof"], "missing");
        let original = w.doc();
        let mut pending = original.clone();
        let rows = pending["stages"].as_array_mut().unwrap();
        let mut newer = rows
            .iter()
            .find(|s| s["run_dir"] == dir.to_str().unwrap())
            .unwrap()
            .clone();
        newer["start"] = json!(newer["start"].as_u64().unwrap() + 1);
        newer["end"] = Value::Null;
        newer["outcome"] = Value::Null;
        newer["run_dir"] = json!(w.wt.join("tmp/dev-validate-newer"));
        rows.push(newer);
        fs::write(w.item(), pending.to_string()).unwrap();
        assert_eq!(
            w.read_proof(FAILING_RUN, "round", &extra)["proof"],
            "missing"
        );
        fs::write(w.item(), original.to_string()).unwrap();
        w.commit("another-tree.txt");
        assert_eq!(
            w.read_proof(FAILING_RUN, "round", &extra)["proof"],
            "missing"
        );
        let old_tree = git(&w.wt, &["rev-parse", &format!("{head}^{{tree}}")]);
        let stale = result(
            &w.command()
                .env("DEV_VALIDATE_CMD", FAILING_RUN)
                .args([
                    "read-proof",
                    "--item",
                    "issue-8",
                    "--need",
                    "round",
                    "--tree",
                    &old_tree,
                ])
                .args(extra)
                .output()
                .unwrap(),
        );
        assert_eq!(stale["proof"], "missing", "{stale}");
    }

    #[test]
    fn a_wider_tier_launches_only_reviewers_without_a_kept_pass() {
        for (before, after) in [("micro", "small"), ("small", "standard")] {
            let w = World::new();
            let base = w.head();
            w.commit("app.txt");
            let head = w.head();
            let wt = w.wt.to_str().unwrap();
            result(&w.op(json!({"op": "record-route", "tier": before})));
            let round = w.begin_with(&json!({"op": "begin-round", "kind": "review"}));
            let delegated = result(&w.op(
                json!({"op": "record-round", "step": "delegated", "round": "review",
                "review_range": {"base": base, "head": head}}),
            ));
            let artifact = result(&w.run(&[
                "review-artifact",
                "path",
                "--worktree",
                wt,
                "--agent",
                "reviewer-test",
                "--round-id",
                &round,
            ]));
            let path = artifact["path"].as_str().unwrap();
            fs::write(
                path,
                json!({"agent":"reviewer-test", "head":head, "dirty_paths":[],
                "verdict":"pass", "blockers":[], "suggestions":[]})
                .to_string(),
            )
            .unwrap();
            let checked = result(&w.run(&[
                "review-artifact",
                "check",
                "--worktree",
                wt,
                "--file",
                path,
                "--delegated-at",
                &delegated["value"].to_string(),
            ]));
            assert_eq!(checked["ok"], true, "{checked}");
            result(&w.op(json!({"op":"record-agents","step":"returned","artifact":path})));
            result(&w.op(
                json!({"op":"accept-result","round_id":round,"outcome":"pass",
                "end":{"from_artifact":path}}),
            ));
            result(&w.op(json!({"op": "record-route", "tier": after})));
            let plan = |base: &str, agents: &str| {
                result(&w.run(&[
                    "review-artifact",
                    "kept",
                    "--worktree",
                    wt,
                    "--issue",
                    "issue-8",
                    "--base",
                    base,
                    "--agents",
                    agents,
                ]))
            };
            let expanded = plan(&base, "reviewer-test,reviewer-quality");
            assert_eq!(
                expanded["launch"],
                json!(["reviewer-quality"]),
                "{expanded}"
            );
            assert_eq!(expanded["kept"]["reviewer-test"]["path"], path);
            assert_eq!(plan(&base, "reviewer-test")["launch"], json!([]));
            assert_eq!(
                plan(&head, "reviewer-test")["launch"],
                json!(["reviewer-test"])
            );
            assert_eq!(w.doc()["json_paths"], json!([path]));
            let current = w.begin_with(&json!({"op":"begin-round","kind":"review"}));
            result(&w.op(
                json!({"op":"record-round","step":"delegated","round":"review",
                "review_range":{"base":base,"head":head}}),
            ));
            result(&w.op(json!({"op":"accept-result","round_id":current,"outcome":"pass"})));
            assert_eq!(
                plan(&base, "reviewer-test")["launch"],
                json!(["reviewer-test"])
            );
        }
    }

    #[test]
    fn standard_start_keeps_the_small_dev_round_at_the_clean_head() {
        let w = World::new();
        result(&w.op(json!({"op": "record-route", "tier": "small"})));
        let round = w.begin_round(None);
        w.commit("app.txt");
        let run = w.finished_run("small-pass", "full");
        let written = result(&w.write(
            &round,
            "implement",
            "pass",
            &["--validate-run-dir", run.to_str().unwrap()],
        ));
        result(&w.call(&["dev-return", "check"], &round, &[]));
        result(&w.op(json!({"op":"accept-result","round_id":round,"outcome":"pass"})));
        let mut legacy = w.doc();
        let stage = legacy["stages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|stage| stage["round_id"] == round && stage["kind"] == "implement")
            .unwrap();
        stage.as_object_mut().unwrap().remove("tier").unwrap();
        fs::write(w.item(), legacy.to_string()).unwrap();
        // The first open stops at base freshness before it checks the receipt.
        for _ in 0..2 {
            result(&w.op(json!({"op":"record-route","tier":"standard"})));
        }
        let resume = || {
            result(&w.run(&[
                "dev-return",
                "resume",
                "--worktree",
                w.wt.to_str().unwrap(),
                "--issue",
                "issue-8",
            ]))
        };
        let before = w.doc();
        let resumed = resume();
        assert_eq!(resumed["action"], "continue", "{resumed}");
        assert_eq!(resumed["receipt"]["path"], written["path"]);
        assert_eq!(w.doc(), before);
        w.commit("new.txt");
        assert_eq!(resume()["action"], "delegate");
    }

    /// A round begun with an exception for known failures ends on a red
    /// run that fails only those checks: the receipt keeps its FAILING line
    /// and cites the exception, the check answers `accept-excused` with it,
    /// the round closes `pass-excused` while its run keeps `fail`, and the
    /// run proves its tree only for a read naming that same exception. A
    /// failure the exception does not name, or a receipt citing another
    /// exception, is not accepted. The defect: an authorized exception could
    /// be accepted only by writing the failed check as a pass.
    #[test]
    fn an_exception_the_round_began_with_accepts_only_the_failures_it_names_and_keeps_them_visible()
    {
        let w = World::new();
        result(&w.op(json!({"op":"record-route","tier":"small"})));
        let exception = json!({"by": "owner-directive", "id": "D-7", "excused": ["lint", "unit"]});
        let first =
            w.begin_with(&json!({"op": "begin-round", "kind": "dev", "exception": exception}));
        let redelegated = result(&w.call(&["round", "recover"], &first, &[]));
        let round = redelegated["round_id"].as_str().unwrap().to_owned();
        assert_eq!(w.round_stage(&round)["exception"], exception);
        w.commit("app.txt");
        let dir = w.validated(&round, FAILING_RUN);
        let cited = w.root.join("exception.json");
        fs::write(&cited, exception.to_string()).unwrap();
        let written = result(&w.write(
            &round,
            "implement",
            "FAILING: lint, unit",
            &[
                "--validate-run-dir",
                dir.to_str().unwrap(),
                "--exception-file",
                cited.to_str().unwrap(),
            ],
        ));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(written["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt["validate"], "FAILING: lint, unit");
        assert_eq!(receipt["exception"], exception);
        let check = |file: Option<&Path>| {
            let mut command = w.command();
            command.args(["dev-return", "check"]);
            match file {
                Some(file) => command.arg("--file").arg(file),
                None => command.args(["--worktree", w.wt.to_str().unwrap()]).args([
                    "--issue",
                    "issue-8",
                    "--round-id",
                    &round,
                ]),
            };
            result(&command.output().unwrap())
        };
        let answer = check(None);
        assert_eq!(answer["verdict"], "accept-excused", "{answer}");
        assert_eq!(answer["validate"], "FAILING: lint, unit");
        assert_eq!(answer["exception"], exception);
        let closed = result(
            &w.op(json!({"op": "accept-result", "round_id": round, "outcome": "pass-excused"})),
        );
        assert_eq!(closed["report"]["outcome"], "pass-excused", "{closed}");
        assert_eq!(w.round_stage(&round)["exception"], exception);
        result(&w.op(json!({"op":"record-route","tier":"standard"})));
        let resumed = result(&w.run(&[
            "dev-return",
            "resume",
            "--worktree",
            w.wt.to_str().unwrap(),
            "--issue",
            "issue-8",
        ]));
        assert_eq!(resumed["action"], "continue", "{resumed}");
        assert_eq!(resumed["round_id"], round);
        assert_eq!(resumed["receipt"]["path"], written["path"]);
        assert_eq!(resumed["receipt"]["exception"], exception);
        let run = w.doc()["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["run_dir"] == dir.to_str().unwrap())
            .cloned()
            .unwrap();
        assert_eq!(run["outcome"], "fail");
        let excused = w.read_proof(
            FAILING_RUN,
            "submit",
            &["--exception-file", cited.to_str().unwrap()],
        );
        assert_eq!(excused["proof"], "complete", "{excused}");
        assert_eq!(excused["rows"][0]["run_dir"], dir.to_str().unwrap());
        assert_eq!(excused["rows"][0]["by"], "owner-directive");
        assert_eq!(excused["rows"][0]["id"], "D-7");
        assert_eq!(excused["rows"][0]["excused"], json!(["lint", "unit"]));
        assert_eq!(w.read_proof(FAILING_RUN, "submit", &[])["proof"], "missing");
        let narrower = w.root.join("narrower.json");
        fs::write(
            &narrower,
            json!({"by": "owner-directive", "id": "D-7", "excused": ["lint"]}).to_string(),
        )
        .unwrap();
        let other = w.read_proof(
            FAILING_RUN,
            "submit",
            &["--exception-file", narrower.to_str().unwrap()],
        );
        assert_eq!(other["proof"], "missing");
        // A failure the exception does not name stays a failure, and a
        // receipt citing an exception the round did not begin with is not
        // accepted.
        let variant = |name: &str, field: &str, value: Value| {
            let mut copy = receipt.clone();
            copy[field] = value;
            let path = w.wt.join(format!("tmp/{name}.json"));
            fs::write(&path, copy.to_string()).unwrap();
            check(Some(&path))
        };
        let wider = variant("wider", "validate", json!("FAILING: docs, lint, unit"));
        assert_eq!(wider["verdict"], "retry", "{wider}");
        assert_eq!(wider["reason"], "valid");
        let unbegun = variant(
            "unbegun",
            "exception",
            json!({"by": "owner-directive", "id": "D-7", "excused": ["docs", "lint", "unit"]}),
        );
        assert_eq!(unbegun["verdict"], "retry", "{unbegun}");
        assert_eq!(unbegun["reason"], "exception_unbegun");
    }

    /// An exception excuses a check whose name holds commas, as a CI step's
    /// name can: the round begins with it, the receipt names each failing
    /// check whole in its list form, and the check answers `accept-excused`
    /// and records each check as one finding. A receipt whose `FAILING:`
    /// text names a failure its list leaves out is not accepted.
    #[test]
    fn an_exception_excuses_a_check_whose_name_holds_commas() {
        let w = World::new();
        let gate = "Supply-chain gate (advisories, licenses, bans, sources)";
        let exception = json!({"by": "overseer", "id": "E-1", "excused": [gate, "unit"]});
        let round =
            w.begin_with(&json!({"op": "begin-round", "kind": "dev", "exception": exception}));
        w.commit("app.txt");
        let dir = w.validated(&round, FAILING_RUN);
        let cited = w.root.join("exception.json");
        fs::write(&cited, exception.to_string()).unwrap();
        let written = result(&w.write(
            &round,
            "implement",
            "FAILING",
            &[
                "--failing",
                gate,
                "--failing",
                "unit",
                "--validate-run-dir",
                dir.to_str().unwrap(),
                "--exception-file",
                cited.to_str().unwrap(),
            ],
        ));
        let receipt: Value =
            serde_json::from_str(&fs::read_to_string(written["path"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt["failing"], json!([gate, "unit"]), "{receipt}");
        let answer = result(&w.call(&["dev-return", "check"], &round, &[]));
        assert_eq!(answer["verdict"], "accept-excused", "{answer}");
        assert_eq!(answer["failing"], json!([gate, "unit"]), "{answer}");
        let recorded: Vec<_> = w.doc()["finding_occurrences"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["check"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(recorded, [gate, "unit"], "{recorded:?}");
        let mut wider = receipt.clone();
        wider["validate"] = json!(format!("FAILING: {gate}, unit, docs"));
        let path = w.wt.join("tmp/wider.json");
        fs::write(&path, wider.to_string()).unwrap();
        let answer = result(&w.run(&["dev-return", "check", "--file", path.to_str().unwrap()]));
        assert_eq!(answer["verdict"], "retry", "{answer}");
        assert_eq!(answer["reason"], "invalid", "{answer}");
    }

    /// The worker never grants an exception: a receipt cites only the one
    /// its round began with, beside a red run, and a round closes
    /// `pass-excused` only where it began with one. Each other case
    /// refuses with its key and writes nothing.
    #[test]
    fn an_exception_is_refused_unless_the_round_began_with_it_beside_a_red_run() {
        let exception = json!({"by": "owner-directive", "id": "D-7", "excused": ["lint"]});
        let other = json!({"by": "overseer", "id": "D-7", "excused": ["lint"]});
        // (the round's exception, the cited one, validate, a run named, the key)
        type Case<'a> = (Option<&'a Value>, Value, &'a str, bool, &'a str);
        let cases: [Case<'_>; 5] = [
            (
                Some(&exception),
                exception.clone(),
                "pass",
                true,
                "exception-run",
            ),
            (
                Some(&exception),
                exception.clone(),
                "FAILING: lint",
                false,
                "exception-run",
            ),
            (
                None,
                exception.clone(),
                "FAILING: lint",
                true,
                "exception-unbegun",
            ),
            (
                Some(&exception),
                other.clone(),
                "FAILING: lint",
                true,
                "exception-unbegun",
            ),
            (
                Some(&exception),
                json!({"by": "owner-directive", "id": "D-7", "excused": []}),
                "FAILING: lint",
                true,
                "exception-invalid",
            ),
        ];
        for (begun, cited, validate, run, want) in cases {
            let w = World::new();
            let mut request = json!({"op": "begin-round", "kind": "dev"});
            if let Some(begun) = begun {
                request["exception"] = begun.clone();
            }
            let round = w.begin_with(&request);
            let file = w.root.join("exception.json");
            fs::write(&file, cited.to_string()).unwrap();
            let dir = w.wt.join("tmp/dev-validate-red");
            let mut extra = vec!["--exception-file", file.to_str().unwrap()];
            if run {
                extra.extend(["--validate-run-dir", dir.to_str().unwrap()]);
            }
            refused(&w.write(&round, "implement", validate, &extra), want);
            assert!(!w.receipt_path(&round).exists(), "{want}");
        }
        let w = World::new();
        refused(
            &w.op(json!({"op": "begin-round", "kind": "dev",
                         "exception": {"by": "owner-directive", "id": "D-7", "excused": []}})),
            "exception-invalid",
        );
        let round = w.begin_round(None);
        let before = w.doc();
        refused(
            &w.op(json!({"op": "accept-result", "round_id": round, "outcome": "pass-excused"})),
            "exception-unbegun",
        );
        assert_eq!(w.doc(), before);
    }
}

/// An operation patches only the keys it writes.
#[test]
fn begin_round_mints_supersedes_and_opens_in_one_write() {
    if !support::isolated_row("begin_round_mints_supersedes_and_opens_in_one_write") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let mut before = object(&path);
    assert!(before.shift_remove("dev_delegated_at").is_some());
    let applied = apply(&path, &begin(RoundKind::Dev), &env(), LOCK).unwrap();
    let Report::BeginRound(begun) = &applied.report else {
        panic!("{:?}", applied.report)
    };
    assert_eq!(begun.round_id, "1769700000123456789-4242");
    assert_eq!(begun.superseded, vec![Some(ROUND.to_owned())]);
    let after = object(&path);
    assert_eq!(
        keys(&after),
        keys(&before),
        "key order after clearing dev_delegated_at"
    );
    for (key, value) in &before {
        if key != "dev_round_id" && key != "stages" {
            assert_eq!(&after[key], value, "{key}");
        }
    }
    let body = item(&path);
    assert_eq!(body.dev_round_id.as_deref(), Some(begun.round_id.as_str()));
    assert_eq!(body.stages.len(), 2);
    assert_eq!(body.stages[0].end, Some(NOW_SECS));
    assert_eq!(body.stages[0].superseded, Some(true));
    assert_eq!(
        keys(after["stages"][0].as_object().unwrap()),
        ["kind", "round_id", "start", "end", "superseded"]
    );
    assert_eq!(
        keys(after["stages"][1].as_object().unwrap()),
        ["kind", "round_id", "start", "end", "tier"]
    );
    assert_eq!(body.stages[1].kind, StageKind::Dev);
    assert_eq!(body.stages[1].tier.as_deref(), Some("standard"));
    assert_eq!(body.stages[1].start, NOW_SECS);
    assert_eq!(body.stages[1].end, None);
    // A review round leaves the dev stage open.
    apply(&path, &begin(RoundKind::Review), &env(), LOCK).unwrap();
    let body = item(&path);
    assert_eq!(
        body.review_round_id.as_deref(),
        Some("1769700000123456789-4242")
    );
    assert_eq!(body.stages.len(), 3);
    assert_eq!(body.stages[1].end, None);
    assert_eq!(body.stages[2].kind, StageKind::Review);
}

/// The runtime mints the run's identity at admission, before
/// any runner starts, once per round. A repeat of the request, whatever
/// clock or nonce the call carries, returns the open admission and writes
/// nothing; `attempt: next` mints the rerun beside it; with no open
/// admission a plain request mints again.
#[test]
fn admission_is_idempotent_per_round_and_mints_the_next_attempt_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let err = run(&path, &admit("no-such-round", None)).unwrap_err();
    assert_eq!(err.key(), "round-unknown");
    assert_eq!(validate_stages(&path).len(), 0, "a refusal writes no stage");

    let a = admitted(apply(&path, &admit(ROUND, None), &env(), LOCK).unwrap());
    assert!(a.minted);
    assert!(a.admitted_now);
    assert_eq!(a.run_id, "20260129T152000Z-4242");
    assert_eq!(
        a.run_dir,
        format!("{WORKTREE}/tmp/dev-validate-20260129T152000Z-4242")
    );
    assert_eq!(a.start, NOW_SECS);
    // The id fits `validate entry`'s --run-id grammar and the run index
    // grammar the watch reads (`^dev-validate-[A-Za-z0-9-]+$`).
    let (stamp, nonce) = a.run_id.split_once('-').unwrap();
    assert_eq!(stamp.len(), 16);
    assert!(stamp[..8].bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(&stamp[8..9], "T");
    assert!(stamp[9..15].bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(&stamp[15..], "Z");
    assert!(nonce.bytes().all(|b| b.is_ascii_alphanumeric()));
    let doc = object(&path);
    let rows = doc["stages"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        keys(rows[1].as_object().unwrap()),
        ["kind", "round_id", "start", "end", "run_dir"]
    );
    let stages = validate_stages(&path);
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0].round_id.as_deref(), Some(ROUND));
    assert_eq!(stages[0].run_dir.as_deref(), Some(a.run_dir.as_str()));
    assert_eq!(stages[0].end, None, "the stage stays open until the result");
    assert_eq!(stages[0].outcome, None);

    // The replayed delegation command, later and with another nonce, is
    // the same operation: the open admission, nothing minted or written.
    let same = admitted(run_at(&path, &admit(ROUND, None), NOW_SECS + 120).unwrap());
    assert!(!same.admitted_now);
    assert!(!same.minted);
    assert_eq!(same.run_id, a.run_id);
    assert_eq!(same.run_dir, a.run_dir);
    assert_eq!(same.start, NOW_SECS, "the first admission's start stands");
    assert_eq!(validate_stages(&path), stages, "the repeat wrote nothing");

    // The rerun the dev gate permits is the next attempt, asked for by
    // name: its own identity beside the open one.
    let b = admitted(run_at(&path, &admit_next(ROUND), NOW_SECS + 120).unwrap());
    assert!(b.admitted_now);
    assert!(b.minted);
    assert_ne!(b.run_dir, a.run_dir);
    assert_eq!(b.start, NOW_SECS + 120);
    let stages = validate_stages(&path);
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0].end, None);
    assert_eq!(stages[1].end, None);
    // Two next attempts in one second differ by their nonce, so neither
    // directory is the other's.
    let c = admitted(run_at(&path, &admit_next(ROUND), NOW_SECS + 120).unwrap());
    assert_ne!(c.run_id, b.run_id);
    assert_eq!(&c.run_id[..17], &b.run_id[..17], "same stamp");
    assert_eq!(validate_stages(&path).len(), 3);
    // A plain repeat now names the newest open attempt.
    let newest = admitted(run_at(&path, &admit(ROUND, None), NOW_SECS + 130).unwrap());
    assert!(!newest.admitted_now);
    assert_eq!(newest.run_dir, c.run_dir);

    // Once every admitted run of the round is closed, a plain request has
    // no open admission to return and mints again.
    for (run_dir, outcome) in [
        (&a.run_dir, StageOutcome::Fail),
        (&b.run_dir, StageOutcome::Lost),
        (&c.run_dir, StageOutcome::Fail),
    ] {
        run_at(
            &path,
            &accept(ROUND, Some(run_dir), outcome, None),
            NOW_SECS + 150,
        )
        .unwrap();
    }
    let d = admitted(run_at(&path, &admit(ROUND, None), NOW_SECS + 200).unwrap());
    assert!(d.admitted_now);
    assert!(d.minted);
    assert_eq!(d.start, NOW_SECS + 200);
    let stages = validate_stages(&path);
    assert_eq!(stages.len(), 4);
    assert_eq!(stages[0].outcome, Some(StageOutcome::Fail));
    assert_eq!(stages[3].end, None);

    // An item recording no worktree can name no directory: refused, with
    // nothing written.
    let bare = support::item_record(dir.path(), "KEN-1");
    fs::write(
        &bare,
        ITEM.replacen(
            &format!("\"worktree\": \"{WORKTREE}\""),
            "\"worktree\": \"\"",
            1,
        ),
    )
    .unwrap();
    let text = fs::read_to_string(&bare).unwrap();
    let err = run(&bare, &admit(ROUND, None)).unwrap_err();
    assert_eq!(err.key(), "worktree-unrecorded");
    assert_eq!(fs::read_to_string(&bare).unwrap(), text);
}

/// The runner minted the directory and the caller names it. The id is read from
/// the name, the caller's identity wins, and a repeat of the same directory is
/// a no-op with the same reply shape.
#[test]
fn a_runner_named_run_dir_is_admitted_as_given_and_repeats_as_a_no_op() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let given = "/w/tmp/dev-validate-20260129T152000Z-777";
    let a = admitted(apply(&path, &admit(ROUND, Some(given)), &env(), LOCK).unwrap());
    assert!(a.admitted_now);
    assert!(!a.minted, "the caller's identity won");
    assert_eq!(a.run_dir, given);
    assert_eq!(a.run_id, "20260129T152000Z-777");
    assert_eq!(a.start, NOW_SECS);
    let b = admitted(run_at(&path, &admit(ROUND, Some(given)), NOW_SECS + 60).unwrap());
    assert!(!b.admitted_now);
    assert!(!b.minted);
    assert_eq!(b.start, NOW_SECS, "the first admission's start stands");
    let stages = validate_stages(&path);
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0].run_dir.as_deref(), Some(given));
    assert_eq!(stages[0].end, None);
    // A directory named without the prefix is still the run's identity.
    let c = admitted(run(&path, &admit(ROUND, Some("/w/tmp/elsewhere"))).unwrap());
    assert!(c.admitted_now);
    assert_eq!(c.run_id, "elsewhere");
    assert_eq!(validate_stages(&path).len(), 2);
}

#[test]
fn accept_result_closes_the_round_stage_once_with_its_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    assert_eq!(
        run(&path, &accept("nope", None, StageOutcome::Pass, None))
            .unwrap_err()
            .key(),
        "round-unknown"
    );
    let applied = apply(
        &path,
        &accept(ROUND, None, StageOutcome::Pass, None),
        &env(),
        LOCK,
    )
    .unwrap();
    let Report::AcceptResult(a) = applied.report else {
        panic!("{:?}", applied.report)
    };
    assert!(a.closed_now);
    assert_eq!((a.start, a.end), (ROUND_START, NOW_SECS));
    assert_eq!(a.run_dir, None);
    assert_eq!(a.outcome, Some(StageOutcome::Pass));
    let doc = object(&path);
    assert_eq!(
        keys(doc["stages"][0].as_object().unwrap()),
        ["kind", "round_id", "start", "end", "outcome"]
    );
    assert_eq!(doc["stages"][0]["outcome"], "pass");
    // The repeat is a no-op: the recorded end and word, whatever it asks.
    let again = run_at(
        &path,
        &accept(ROUND, None, StageOutcome::Fail, None),
        NOW_SECS + 60,
    )
    .unwrap();
    let Report::AcceptResult(b) = again.report else {
        panic!("{:?}", again.report)
    };
    assert!(!b.closed_now);
    assert_eq!(b.end, NOW_SECS);
    assert_eq!(b.outcome, Some(StageOutcome::Pass));
    assert_eq!(object(&path)["stages"][0]["outcome"], "pass");
    // A superseded round's result is history, not the current round's.
    let path = item_file(dir.path());
    run(&path, &begin(RoundKind::Dev)).unwrap();
    let err = run(&path, &accept(ROUND, None, StageOutcome::Pass, None)).unwrap_err();
    assert_eq!(err.key(), "round-superseded");
    // A stage another writer closed without a word carries none; the reply
    // says so.
    let unworded = support::item_record(dir.path(), "KEN-2");
    fs::write(
        &unworded,
        ITEM.replacen("\"end\": null", "\"end\": 1769600900", 1),
    )
    .unwrap();
    let closed = run(&unworded, &accept(ROUND, None, StageOutcome::Pass, None)).unwrap();
    let Report::AcceptResult(c) = closed.report else {
        panic!("{:?}", closed.report)
    };
    assert!(!c.closed_now);
    assert_eq!(c.end, 1_769_600_900);
    assert_eq!(c.outcome, None);
}

/// A run that ended without a pass closes its admitted stage
/// with the word, so no admitted run stays open after it ended, and the
/// closed stage keeps its cost: its start, its end and the `validate_rounds`
/// row beside it.
#[test]
fn a_non_pass_outcome_closes_the_admitted_run_and_keeps_its_cost() {
    let dir = tempfile::tempdir().unwrap();
    let rows = [
        (StageOutcome::Fail, "fail"),
        (StageOutcome::NoVerdict, "no-verdict"),
        (StageOutcome::Lost, "lost"),
        (StageOutcome::Stopped, "stopped"),
    ];
    for (outcome, word) in rows {
        let path = item_file(dir.path());
        let a = admitted(apply(&path, &admit(ROUND, None), &env(), LOCK).unwrap());
        // The cost row `dev-return check` writes for the round's receipt.
        let mut doc = object(&path);
        doc.insert(
            "validate_rounds".into(),
            json!([{"round_id": ROUND, "kind": "implement", "mode": "full", "seconds": 90}]),
        );
        fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let cost = doc["validate_rounds"].clone();

        let closed = apply(
            &path,
            &accept(ROUND, Some(&a.run_dir), outcome, None),
            &at(NOW_SECS + 90),
            LOCK,
        )
        .unwrap();
        let Report::AcceptResult(r) = closed.report else {
            panic!("{:?}", closed.report)
        };
        assert!(r.closed_now, "{word}");
        assert_eq!(r.kind, StageKind::Validate, "{word}");
        assert_eq!(r.outcome, Some(outcome), "{word}");
        assert_eq!((r.start, r.end), (NOW_SECS, NOW_SECS + 90), "{word}");
        let after = object(&path);
        let stage = after["stages"][1].as_object().unwrap();
        assert_eq!(
            keys(stage),
            ["kind", "round_id", "start", "end", "run_dir", "outcome"],
            "{word}"
        );
        assert_eq!(stage["outcome"], word);
        assert_eq!(stage["start"], NOW_SECS);
        assert_eq!(stage["end"], NOW_SECS + 90);
        assert_eq!(stage["run_dir"], a.run_dir);
        assert_eq!(
            after["validate_rounds"], cost,
            "{word}: the cost row stands"
        );
        assert_eq!(
            after["stages"][0]["end"],
            Value::Null,
            "{word}: the round's own stage stays open"
        );
        let stages = validate_stages(&path);
        assert_eq!(stages.len(), 1, "{word}");
        assert_eq!(stages[0].outcome, Some(outcome), "{word}");
        // A later pass on the closed run changes nothing: the first word
        // stands and the reply carries it.
        let again = run_at(
            &path,
            &accept(ROUND, Some(&a.run_dir), StageOutcome::Pass, None),
            NOW_SECS + 120,
        )
        .unwrap();
        let Report::AcceptResult(b) = again.report else {
            panic!("{:?}", again.report)
        };
        assert!(!b.closed_now, "{word}");
        assert_eq!(b.outcome, Some(outcome), "{word}");
        assert_eq!(b.end, NOW_SECS + 90, "{word}");
        assert_eq!(object(&path)["stages"][1]["outcome"], word);
        // Another run of the round is not this one.
        let err = run(
            &path,
            &accept(
                ROUND,
                Some("/w/tmp/dev-validate-9"),
                StageOutcome::Pass,
                None,
            ),
        )
        .unwrap_err();
        assert!(matches!(err, Error::RunUnknown { .. }), "{word}: {err}");
    }
}

/// The runtime stats the artifact the acceptance
/// rests on, and its modification time is the stage's end when it lies in
/// `[start, now]`; one outside is refused with the bounds, an artifact that
/// cannot be stat'ed is refused by name, and the file keeps its bytes.
#[test]
fn accept_result_end_is_read_from_the_artifact_and_bounded_to_the_stage_and_the_clock() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let text = fs::read_to_string(&path).unwrap();
    for (name, mtime) in [
        ("before-start", ROUND_START - 1),
        ("after-now", NOW_SECS + 1),
        ("epoch", 0),
    ] {
        let file = artifact(dir.path(), name, mtime);
        let err = apply(
            &path,
            &accept(ROUND, None, StageOutcome::Pass, Some(&file)),
            &env(),
            LOCK,
        )
        .unwrap_err();
        assert_eq!(err.key(), "end-out-of-range", "{name}");
        assert_eq!(
            err.fields(),
            vec![
                ("round_id".to_owned(), ROUND.to_owned()),
                ("end".to_owned(), mtime.to_string()),
                ("start".to_owned(), ROUND_START.to_string()),
                ("now".to_owned(), NOW_SECS.to_string()),
            ],
            "{name}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "{name}");
    }
    // An artifact the runtime cannot stat is a refusal, never an end of now.
    let missing = dir.path().join("review-nobody-1.json");
    let err = apply(
        &path,
        &accept(ROUND, None, StageOutcome::Pass, Some(&missing)),
        &env(),
        LOCK,
    )
    .unwrap_err();
    assert_eq!(err.key(), "end-artifact-unreadable");
    assert_eq!(
        err.fields(),
        vec![("path".to_owned(), missing.display().to_string())]
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    // Both bounds are in range; the first close wins.
    for (mtime, label) in [(ROUND_START, "start"), (NOW_SECS, "now")] {
        let path = item_file(dir.path());
        let file = artifact(dir.path(), label, mtime);
        let applied = apply(
            &path,
            &accept(ROUND, None, StageOutcome::Pass, Some(&file)),
            &env(),
            LOCK,
        )
        .unwrap();
        let Report::AcceptResult(a) = applied.report else {
            panic!("{:?}", applied.report)
        };
        assert!(a.closed_now, "{label}");
        assert_eq!(a.end, mtime, "{label}");
        assert_eq!(object(&path)["stages"][0]["end"], mtime, "{label}");
    }
    // The review workflow's case: the review stage ends at the last
    // accepted artifact's time, not at the accept.
    let path = item_file(dir.path());
    let begun = run(&path, &begin(RoundKind::Review)).unwrap();
    let Report::BeginRound(review) = begun.report else {
        panic!("{:?}", begun.report)
    };
    let mtime = NOW_SECS + 300;
    let accepted = artifact(dir.path(), "review-a-1.json", mtime);
    let applied = apply(
        &path,
        &accept(&review.round_id, None, StageOutcome::Pass, Some(&accepted)),
        &at(NOW_SECS + 400),
        LOCK,
    )
    .unwrap();
    let Report::AcceptResult(a) = applied.report else {
        panic!("{:?}", applied.report)
    };
    assert_eq!(a.kind, StageKind::Review);
    assert_eq!(a.end, mtime);
    let newer = artifact(dir.path(), "review-b-1.json", mtime + 5);
    let later = run_at(
        &path,
        &accept(&review.round_id, None, StageOutcome::Pass, Some(&newer)),
        NOW_SECS + 500,
    )
    .unwrap();
    let Report::AcceptResult(b) = later.report else {
        panic!("{:?}", later.report)
    };
    assert!(!b.closed_now);
    assert_eq!(b.end, mtime, "the first end stands");
    // A no-op repeat is still held to the bounds: a stale request is a
    // request error, whatever the stage holds.
    let stale = artifact(dir.path(), "review-stale.json", 1);
    let err = run_at(
        &path,
        &accept(&review.round_id, None, StageOutcome::Pass, Some(&stale)),
        NOW_SECS + 500,
    )
    .unwrap_err();
    assert_eq!(err.key(), "end-out-of-range");
}

/// A child the test holds, so a planted pid names a process it owns; the
/// test reaps it at the end.
struct Owned(Child);

impl Owned {
    fn sleep() -> Owned {
        Owned(Command::new("sleep").arg("600").spawn().expect("sleep"))
    }
    fn pid(&self) -> u32 {
        self.0.id()
    }
    /// End the process without reaping it: the pid stays this child's, as
    /// a zombie, until the drop reaps it.
    fn end(&mut self) {
        self.0.kill().expect("kill");
        // The kernel turns the process into a zombie once the signal
        // lands; wait on that state, read as the runtime reads it, without
        // reaping it.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while matches!(
            agent_runtime::process::identity(self.pid()),
            agent_runtime::reading::Reading::Live(_)
        ) {
            assert!(
                std::time::Instant::now() < deadline,
                "the child did not end"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A run directory as a validation run leaves it: its `start` record and
/// the files the row plants.
fn run_dir(path: &str, files: &[(&str, String)]) -> PathBuf {
    let dir = PathBuf::from(path);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("start"), format!("start={NOW_SECS}\nhead=abc\n")).unwrap();
    for (name, text) in files {
        fs::write(dir.join(name), text).unwrap();
    }
    dir
}

fn state_of(report: &Report, run_dir: &str) -> RunState {
    let Report::ReconcileRound(r) = report else {
        panic!("{report:?}")
    };
    r.runs
        .iter()
        .find(|run| run.run_dir == run_dir)
        .unwrap_or_else(|| panic!("no row for {run_dir} in {:?}", r.runs))
        .state
        .clone()
}

fn closed(outcome: StageOutcome, cause: RunCause, seconds: Option<u64>) -> RunState {
    RunState::Closed {
        outcome,
        cause,
        seconds,
    }
}

/// The reconcile closes every admitted run that will not
/// end on its own, with the word the host supports, keeps an unreadable run
/// open and reports it, and touches no cost. A run with no runtime job and
/// no sentinel is lost, whatever pid file stands beside it.
#[test]
fn reconcile_round_closes_every_ended_or_lost_run_and_keeps_an_unreadable_one_open() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().join("wt");
    fs::create_dir_all(worktree.join("tmp")).unwrap();
    let path = support::item_record(dir.path(), "KEN-4687");
    fs::write(
        &path,
        ITEM.replacen(
            &format!("\"worktree\": \"{WORKTREE}\""),
            &format!("\"worktree\": \"{}\"", worktree.display()),
            1,
        ),
    )
    .unwrap();
    assert_eq!(
        run(&path, &reconcile("no-such-round")).unwrap_err().key(),
        "round-unknown"
    );
    // Eight attempts of the round, each admitted at its own second.
    let mut runs = Vec::new();
    for i in 0..8 {
        let request = if i == 0 {
            admit(ROUND, None)
        } else {
            admit_next(ROUND)
        };
        runs.push(admitted(run_at(&path, &request, NOW_SECS + i).unwrap()).run_dir);
    }
    let [
        pidded,
        refused,
        failing,
        bounded,
        passing,
        unlaunched,
        garbled,
        skewed,
    ] = <[String; 8]>::try_from(runs).unwrap();
    // A pid file naming a live process and no sentinel.
    let mut live_child = Owned::sleep();
    run_dir(&pidded, &[("pid", format!("{}\n", live_child.pid()))]);
    // `refused`: the start was refused; the directory never came to be.
    let iso = |secs: u64| at(secs).iso();
    run_dir(
        &failing,
        &[
            ("pid", "1\n".to_owned()),
            ("exit", format!("guard-exit=1 at={}\n", iso(NOW_SECS + 60))),
            (
                "timing",
                format!(
                    "started-at={}\nended-at={}\nseconds=55\n",
                    iso(NOW_SECS + 5),
                    iso(NOW_SECS + 60)
                ),
            ),
        ],
    );
    run_dir(
        &bounded,
        &[(
            "exit",
            format!(
                "guard-exit=3 at={} verdict=no-verdict cause=host\n",
                iso(NOW_SECS + 70)
            ),
        )],
    );
    run_dir(
        &passing,
        &[("exit", format!("guard-exit=0 at={}\n", iso(NOW_SECS + 80)))],
    );
    run_dir(&unlaunched, &[]);
    run_dir(&garbled, &[("exit", "not a sentinel\n".to_owned())]);
    // A sentinel time before the stage started: a clock the runner and this
    // host disagree on yields to the reconcile's.
    run_dir(
        &skewed,
        &[("exit", format!("guard-exit=1 at={}\n", iso(ROUND_START)))],
    );
    // The cost row `dev-return check` writes for the round's receipt.
    let mut doc = object(&path);
    doc.insert(
        "validate_rounds".into(),
        json!([{"round_id": ROUND, "kind": "implement", "mode": "full", "seconds": 55}]),
    );
    fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    let cost = doc["validate_rounds"].clone();

    let applied = apply(&path, &reconcile(ROUND), &at(NOW_SECS + 100), LOCK).unwrap();
    let report = &applied.report;
    assert_eq!(
        state_of(report, &pidded),
        closed(StageOutcome::Lost, RunCause::PidUnrecorded, None)
    );
    assert_eq!(
        state_of(report, &refused),
        closed(StageOutcome::Stopped, RunCause::RunDirAbsent, None)
    );
    assert_eq!(
        state_of(report, &failing),
        closed(StageOutcome::Fail, RunCause::Sentinel, Some(55))
    );
    assert_eq!(
        state_of(report, &bounded),
        closed(StageOutcome::NoVerdict, RunCause::Sentinel, None)
    );
    assert_eq!(
        state_of(report, &passing),
        closed(StageOutcome::Pass, RunCause::Sentinel, None)
    );
    assert_eq!(
        state_of(report, &unlaunched),
        closed(StageOutcome::Lost, RunCause::PidUnrecorded, None)
    );
    assert!(
        matches!(state_of(report, &garbled), RunState::Unreadable { .. }),
        "{report:?}"
    );
    assert_eq!(
        state_of(report, &skewed),
        closed(StageOutcome::Fail, RunCause::Sentinel, None)
    );
    let after = object(&path);
    assert_eq!(after["validate_rounds"], cost, "the cost row stands");
    assert_eq!(
        after["stages"][0]["end"],
        Value::Null,
        "the round's own stage is the acceptance owner's to close"
    );
    let stages = validate_stages(&path);
    let stage = |dir: &str| {
        stages
            .iter()
            .find(|s| s.run_dir.as_deref() == Some(dir))
            .unwrap()
    };
    assert_eq!((stage(&garbled).end, stage(&garbled).outcome), (None, None));
    assert_eq!(stage(&garbled).cause, None);
    // Each close the reconcile makes keeps its cause on the stage, for a
    // wait that follows the run by its id after the reply is gone.
    let expected = {
        use RunCause::{PidUnrecorded, RunDirAbsent, Sentinel};
        use StageOutcome::{Fail, Lost, NoVerdict, Pass, Stopped};
        let t = NOW_SECS;
        [
            (&pidded, Lost, t + 100, PidUnrecorded),
            (&refused, Stopped, t + 100, RunDirAbsent),
            (&failing, Fail, t + 60, Sentinel),
            (&bounded, NoVerdict, t + 70, Sentinel),
            (&passing, Pass, t + 80, Sentinel),
            (&unlaunched, Lost, t + 100, PidUnrecorded),
            (&skewed, Fail, t + 100, Sentinel),
        ]
    };
    for (dir, outcome, end, cause) in expected {
        let s = stage(dir);
        assert_eq!(
            (s.outcome, s.end, s.cause),
            (Some(outcome), Some(end), Some(cause)),
            "{dir}"
        );
        assert!(
            s.start <= NOW_SECS + 8,
            "{dir}: the admission's start stands"
        );
    }
    for row in after["stages"].as_array().unwrap().iter().skip(1) {
        let row = row.as_object().unwrap();
        let open = row["end"].is_null();
        let expected: &[&str] = if open {
            &["kind", "round_id", "start", "end", "run_dir"]
        } else {
            &[
                "kind", "round_id", "start", "end", "run_dir", "outcome", "cause",
            ]
        };
        assert_eq!(keys(row), expected, "{}", row["run_dir"]);
    }

    // A repeat reads only what stands open: the unreadable run; the closed
    // runs keep their words and are not rows.
    let again = run_at(&path, &reconcile(ROUND), NOW_SECS + 200).unwrap();
    let Report::ReconcileRound(r) = &again.report else {
        panic!("{:?}", again.report)
    };
    let open: Vec<&str> = r.runs.iter().map(|run| run.run_dir.as_str()).collect();
    assert_eq!(open, [garbled.as_str()]);
    assert_eq!(stage(&failing).end, Some(NOW_SECS + 60));
    assert_eq!(validate_stages(&path), stages, "the repeat wrote nothing");
    live_child.end();
    // A round with nothing open reconciles to no rows.
    let path = item_file(dir.path());
    let none = run(&path, &reconcile(ROUND)).unwrap();
    let Report::ReconcileRound(r) = &none.report else {
        panic!("{:?}", none.report)
    };
    assert!(r.runs.is_empty());
}

/// `.verification` is `{head, verdict, reason, source, at}`,
/// appended on the first write and replaced in place by a later one; a
/// word that is no verdict, a wait's `pending` among them, writes
/// nothing.
#[test]
fn record_verification_writes_the_record_once_and_a_later_write_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let before = object(&path);
    let verify = |round: Option<&str>, head: &str, verdict: &str| {
        Request::RecordVerification(RecordVerification {
            round_id: round.map(str::to_owned),
            head: head.into(),
            verdict: verdict.into(),
            reason: format!(
                "no CI configured: no active workflows and no required checks on main ({verdict})"
            ),
            source: "verify-pr".into(),
        })
    };
    let first = apply(
        &path,
        &verify(None, "a".repeat(40).as_str(), "none"),
        &env(),
        LOCK,
    )
    .unwrap();
    let Report::RecordVerification(a) = first.report else {
        panic!("{:?}", first.report)
    };
    assert!(!a.replaced);
    assert_eq!(a.verdict, "none");
    assert_eq!(a.at, env().iso());
    let after = object(&path);
    let mut expected_keys = keys(&before);
    expected_keys.push("verification".to_owned());
    assert_eq!(keys(&after), expected_keys, "the record is appended once");
    for (key, value) in &before {
        assert_eq!(&after[key], value, "{key}");
    }
    let record = after["verification"].as_object().unwrap();
    assert_eq!(keys(record), ["head", "verdict", "reason", "source", "at"]);
    assert_eq!(record["head"], "a".repeat(40));
    assert_eq!(record["verdict"], "none");
    assert_eq!(record["source"], "verify-pr");
    assert_eq!(record["at"], env().iso());

    // A later head's verdict replaces the record where it stands.
    let later = at(NOW_SECS + 90);
    let second = apply(
        &path,
        &verify(None, "b".repeat(40).as_str(), "pass"),
        &later,
        LOCK,
    )
    .unwrap();
    let Report::RecordVerification(b) = second.report else {
        panic!("{:?}", second.report)
    };
    assert!(b.replaced);
    assert_eq!(b.at, later.iso());
    let again = object(&path);
    assert_eq!(keys(&again), keys(&after), "one record, in its place");
    assert_eq!(again["verification"]["head"], "b".repeat(40));
    assert_eq!(again["verification"]["verdict"], "pass");
    assert_eq!(again["verification"]["at"], later.iso());

    // A word that is no verdict is refused and writes nothing: a wait's
    // `pending` names a wait that ended without a result.
    let text = fs::read_to_string(&path).unwrap();
    for word in ["pending", "green", "PASS", ""] {
        let err = run(&path, &verify(None, "c".repeat(40).as_str(), word)).unwrap_err();
        assert_eq!(err.key(), "verdict-invalid", "{word:?}");
        assert_eq!(
            err.fields(),
            vec![("verdict".to_owned(), word.to_owned())],
            "{word:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "{word:?}");
    }
    // A round named must be one the item ran.
    let err = run(
        &path,
        &verify(Some("no-such-round"), "d".repeat(40).as_str(), "fail"),
    )
    .unwrap_err();
    assert_eq!(err.key(), "round-unknown");
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    let bound = run(&path, &verify(Some(ROUND), "d".repeat(40).as_str(), "fail")).unwrap();
    let Report::RecordVerification(c) = bound.report else {
        panic!("{:?}", bound.report)
    };
    assert!(c.replaced);
    assert_eq!(object(&path)["verification"]["verdict"], "fail");
}

/// A handoff names the round it leaves open; the same content recorded again is
/// the same operation and writes nothing, other content needs `supersede`; the
/// continuing session resumes that same round, stamped once, and reads the
/// admitted run it waits on instead of starting a new one; and that session's
/// own handoff, the hook's printed request or its model-switch supersede,
/// replaces the consumed record whole and stands.
#[test]
fn a_handoff_is_recorded_once_per_content_and_resumed_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let text = fs::read_to_string(&path).unwrap();
    // No record stands: nothing to resume, nothing written.
    let err = run(&path, &resume()).unwrap_err();
    assert_eq!(err.key(), "handoff-none");
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    // The round named must be one the item ran.
    let err = run(&path, &handoff(Some("no-such-round"), None, None)).unwrap_err();
    assert_eq!(err.key(), "round-unknown");
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    // The stamp rule on written_at.
    for (given, key) in [
        ("2026-01-29 15:20:00Z", "handoff-written-at-invalid"),
        ("soon", "handoff-written-at-invalid"),
        ("2026-01-29T15:20:01Z", "handoff-written-at-future"),
    ] {
        let err = apply(
            &path,
            &handoff(Some(ROUND), None, Some(given)),
            &env(),
            LOCK,
        )
        .unwrap_err();
        assert_eq!(err.key(), key, "{given}");
        assert_eq!(err.fields()[0], ("written_at".to_owned(), given.to_owned()));
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "{given}");
    }

    let a = admitted(apply(&path, &admit(ROUND, None), &env(), LOCK).unwrap());
    let before = object(&path);
    // A past written_at is kept on the first write.
    let past = "2026-01-29T15:00:00Z";
    let written = apply(
        &path,
        &handoff(Some(ROUND), Some(Relaunch::Fresh), Some(past)),
        &at(NOW_SECS + 10),
        LOCK,
    )
    .unwrap();
    let Report::RecordHandoff(h) = written.report else {
        panic!("{:?}", written.report)
    };
    assert!(!h.replaced);
    assert!(h.recorded_now);
    assert_eq!(h.round_id.as_deref(), Some(ROUND));
    assert_eq!(h.written_at, past);
    let after = object(&path);
    let mut expected_keys = keys(&before);
    expected_keys.push("handoff".to_owned());
    assert_eq!(keys(&after), expected_keys, "the record is appended once");
    let record = after["handoff"].as_object().unwrap();
    assert_eq!(
        keys(record),
        [
            "round_id",
            "merged",
            "remaining",
            "branch",
            "worktree",
            "open_pr",
            "traps",
            "context",
            "relaunch",
            "written_at",
        ]
    );
    assert_eq!(record["round_id"], ROUND);
    assert_eq!(record["relaunch"], "fresh");
    assert_eq!(record["written_at"], past);
    assert_eq!(record["merged"], json!(["#2714"]));
    assert_eq!(record["context"]["decision"], "handoff");
    assert!(
        record.get("resumed_at").is_none(),
        "a standing record carries no resumed_at, as the standing-handoff readers read one"
    );
    // The same content again, later and without a stamp, is the same
    // operation: nothing written, the standing stamp reported.
    let repeat = run_at(
        &path,
        &handoff(Some(ROUND), Some(Relaunch::Fresh), None),
        NOW_SECS + 20,
    )
    .unwrap();
    let Report::RecordHandoff(k) = repeat.report else {
        panic!("{:?}", repeat.report)
    };
    assert!(!k.replaced);
    assert!(!k.recorded_now);
    assert_eq!(k.written_at, past);
    assert_eq!(object(&path)["handoff"], after["handoff"]);

    // The resume stamps the record and names what continues: the round,
    // its relaunch route, the remaining steps and the admitted open run.
    let resumed = apply(&path, &resume(), &at(NOW_SECS + 600), LOCK).unwrap();
    let Report::ResumeHandoff(r) = resumed.report else {
        panic!("{:?}", resumed.report)
    };
    assert!(r.resumed_now);
    assert_eq!(r.resumed_at, NOW_SECS + 600);
    assert_eq!(r.round_id.as_deref(), Some(ROUND));
    assert_eq!(r.relaunch, Some(Relaunch::Fresh));
    assert_eq!(r.remaining, vec!["merge-pr § 5 step 3".to_owned()]);
    assert_eq!(
        r.open_runs,
        vec![OpenRun {
            run_dir: a.run_dir.clone(),
            outcome: None,
        }]
    );
    let record = object(&path)["handoff"].as_object().unwrap().clone();
    assert_eq!(record["resumed_at"], NOW_SECS + 600);
    assert_eq!(record["written_at"], past);
    assert_eq!(
        item(&path).stages.len(),
        2,
        "a resume opens no round and admits no run"
    );
    // The second resume is a no-op reporting the first stamp.
    let again = run_at(&path, &resume(), NOW_SECS + 900).unwrap();
    let Report::ResumeHandoff(r2) = again.report else {
        panic!("{:?}", again.report)
    };
    assert!(!r2.resumed_now);
    assert_eq!(r2.resumed_at, NOW_SECS + 600);
    assert_eq!(object(&path)["handoff"]["resumed_at"], NOW_SECS + 600);
    // The relaunch the resume started hands off in turn: its record, here
    // the same content again, replaces the consumed one whole, with no
    // resume stamp, so it stands.
    let relaunched = run_at(
        &path,
        &handoff(Some(ROUND), Some(Relaunch::Fresh), None),
        NOW_SECS + 910,
    )
    .unwrap();
    let Report::RecordHandoff(k) = relaunched.report else {
        panic!("{:?}", relaunched.report)
    };
    assert!(k.replaced);
    assert!(k.recorded_now);
    assert_eq!(k.written_at, at(NOW_SECS + 910).iso());
    let record = object(&path)["handoff"].as_object().unwrap().clone();
    assert!(
        record.get("resumed_at").is_none(),
        "the relaunch's own record stands"
    );
    // Other content over an unconsumed record refuses, naming the fields, and
    // writes nothing.
    let other = |supersede| {
        handoff_with(
            Some(ROUND),
            Some(Relaunch::Fresh),
            None,
            "merge-pr § 5 step 4",
            supersede,
        )
    };
    let err = run_at(&path, &other(false), NOW_SECS + 920).unwrap_err();
    assert_eq!(err.key(), "handoff-differs");
    assert_eq!(
        err.fields(),
        vec![
            ("path".to_owned(), path.display().to_string()),
            ("fields".to_owned(), "remaining".to_owned()),
        ]
    );
    assert_eq!(object(&path)["handoff"], Value::Object(record.clone()));
    // Asked to supersede, the write replaces the content and stamps anew.
    let superseded = apply(&path, &other(true), &at(NOW_SECS + 930), LOCK).unwrap();
    let Report::RecordHandoff(s) = superseded.report else {
        panic!("{:?}", superseded.report)
    };
    assert!(s.replaced);
    assert!(s.recorded_now);
    assert_eq!(s.written_at, at(NOW_SECS + 930).iso());
    let record = object(&path)["handoff"].as_object().unwrap().clone();
    assert_eq!(record["remaining"], json!(["merge-pr § 5 step 4"]));
    assert_eq!(record["written_at"], at(NOW_SECS + 930).iso());
    assert_eq!(keys(&record)[9..], ["written_at".to_owned()]);
    // Over a consumed record, other content stands with or without
    // `supersede`: the lane's printed request carries none, the model-switch
    // handoff asks it.
    for (supersede, remaining, secs) in [
        (false, "merge-pr § 5 step 5", NOW_SECS + 940),
        (true, "merge-pr § 5 step 6", NOW_SECS + 960),
    ] {
        run_at(&path, &resume(), secs).unwrap();
        let next = handoff_with(
            Some(ROUND),
            Some(Relaunch::Fresh),
            None,
            remaining,
            supersede,
        );
        let written = run_at(&path, &next, secs + 10).unwrap();
        let Report::RecordHandoff(w) = written.report else {
            panic!("{:?}", written.report)
        };
        assert!(w.replaced && w.recorded_now, "supersede={supersede}");
        let record = object(&path)["handoff"].as_object().unwrap().clone();
        assert_eq!(
            record["remaining"],
            json!([remaining]),
            "supersede={supersede}"
        );
        assert!(
            record.get("resumed_at").is_none(),
            "supersede={supersede}: the new record stands"
        );
    }
    // Once the run closed, a resume still names it, now by its recorded
    // outcome: the continuation reuses the run its job ended rather than
    // starting a new one.
    run(
        &path,
        &accept(ROUND, Some(&a.run_dir), StageOutcome::Lost, None),
    )
    .unwrap();
    let after_close = run(&path, &resume()).unwrap();
    let Report::ResumeHandoff(r3) = after_close.report else {
        panic!("{:?}", after_close.report)
    };
    assert_eq!(
        r3.open_runs,
        vec![OpenRun {
            run_dir: a.run_dir.clone(),
            outcome: Some(StageOutcome::Lost),
        }]
    );
    // The round's next attempt admitted beside the lost one (a recovery
    // round's shape): the runs are listed newest first, so the
    // continuation's first is the attempt still to read.
    let next = admitted(run_at(&path, &admit_next(ROUND), NOW_SECS + 1000).unwrap());
    let later = run_at(&path, &resume(), NOW_SECS + 1100).unwrap();
    let Report::ResumeHandoff(r4) = later.report else {
        panic!("{:?}", later.report)
    };
    assert_eq!(
        r4.open_runs,
        vec![
            OpenRun {
                run_dir: next.run_dir.clone(),
                outcome: None,
            },
            OpenRun {
                run_dir: a.run_dir.clone(),
                outcome: Some(StageOutcome::Lost),
            },
        ],
        "newest first"
    );

    // A record `workflow-state set handoff` writes names no round and no
    // route and carries `resumed_at: null`; the resume still stamps it, and
    // a supersede of an unresumed one carries no stamp over.
    let unrouted = support::item_record(dir.path(), "KEN-3");
    let mut doc: Document = serde_json::from_str(ITEM).unwrap();
    doc.insert(
        "handoff".into(),
        json!({
            "merged": [], "remaining": ["submit-pr § 2"], "branch": "b", "worktree": "/w",
            "open_pr": null, "traps": [], "context": null, "written_at": "2026-01-29T15:00:00Z",
            "resumed_at": null
        }),
    );
    fs::write(&unrouted, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    let superseded = run(&unrouted, &other(true)).unwrap();
    let Report::RecordHandoff(s) = superseded.report else {
        panic!("{:?}", superseded.report)
    };
    assert!(s.replaced);
    assert!(
        object(&unrouted)["handoff"].get("resumed_at").is_none(),
        "an unresumed record superseded stays unresumed"
    );
    fs::write(&unrouted, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    let resumed = run(&unrouted, &resume()).unwrap();
    let Report::ResumeHandoff(l) = resumed.report else {
        panic!("{:?}", resumed.report)
    };
    assert!(l.resumed_now);
    assert_eq!(l.round_id, None);
    assert_eq!(l.relaunch, None);
    assert_eq!(l.remaining, vec!["submit-pr § 2".to_owned()]);
    assert_eq!(l.open_runs, Vec::<OpenRun>::new());
    assert_eq!(object(&unrouted)["handoff"]["resumed_at"], NOW_SECS);
}

// --- the binary: the wire names a workflow writes ------------------------

fn op(path: &Path, request: &Path) -> Output {
    support::isolated()
        .args(["op", "--file"])
        .arg(path)
        .arg("--request")
        .arg(request)
        .output()
        .unwrap()
}

fn reply(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "no reply: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn first_stderr_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

/// The workflows write these requests as JSON files: the `op` words, the
/// `attempt`, `outcome`, `end` and `supersede` fields and the reply's
/// `run_id`, `run_dir`, `outcome` and `state` names are the contract they
/// read.
#[test]
fn op_admits_closes_reconciles_and_hands_off_a_round_through_the_wire_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let admit = write(
        dir.path(),
        "admit.json",
        &format!(r#"{{"op": "record-validation-admission", "round_id": "{ROUND}"}}"#),
    );
    let out = op(&path, &admit);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["op"], "record-validation-admission");
    assert_eq!(report["minted"], true);
    assert_eq!(report["admitted_now"], true);
    let run_id = report["run_id"].as_str().unwrap().to_owned();
    let run_dir = report["run_dir"].as_str().unwrap().to_owned();
    assert_eq!(run_dir, format!("{WORKTREE}/tmp/dev-validate-{run_id}"));
    // The same request file again is the same admission.
    let out = op(&path, &admit);
    assert!(out.status.success());
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["admitted_now"], false);
    assert_eq!(report["run_dir"], run_dir);

    // A stale end artifact is refused on the keyed line with the bounds.
    let stale_artifact = artifact(dir.path(), "review-stale.json", 1);
    let stale = write(
        dir.path(),
        "stale.json",
        &format!(
            r#"{{"op": "accept-result", "round_id": "{ROUND}", "run_dir": "{run_dir}", "outcome": "fail", "end": {{"from_artifact": "{}"}}}}"#,
            stale_artifact.display()
        ),
    );
    let out = op(&path, &stale);
    assert_eq!(out.status.code(), Some(1));
    let line = first_stderr_line(&out);
    assert!(
        line.starts_with(&format!(
            "orch-runtime: end-out-of-range round_id={ROUND} end=1 start="
        )),
        "{line}"
    );
    assert_eq!(reply(&out)["refusal"]["key"], "end-out-of-range");
    // A word that is no outcome is not a request, and neither is a close
    // without one: no word is assumed.
    for (name, text) in [
        (
            "green.json",
            format!(r#"{{"op": "accept-result", "round_id": "{ROUND}", "outcome": "green"}}"#),
        ),
        (
            "wordless.json",
            format!(r#"{{"op": "accept-result", "round_id": "{ROUND}"}}"#),
        ),
    ] {
        let request = write(dir.path(), name, &text);
        let out = op(&path, &request);
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert_eq!(reply(&out)["refusal"]["key"], "request-invalid", "{name}");
        let state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(state["stages"][0]["end"], Value::Null, "{name}");
    }

    let close = write(
        dir.path(),
        "close.json",
        &format!(
            r#"{{"op": "accept-result", "round_id": "{ROUND}", "run_dir": "{run_dir}", "outcome": "no-verdict"}}"#
        ),
    );
    let out = op(&path, &close);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["op"], "accept-result");
    assert_eq!(report["kind"], "validate");
    assert_eq!(report["outcome"], "no-verdict");
    assert_eq!(report["closed_now"], true);
    let state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(state["stages"][1]["outcome"], "no-verdict");
    assert_eq!(state["stages"][1]["run_dir"], run_dir);

    // The next attempt by name, then the reconcile: its directory was never
    // created, so it closes stopped.
    let next = write(
        dir.path(),
        "next.json",
        &format!(
            r#"{{"op": "record-validation-admission", "round_id": "{ROUND}", "attempt": "next"}}"#
        ),
    );
    let out = op(&path, &next);
    assert!(out.status.success(), "{}", first_stderr_line(&out));
    let next_dir = reply(&out)["result"]["report"]["run_dir"].clone();
    assert_ne!(next_dir, run_dir);
    let reconcile = write(
        dir.path(),
        "reconcile.json",
        &format!(r#"{{"op": "reconcile-round", "round_id": "{ROUND}"}}"#),
    );
    let out = op(&path, &reconcile);
    assert!(out.status.success(), "{}", first_stderr_line(&out));
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["op"], "reconcile-round");
    assert_eq!(
        report["runs"],
        json!([{
            "run_dir": next_dir,
            "state": "closed",
            "outcome": "stopped",
            "cause": "run-dir-absent",
        }])
    );
    let state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(state["stages"][2]["outcome"], "stopped");

    let record = write(
        dir.path(),
        "handoff.json",
        &format!(
            r#"{{"op": "record-handoff", "round_id": "{ROUND}", "merged": [], "remaining": ["dev-start § 3"], "branch": "b", "worktree": "/w", "open_pr": null, "traps": [], "context": null, "relaunch": "fresh"}}"#
        ),
    );
    let out = op(&path, &record);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["op"], "record-handoff");
    assert_eq!(report["replaced"], false);
    assert_eq!(report["recorded_now"], true);
    assert!(report["written_at"].as_str().unwrap().ends_with('Z'));
    let out = op(&path, &record);
    assert!(out.status.success());
    assert_eq!(reply(&out)["result"]["report"]["recorded_now"], false);
    let other = write(
        dir.path(),
        "handoff-other.json",
        &format!(
            r#"{{"op": "record-handoff", "round_id": "{ROUND}", "merged": [], "remaining": ["dev-start § 4"], "branch": "b", "worktree": "/w", "open_pr": null, "traps": [], "context": null, "relaunch": "fresh"}}"#
        ),
    );
    let out = op(&path, &other);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(reply(&out)["refusal"]["key"], "handoff-differs");
    let superseding = write(
        dir.path(),
        "handoff-supersede.json",
        &format!(
            r#"{{"op": "record-handoff", "supersede": true, "round_id": "{ROUND}", "merged": [], "remaining": ["dev-start § 4"], "branch": "b", "worktree": "/w", "open_pr": null, "traps": [], "context": null, "relaunch": "fresh"}}"#
        ),
    );
    let out = op(&path, &superseding);
    assert!(out.status.success(), "{}", first_stderr_line(&out));
    assert_eq!(reply(&out)["result"]["report"]["replaced"], true);
    let resume = write(dir.path(), "resume.json", r#"{"op": "resume-handoff"}"#);
    let out = op(&path, &resume);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["op"], "resume-handoff");
    assert_eq!(report["round_id"], ROUND);
    assert_eq!(report["relaunch"], "fresh");
    assert_eq!(report["resumed_now"], true);
    // The round's runs the continuation has not consumed, each with its
    // outcome, newest first: the stopped next attempt, then the no-verdict
    // close.
    assert_eq!(
        report["open_runs"],
        json!([
            {"run_dir": next_dir, "outcome": "stopped"},
            {"run_dir": run_dir, "outcome": "no-verdict"},
        ])
    );
    assert_eq!(report["remaining"], json!(["dev-start § 4"]));
    let state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(state["handoff"]["resumed_at"].as_u64().is_some());
    let out = op(&path, &resume);
    assert!(out.status.success());
    assert_eq!(reply(&out)["result"]["report"]["resumed_now"], false);
}

/// The run directory of an admitted validation stage is read three-valued. A
/// directory that cannot be read (its parent refuses traversal) is no proof of
/// absence: the reconcile holds the stage open as unreadable, never closing it
/// `Stopped`; only a directory read `NotFound` closes it.
#[test]
fn an_unreadable_admitted_run_holds_the_stage_open() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let parent = dir.path().join("locked");
    let root = parent.join("run");
    fs::create_dir_all(&root).unwrap();
    let mut child = Owned::sleep();
    fs::write(root.join("pid"), format!("{}\n", child.pid())).unwrap();
    run(&path, &admit(ROUND, Some(root.to_str().unwrap()))).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
    let metadata = fs::metadata(&root).map(|_| ()).map_err(|e| e.kind());
    let result = run(&path, &reconcile(ROUND));
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    child.end();
    assert_eq!(
        metadata,
        Err(std::io::ErrorKind::PermissionDenied),
        "the fixture made the run directory unreadable"
    );
    let report = result.unwrap();
    assert!(
        validate_stages(&path).iter().all(|s| s.end.is_none()),
        "an unreadable run directory closed the stage: {:?}",
        report.report
    );
    // Removed, the directory reads absent and the stage closes `Stopped`.
    fs::remove_dir_all(&parent).unwrap();
    run(&path, &reconcile(ROUND)).unwrap();
    assert!(
        validate_stages(&path).iter().all(|s| s.end.is_some()),
        "a run directory read absent closes the stage"
    );
}

// ---------------------------------------------------------------------------
// The acceptance's authorization, the directed micro change and the round
// record's two fields.
// ---------------------------------------------------------------------------

use orch_runtime::state::{Authorization, AuthorizedBy};

fn authorized(by: AuthorizedBy, id: &str) -> Option<Authorization> {
    Some(Authorization { by, id: id.into() })
}

/// The round's own close as `pass`, under `authorization`.
fn accept_as(round: &str, authorization: Option<Authorization>) -> Request {
    Request::AcceptResult(AcceptResult {
        round_id: round.into(),
        run_dir: None,
        outcome: StageOutcome::Pass,
        end: None,
        authorization,
        summary_file: None,
        attachments: Vec::new(),
        summary_comment: None,
        pending_summary_attachments: None,
    })
}

fn accepted(applied: Applied) -> orch_runtime::ops::ResultAccepted {
    let Report::AcceptResult(a) = applied.report else {
        panic!("{:?}", applied.report)
    };
    a
}

fn begun(applied: Applied) -> orch_runtime::ops::RoundBegun {
    let Report::BeginRound(b) = applied.report else {
        panic!("{:?}", applied.report)
    };
    b
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn record_of(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// The default-branch summary reader requires these fields at the top
/// level of `summary_comment` in both the item record and a successful
/// acceptance reply.
#[derive(serde::Deserialize)]
struct PreviousSummaryComment {
    id: String,
    at: String,
    #[serde(default)]
    attachments: Vec<orch_runtime::state::Attachment>,
}

fn previous_summary_comment(
    record: &Value,
) -> Option<(String, String, Vec<orch_runtime::state::Attachment>)> {
    serde_json::from_value::<Option<PreviousSummaryComment>>(record["summary_comment"].clone())
        .unwrap()
        .map(|comment| (comment.id, comment.at, comment.attachments))
}

/// An acceptance records who accepted the step,
/// and the authorization is part of the acceptance's identity: a repeat
/// under the same one is the no-op a repeat is, one under another refuses
/// and leaves the record, and a close never gains an authorization after
/// the fact. The defect: a step re-authorized after its close, or two
/// authorities recorded for one close.
#[test]
fn an_acceptance_records_its_authorization_and_a_repeat_under_another_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let overseer = authorized(AuthorizedBy::Overseer, "sess-1");
    let a = accepted(run(&path, &accept_as(ROUND, overseer.clone())).unwrap());
    assert!(a.closed_now);
    assert_eq!(a.authorization, overseer);
    assert_eq!(a.summary_comment, None);
    assert_eq!(a.summary, None);
    let doc = object(&path);
    assert_eq!(
        keys(doc["stages"][0].as_object().unwrap()),
        [
            "kind",
            "round_id",
            "start",
            "end",
            "outcome",
            "authorization"
        ]
    );
    assert_eq!(
        doc["stages"][0]["authorization"],
        json!({"by": "overseer", "id": "sess-1"})
    );
    // The same authorization again is the repeat: nothing moves, the
    // record is reported; a repeat naming none reports the recorded one.
    let b = accepted(run_at(&path, &accept_as(ROUND, overseer.clone()), NOW_SECS + 60).unwrap());
    assert!(!b.closed_now);
    assert_eq!(b.authorization, overseer);
    let c = accepted(run(&path, &accept_as(ROUND, None)).unwrap());
    assert!(!c.closed_now);
    assert_eq!(c.authorization, overseer);
    // Another id, or another authority, refuses and leaves the record.
    for other in [
        authorized(AuthorizedBy::Overseer, "sess-2"),
        authorized(AuthorizedBy::OwnerDirective, "sess-1"),
    ] {
        let err = run(&path, &accept_as(ROUND, other.clone())).unwrap_err();
        assert_eq!(err.key(), "authorization-differs", "{other:?}");
        assert_eq!(
            object(&path)["stages"][0]["authorization"],
            json!({"by": "overseer", "id": "sess-1"}),
            "{other:?}"
        );
    }
    // A stage closed under no authorization is never re-authorized.
    let path = item_file(dir.path());
    run(&path, &accept_as(ROUND, None)).unwrap();
    let err = run(&path, &accept_as(ROUND, overseer)).unwrap_err();
    assert_eq!(err.key(), "authorization-differs");
    assert_eq!(object(&path)["stages"][0].get("authorization"), None);
}

/// An owner-directed micro change runs
/// under the item key `directive-<id>` (the hook's and the mailbox's item
/// alphabet admit no colon), its declared validation runs once as a
/// `validate` row closed on its verdict, and the round's own close names
/// the owner's directive by that id or refuses `authorization-missing`.
/// The defect: a directed change accepted on no one's authority, or under
/// another directive's.
#[test]
fn a_directed_items_acceptance_names_its_directive_or_refuses_authorization_missing() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let path = support::item_record(&state, "directive-m-7");
    fs::write(&path, ITEM).unwrap();
    // The directed round and its one run of the declared command: the run's
    // close is the runner's verdict and names no authorization.
    let round = begun(run(&path, &begin(RoundKind::Dev)).unwrap()).round_id;
    let a = admitted(run(&path, &admit(&round, None)).unwrap());
    let closed = accepted(
        run(
            &path,
            &accept(&round, Some(&a.run_dir), StageOutcome::Pass, None),
        )
        .unwrap(),
    );
    assert!(closed.closed_now);
    assert_eq!(closed.authorization, None);
    for (name, authorization) in [
        ("none", None),
        ("the overseer", authorized(AuthorizedBy::Overseer, "m-7")),
        (
            "another directive",
            authorized(AuthorizedBy::OwnerDirective, "m-8"),
        ),
    ] {
        let err = run(&path, &accept_as(&round, authorization)).unwrap_err();
        assert_eq!(err.key(), "authorization-missing", "{name}");
        assert_eq!(object(&path)["stages"][1]["end"], Value::Null, "{name}");
    }
    // On the wire the key names the file and the refusal names the
    // directive the item needs.
    let request = write(
        dir.path(),
        "accept.json",
        &format!(r#"{{"op": "accept-result", "round_id": "{round}", "outcome": "pass"}}"#),
    );
    let out = support::isolated()
        .arg("--state-dir")
        .arg(&state)
        .args(["op", "--item", "directive-m-7", "--request"])
        .arg(&request)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", first_stderr_line(&out));
    assert_eq!(
        first_stderr_line(&out),
        "orch-runtime: authorization-missing directive=m-7"
    );
    assert_eq!(reply(&out)["refusal"]["key"], "authorization-missing");
    let directed = authorized(AuthorizedBy::OwnerDirective, "m-7");
    let accepted_now = accepted(run(&path, &accept_as(&round, directed.clone())).unwrap());
    assert!(accepted_now.closed_now);
    assert_eq!(accepted_now.authorization, directed);
    let doc = object(&path);
    assert_eq!(
        doc["stages"][1]["authorization"],
        json!({"by": "owner-directive", "id": "m-7"})
    );
    assert_eq!(doc["stages"][2]["outcome"], "pass");
    assert_eq!(doc["stages"][2].get("authorization"), None);
}

/// An acceptance of `round` naming the summary file and `attachments`,
/// its request written beside the item's `path`, through the
/// `linear-comments` fixture as the tracker CLI with
/// `fixture_env` planted (`LINEAR_COMMENTS`, `LINEAR_COMMENTS_MORE`,
/// `LINEAR_LIST_STATUS`, `LINEAR_STATUS`, `LINEAR_SNAPSHOT`, `LINEAR_KILL`),
/// its calls appended to `log`.
fn accept_posting(
    path: &Path,
    log: &Path,
    summary: &Path,
    attachments: &[&Path],
    round: &str,
    name: &str,
    fixture_env: &[(&str, &str)],
) -> Output {
    let attachments: Vec<String> = attachments
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let request = write(
        path.parent().unwrap(),
        name,
        &format!(
            r#"{{"op": "accept-result", "round_id": "{round}", "outcome": "pass", "authorization": {{"by": "overseer", "id": "sess-1"}}, "summary_file": "{}", "attachments": {}}}"#,
            summary.display(),
            json!(attachments)
        ),
    );
    let mut cmd = support::isolated();
    cmd.args(["op", "--file"])
        .arg(path)
        .arg("--request")
        .arg(&request)
        .env(
            "OVERSEE_WATCH_TRACKER",
            support::fixtures().join("linear-comments/linear.sh"),
        )
        .env("LINEAR_LOG", log)
        .env("LINEAR_STATE", path);
    for (key, value) in fixture_env {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

/// The report of an acceptance that succeeded.
fn accepted_report(out: &Output) -> Value {
    assert!(out.status.success(), "{}", first_stderr_line(out));
    reply(out)["result"]["report"].clone()
}

/// A new dev round on the item, its id.
fn next_round(dir: &Path, path: &Path) -> String {
    let begin = write(dir, "begin.json", r#"{"op": "begin-round", "kind": "dev"}"#);
    let out = op(path, &begin);
    assert!(out.status.success(), "{}", first_stderr_line(&out));
    reply(&out)["result"]["report"]["round_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A comment as the CLI's `comments list` answers it, created at `at`.
fn listed(id: &str, body: &str, at: &str) -> Value {
    json!({"id": id, "body": body, "user": "", "user_email": "", "created_at": at, "updated_at": at})
}

/// The link line the fixture appends under a created comment's body for
/// one `--attach`, and the record it reads back as.
fn fixture_link(asset: &str) -> (String, Value) {
    let name = asset.rsplit('/').next().unwrap();
    let url = format!("https://uploads.linear.app/fixture/{asset}");
    (
        format!("![{name}]({url})"),
        json!({"name": name, "url": url, "image": true}),
    )
}

/// One Completion Summary per item, posted by the acceptance after its close
/// committed, created on the item's first acceptance where the item's comment
/// list names none, and updated in place by the recorded id on every later one,
/// with no list once an id is recorded; a refused post is in the reply and the
/// acceptance stands. The defect: a comment per acceptance, a post before the
/// close, a create with no list before it, a created comment not updated in
/// place, or a refused post failing the acceptance.
#[test]
fn two_acceptances_of_one_item_post_one_summary_comment_the_second_an_update_by_the_recorded_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let snapshot = dir.path().join("at-first-post.json");
    let summary = write(
        dir.path(),
        "completion-summary-KEN-4687.md",
        "## Completion Summary\n\nround one\n",
    );
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        ROUND,
        "first.json",
        &[("LINEAR_SNAPSHOT", snapshot.to_str().unwrap())],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(
        report["authorization"],
        json!({"by": "overseer", "id": "sess-1"})
    );
    assert_eq!(report["summary"]["posted"], "created");
    assert_eq!(report["summary"]["id"], "cmt-1");
    assert_eq!(report["summary_comment"]["id"], "cmt-1");
    let state = record_of(&path);
    assert_eq!(state["summary_comment"]["id"], "cmt-1");
    assert_eq!(state["summary_comment"].get("attachments"), None);
    assert!(
        state["summary_comment"]["at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert_eq!(state["stages"][0]["outcome"], "pass");
    // The close was committed before the comment went out, with no id yet.
    let at_post = record_of(&snapshot);
    assert_eq!(at_post["stages"][0]["outcome"], "pass");
    assert_eq!(at_post.get("summary_comment"), None);
    assert_eq!(
        lines(&log),
        [
            "comments list KEN-4687 --format=safe".to_owned(),
            format!("comments create KEN-4687 --body-file {}", summary.display()),
            "body ## Completion Summary".to_owned(),
        ]
    );
    // The next round's acceptance updates the one comment by its id, with
    // no list; with no attachment recorded the summary file is the body.
    let second = next_round(dir.path(), &path);
    fs::write(&summary, "## Completion Summary\n\nround two\n").unwrap();
    let out = accept_posting(&path, &log, &summary, &[], &second, "second.json", &[]);
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "updated");
    assert_eq!(report["summary"]["id"], "cmt-1");
    let posts = lines(&log);
    assert_eq!(posts.len(), 5, "{posts:?}");
    assert_eq!(
        posts[3],
        format!("comments update cmt-1 --body-file {}", summary.display())
    );
    let state = record_of(&path);
    assert_eq!(state["summary_comment"]["id"], "cmt-1");
    assert_eq!(state["stages"][1]["outcome"], "pass");
    // A refused post: the acceptance stands, the reply says why, and the
    // record keeps its comment.
    let third = next_round(dir.path(), &path);
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        &third,
        "third.json",
        &[("LINEAR_STATUS", "3")],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    let cause = report["summary"]["cause"].as_str().unwrap();
    assert!(cause.starts_with("summary-update: exit 3"), "{cause}");
    let state = record_of(&path);
    assert_eq!(state["stages"][2]["outcome"], "pass");
    assert_eq!(state["summary_comment"]["id"], "cmt-1");
    assert_eq!(lines(&log).len(), 7);
}

/// Later acceptances send new screenshots to the same summary, including
/// when the recorded comment predates any attachments. A failed tracker
/// update keeps the confirmed links and leaves the screenshot eligible
/// for retry.
#[test]
fn an_acceptance_appends_screenshots_to_the_recorded_summary_comment() {
    for with_prior in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
        let log = dir.path().join("linear.log");
        let first_body = "## Completion Summary\n\nround one\n";
        let summary = write(dir.path(), "completion-summary-KEN-4687.md", first_body);
        let a = write(dir.path(), "a.png", "PNG");
        let (link_a, record_a) = fixture_link("a.png");
        let old_files = [a.as_path()];
        let old_files: &[&Path] = if with_prior { &old_files } else { &[] };
        let out = accept_posting(&path, &log, &summary, old_files, ROUND, "first.json", &[]);
        let report = accepted_report(&out);
        assert_eq!(report["summary"]["posted"], "created");
        assert_eq!(report["summary"]["id"], "cmt-1");
        let mut links = Vec::new();
        if with_prior {
            links.push(record_a);
        }
        let before = record_of(&path)["summary_comment"].clone();
        let previous = previous_summary_comment(&report);
        assert_eq!(
            before["attachments"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            links
        );

        let second = next_round(dir.path(), &path);
        let b = write(dir.path(), "b.png", "PNG");
        let (_, record_b) = fixture_link("b.png");
        let rewritten = "## Completion Summary\n\nround two\n";
        fs::write(&summary, rewritten).unwrap();

        let body = if with_prior {
            summary.with_extension("linear.md")
        } else {
            summary.clone()
        };
        let mut calls = vec![
            format!(
                "comments update cmt-1 --body-file {} --attach {}",
                body.display(),
                b.display()
            ),
            "body ## Completion Summary".to_owned(),
        ];
        if with_prior {
            calls.push(format!("link {link_a}"));
        }
        let log_start = lines(&log).len();
        let out = accept_posting(
            &path,
            &log,
            &summary,
            &[&b],
            &second,
            "refused.json",
            &[("LINEAR_STATUS", "5")],
        );
        assert_eq!(lines(&log)[log_start..], calls);
        let report = accepted_report(&out);
        assert_eq!(report["closed_now"], true);
        assert_eq!(report["summary"]["posted"], "failed");
        let state = record_of(&path);
        assert_eq!(previous_summary_comment(&state), previous);
        assert_eq!(previous_summary_comment(&report), previous);
        assert_eq!(
            state["summary_comment"]["attachment_rounds"],
            before["attachment_rounds"]
        );
        assert_eq!(state["pending_summary_attachments"]["round"], second);
        assert!(report.get("pending_summary_attachments").is_none());

        let live = if with_prior {
            format!("{}\n\n{link_a}\n", first_body.trim_end())
        } else {
            first_body.to_owned()
        };
        let list = json!([listed("cmt-1", &live, "2026-11-01T10:00:00.000Z")]);
        let log_start = lines(&log).len();
        let out = accept_posting(
            &path,
            &log,
            &summary,
            &[&b],
            &second,
            "second.json",
            &[("LINEAR_COMMENTS", &list.to_string())],
        );
        let report = accepted_report(&out);
        assert_eq!(report["closed_now"], false);
        assert_eq!(report["summary"]["posted"], "updated");
        assert_eq!(report["summary"]["id"], "cmt-1");
        assert_eq!(
            lines(&log)[log_start],
            "comments list KEN-4687 --format=safe"
        );
        assert_eq!(lines(&log)[log_start + 1..], calls);
        if with_prior {
            assert_eq!(
                fs::read_to_string(&body).unwrap(),
                format!("{}\n\n{link_a}\n", rewritten.trim_end())
            );
        }
        links.push(record_b);
        let state = record_of(&path);
        assert_eq!(state["summary_comment"]["attachments"], json!(links));
        assert_eq!(state["summary_comment"]["at"], report["summary"]["at"]);
        assert_eq!(state["stages"][1]["outcome"], "pass");

        let log_start = lines(&log).len();
        let out = accept_posting(&path, &log, &summary, &[&b], &second, "repeat.json", &[]);
        assert_eq!(accepted_report(&out)["summary"]["posted"], "updated");
        let body = summary.with_extension("linear.md");
        assert_eq!(
            lines(&log)[log_start],
            format!("comments update cmt-1 --body-file {}", body.display())
        );
        assert_eq!(
            record_of(&path)["summary_comment"]["attachments"],
            json!(links)
        );
    }
}

/// A later round can reuse the same path for a different screenshot.
/// Replaying either round keeps the two confirmed links.
#[test]
fn an_acceptance_replay_keeps_attachment_receipts_from_earlier_rounds() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let summary = write(
        dir.path(),
        "summary.md",
        "## Completion Summary\n\nRound one\n",
    );
    let shot = write(dir.path(), "shot.png", "first screenshot");
    let (_, first_link) = fixture_link("first/shot.png");
    let (_, second_link) = fixture_link("second/shot.png");
    let first = accept_posting(
        &path,
        &log,
        &summary,
        &[&shot],
        ROUND,
        "first.json",
        &[("LINEAR_ASSET_PREFIX", "first/")],
    );
    assert_eq!(accepted_report(&first)["summary"]["posted"], "created");

    let second = next_round(dir.path(), &path);
    fs::write(&shot, "second screenshot").unwrap();
    let output = accept_posting(
        &path,
        &log,
        &summary,
        &[&shot],
        &second,
        "second.json",
        &[("LINEAR_ASSET_PREFIX", "second/")],
    );
    assert_eq!(accepted_report(&output)["summary"]["posted"], "updated");
    let expected_links = json!([first_link, second_link]);
    assert_eq!(
        record_of(&path)["summary_comment"]["attachments"],
        expected_links
    );

    for round in [ROUND, &second] {
        let start = lines(&log).len();
        let output = accept_posting(&path, &log, &summary, &[&shot], round, "replay.json", &[]);
        assert_eq!(accepted_report(&output)["summary"]["posted"], "updated");
        assert_eq!(
            lines(&log)[start],
            format!(
                "comments update cmt-1 --body-file {}",
                summary.with_extension("linear.md").display()
            )
        );
        assert_eq!(
            record_of(&path)["summary_comment"]["attachments"],
            expected_links
        );
    }
}

/// Linear applied the second round's update before its response was lost.
/// A third round with no files keeps both links. A failed read leaves the
/// uncertainty in place and sends no replacement.
#[test]
fn an_acceptance_reconciles_an_unconfirmed_attachment_update_before_replacing_the_summary() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let summary = write(
        dir.path(),
        "summary.md",
        "## Completion Summary\n\nRound one\n",
    );
    let a = write(dir.path(), "a.png", "PNG");
    let b = write(dir.path(), "b.png", "PNG");
    let (link_a, record_a) = fixture_link("a.png");
    let (link_b, record_b) = fixture_link("b.png");
    let first = accept_posting(&path, &log, &summary, &[&a], ROUND, "first.json", &[]);
    assert_eq!(accepted_report(&first)["summary"]["posted"], "created");
    let second = next_round(dir.path(), &path);
    fs::write(&summary, "## Completion Summary\n\nRound two\n").unwrap();
    let applied_body = dir.path().join("applied.md");
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&b],
        &second,
        "second.json",
        &[("LINEAR_UNCONFIRMED_BODY", applied_body.to_str().unwrap())],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    let remote = fs::read_to_string(applied_body).unwrap();
    assert!(remote.ends_with(&format!("{link_b}\n")));
    let pending = record_of(&path)["pending_summary_attachments"].clone();
    assert_eq!(pending["round"], second);

    let third = next_round(dir.path(), &path);
    let rewritten = "## Completion Summary\n\nRound three\n";
    fs::write(&summary, rewritten).unwrap();
    let start = lines(&log).len();
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        &third,
        "unread.json",
        &[("LINEAR_LIST_STATUS", "5")],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    assert_eq!(
        lines(&log)[start..],
        ["comments list KEN-4687 --format=safe"]
    );
    assert_eq!(record_of(&path)["pending_summary_attachments"], pending);

    let list = json!([
        listed("cmt-1", &remote, "2026-11-01T10:00:00.000Z"),
        listed(
            "cmt-other",
            "## Completion Summary\n\nNewer unrelated comment\n",
            "2026-11-01T11:00:00.000Z"
        ),
    ]);
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        &third,
        "third.json",
        &[("LINEAR_COMMENTS", &list.to_string())],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], false);
    assert_eq!(report["summary"]["posted"], "updated");
    assert_eq!(report["summary"]["id"], "cmt-1");
    let body = summary.with_extension("linear.md");
    assert_eq!(
        fs::read_to_string(&body).unwrap(),
        format!("{}\n\n{link_a}\n\n{link_b}\n", rewritten.trim_end())
    );

    let start = lines(&log).len();
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&b],
        &second,
        "second-replay.json",
        &[],
    );
    assert_eq!(accepted_report(&out)["summary"]["posted"], "updated");
    assert_eq!(
        lines(&log)[start],
        format!("comments update cmt-1 --body-file {}", body.display())
    );
    assert_eq!(
        record_of(&path)["summary_comment"]["attachments"],
        json!([record_a, record_b])
    );
}

/// A fix close posts and recovers its own screenshot-bearing comment even
/// while the Completion Summary has an unresolved attachment draft.
#[test]
fn a_fix_acceptance_keeps_the_completion_summary_and_recovers_its_own_comment() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let completion = write(
        dir.path(),
        "completion.md",
        "## Completion Summary\n\nOriginal implementation.\n",
    );
    let original_shot = write(dir.path(), "implementation.png", "PNG");
    let first = accept_posting(
        &path,
        &log,
        &completion,
        &[&original_shot],
        ROUND,
        "implementation.json",
        &[],
    );
    let (original_link, original_attachment) = fixture_link("implementation.png");
    let first = accepted_report(&first);
    assert_eq!(first["summary"]["id"], "cmt-1");
    assert_eq!(
        first["summary_comment"]["attachments"],
        json!([original_attachment])
    );

    let draft = next_round(dir.path(), &path);
    let draft_shot = write(dir.path(), "draft.png", "PNG");
    let out = accept_posting(
        &path,
        &log,
        &completion,
        &[&draft_shot],
        &draft,
        "draft.json",
        &[("LINEAR_STATUS", "5")],
    );
    assert_eq!(accepted_report(&out)["summary"]["posted"], "failed");
    let before = record_of(&path);
    assert_eq!(before["summary_comment"], first["summary_comment"]);
    assert_eq!(before["pending_summary_attachments"]["round"], draft);

    let original = listed(
        "cmt-1",
        &format!("## Completion Summary\n\nOriginal implementation.\n\n{original_link}"),
        first["summary"]["at"].as_str().unwrap(),
    );
    let round = next_round(dir.path(), &path);
    let heading = format!("## Fix Summary (round {round})");
    let fix_body = format!("{heading}\n\nReview fixes.");
    let fix = write(dir.path(), "fix.md", &fix_body);
    let fix_shot = write(dir.path(), "fix.png", "PNG");
    let applied_body = dir.path().join("applied-fix.md");
    let start = lines(&log).len();
    let out = accept_posting(
        &path,
        &log,
        &fix,
        &[&fix_shot],
        &round,
        "fix.json",
        &[
            ("LINEAR_COMMENTS", &json!([&original]).to_string()),
            ("LINEAR_UNCONFIRMED_BODY", applied_body.to_str().unwrap()),
        ],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    assert_eq!(report["summary_comment"], before["summary_comment"]);
    let during = record_of(&path);
    let calls = lines(&log);
    let [list, create, body] = &calls[start..] else {
        panic!(
            "expected a list and a single fix create: {:?}",
            &calls[start..]
        );
    };
    assert_eq!(list, "comments list KEN-4687 --format=safe");
    assert!(create.starts_with("comments create KEN-4687 --body-file "));
    assert!(create.ends_with(&format!(" --attach {}", fix_shot.display())));
    assert_eq!(body, &format!("body {heading}"));
    let remote_fix = fs::read_to_string(applied_body).unwrap();
    let (fix_link, _) = fixture_link("fix.png");
    assert_eq!(remote_fix, format!("{fix_body}\n\n{fix_link}\n"));

    let stamp = "2026-11-01T10:00:00.000Z";
    let live = json!([original, listed("cmt-fix", &remote_fix, stamp)]);
    let out = accept_posting(
        &path,
        &log,
        &fix,
        &[&fix_shot],
        &round,
        "fix-retry.json",
        &[("LINEAR_COMMENTS", &live.to_string())],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], false);
    assert_eq!(
        report["summary"],
        json!({"posted": "created", "id": "cmt-fix", "at": stamp})
    );
    assert_eq!(report["summary_comment"], before["summary_comment"]);
    assert_eq!(
        lines(&log)[calls.len()..],
        ["comments list KEN-4687 --format=safe"]
    );
    let after = record_of(&path);
    for key in ["summary_comment", "pending_summary_attachments"] {
        assert_eq!(during[key], before[key], "{key}");
        assert_eq!(after[key], before[key], "{key}");
    }
}

/// A record written with an `origin` word names the comment the acceptance
/// updates in place; the word is read past and the record after carries
/// none. The defect: an item whose record carries the word refused, or its
/// comment not updated.
#[test]
fn a_summary_comment_recorded_with_an_origin_word_reads_without_it_and_is_updated_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let summary = write(
        dir.path(),
        "completion-summary-KEN-4687.md",
        "## Completion Summary\n\nround two\n",
    );
    let mut state = record_of(&path);
    state["summary_comment"] =
        json!({"id": "cmt-1", "at": "2026-11-01T10:05:00Z", "origin": "found"});
    fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    let out = accept_posting(&path, &log, &summary, &[], ROUND, "first.json", &[]);
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "updated");
    assert_eq!(report["summary"]["id"], "cmt-1");
    assert_eq!(
        lines(&log),
        [
            format!("comments update cmt-1 --body-file {}", summary.display()),
            "body ## Completion Summary".to_owned(),
        ]
    );
    let state = record_of(&path);
    assert_eq!(state["summary_comment"]["id"], "cmt-1");
    assert_eq!(state["summary_comment"].get("origin"), None);
    assert_eq!(state["summary_comment"]["at"], report["summary"]["at"]);
}

/// A runtime that ended after the CLI created the comment and before its
/// receipt leaves a draft. The next acceptance adopts the matching comment
/// from any page of the list and updates it in place with its links kept.
/// The defect: the crash replay
/// creating a second summary, recording a comment that is not the item's
/// summary, a summary past the list's first page re-created, or the found
/// comment's links lost by the update.
#[test]
fn an_acceptance_after_a_crash_inside_the_create_finds_the_comment_on_any_page_and_updates_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let written = "## Completion Summary\n\nround one\n";
    let summary = write(dir.path(), "completion-summary-KEN-4687.md", written);
    let a = write(dir.path(), "a.png", "PNG");
    let (link_a, record_a) = fixture_link("a.png");
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&a],
        ROUND,
        "first.json",
        &[("LINEAR_KILL", "create")],
    );
    assert!(!out.status.success(), "the runtime survived the kill");
    // The close committed and the create went out with its draft still on disk.
    let state = record_of(&path);
    assert_eq!(state["stages"][0]["outcome"], "pass");
    assert_eq!(state["pending_summary_attachments"]["round"], ROUND);
    assert_eq!(previous_summary_comment(&state), None);
    assert_eq!(lines(&log).len(), 3, "{:?}", lines(&log));
    let second = next_round(dir.path(), &path);
    let page_one = json!([
        listed(
            "cmt-old",
            "## Completion Summary\n\nan earlier round's",
            "2026-11-01T09:00:00.000Z"
        ),
        listed(
            "cmt-blocked",
            "Blocked on KEN-1: see the Completion Summary of KEN-1",
            "2026-11-01T11:00:00.000Z"
        ),
    ]);
    let page_two = json!([
        listed(
            "cmt-1",
            &format!("{}\n\n{link_a}\n", written.trim_end()),
            "2026-11-01T10:00:00.000Z"
        ),
        listed(
            "cmt-quote",
            "> ## Completion Summary\n\nquoted",
            "2026-11-01T12:00:00.000Z"
        ),
    ]);
    let rewritten = "## Completion Summary\n\nround two\n";
    fs::write(&summary, rewritten).unwrap();
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        &second,
        "second.json",
        &[
            ("LINEAR_COMMENTS", &page_one.to_string()),
            ("LINEAR_COMMENTS_MORE", &page_two.to_string()),
        ],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "updated");
    assert_eq!(report["summary"]["id"], "cmt-1");
    let state = record_of(&path);
    assert_eq!(state["summary_comment"]["id"], "cmt-1");
    assert_eq!(state["summary_comment"]["attachments"], json!([record_a]));
    let posts = lines(&log);
    assert_eq!(
        posts
            .iter()
            .filter(|l| l.starts_with("comments create"))
            .count(),
        1,
        "{posts:?}"
    );
    let body = summary.with_extension("linear.md");
    assert_eq!(
        posts[3..],
        [
            "comments list KEN-4687 --format=safe".to_owned(),
            format!("comments update cmt-1 --body-file {}", body.display()),
            "body ## Completion Summary".to_owned(),
            format!("link {link_a}"),
        ]
    );
    assert_eq!(
        fs::read_to_string(&body).unwrap(),
        format!("{}\n\n{link_a}\n", rewritten.trim_end())
    );
}

/// Linear can apply the first create and lose its reply. Recover the first
/// round before attaching a subsequent round's screenshot at the reused
/// path, then replay the first round without uploading the newer bytes.
#[test]
fn an_acceptance_replay_recovers_the_upload_round_after_an_unconfirmed_create() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let summary = write(
        dir.path(),
        "summary.md",
        "## Completion Summary\n\nFirst round\n\n[Notes](https://example.test/notes)\n",
    );
    let shot = write(dir.path(), "shot.png", "first screenshot");
    let (_, link_a) = fixture_link("first/shot.png");
    let (_, link_b) = fixture_link("second/shot.png");
    let applied_body = dir.path().join("applied.md");
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&shot],
        ROUND,
        "first.json",
        &[
            ("LINEAR_UNCONFIRMED_BODY", applied_body.to_str().unwrap()),
            ("LINEAR_ASSET_PREFIX", "first/"),
        ],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    let state = record_of(&path);
    assert_eq!(previous_summary_comment(&state), None);
    assert_eq!(previous_summary_comment(&report), None);
    assert_eq!(state["pending_summary_attachments"]["round"], ROUND);
    assert!(report.get("pending_summary_attachments").is_none());
    let applied = fs::read_to_string(applied_body).unwrap();
    assert_eq!(
        lines(&log)[1],
        format!(
            "comments create KEN-4687 --body-file {} --attach {}",
            summary.display(),
            shot.display()
        ),
    );

    let second = next_round(dir.path(), &path);
    fs::write(&shot, "second screenshot").unwrap();
    fs::write(&summary, "## Completion Summary\n\nSecond round\n").unwrap();
    let decoy = listed(
        "cmt-decoy",
        "## Completion Summary\n\nA different body\n",
        "2026-11-01T11:00:00Z",
    );
    let wrong_list = json!([decoy]);
    let start = lines(&log).len();
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&shot],
        &second,
        "unmatched.json",
        &[("LINEAR_COMMENTS", &wrong_list.to_string())],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    assert_eq!(
        lines(&log)[start..],
        ["comments list KEN-4687 --format=safe"]
    );

    let list = json!([listed("cmt-1", &applied, "2026-11-01T10:00:00Z"), decoy]);
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[&shot],
        &second,
        "second.json",
        &[
            ("LINEAR_COMMENTS", &list.to_string()),
            ("LINEAR_ASSET_PREFIX", "second/"),
        ],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], false);
    assert_eq!(report["summary"]["posted"], "updated");
    assert_eq!(report["summary"]["id"], "cmt-1");
    let links = json!([link_a, link_b]);
    assert_eq!(record_of(&path)["summary_comment"]["attachments"], links);

    let start = lines(&log).len();
    let out = accept_posting(&path, &log, &summary, &[&shot], ROUND, "replay.json", &[]);
    assert_eq!(accepted_report(&out)["summary"]["posted"], "updated");
    assert_eq!(
        lines(&log)[start],
        format!(
            "comments update cmt-1 --body-file {}",
            summary.with_extension("linear.md").display()
        )
    );
    assert_eq!(record_of(&path)["summary_comment"]["attachments"], links);
}

/// A list that fails (the CLI refused, could not run, or
/// answered no list) creates nothing, since whether a comment exists is not
/// known; the acceptance stands with `failed` and the cause, and the next
/// acceptance asks again. The defect: an unreadable list read as an empty
/// one, creating a comment beside one that may exist.
#[test]
fn a_failed_comment_list_creates_no_summary_and_the_acceptance_stands() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "workflow-state-KEN-4687.json", ITEM);
    let log = dir.path().join("linear.log");
    let summary = write(
        dir.path(),
        "completion-summary-KEN-4687.md",
        "## Completion Summary\n\nround one\n",
    );
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        ROUND,
        "first.json",
        &[("LINEAR_LIST_STATUS", "5")],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], true);
    assert_eq!(report["summary"]["posted"], "failed");
    let cause = report["summary"]["cause"].as_str().unwrap();
    assert!(cause.starts_with("summary-list: exit 5"), "{cause}");
    let state = record_of(&path);
    assert_eq!(state["stages"][0]["outcome"], "pass");
    assert_eq!(state.get("summary_comment"), None);
    assert_eq!(lines(&log), ["comments list KEN-4687 --format=safe"]);
    // A list that is not a list: the same, with its cause.
    let out = accept_posting(
        &path,
        &log,
        &summary,
        &[],
        ROUND,
        "repeat.json",
        &[("LINEAR_COMMENTS", "not a list")],
    );
    let report = accepted_report(&out);
    assert_eq!(report["closed_now"], false);
    assert_eq!(report["summary"]["posted"], "failed");
    let cause = report["summary"]["cause"].as_str().unwrap();
    assert!(cause.starts_with("summary-list: answer:"), "{cause}");
    assert_eq!(lines(&log).len(), 2);
    // The next acceptance's list answers: none, so the comment is created.
    let out = accept_posting(&path, &log, &summary, &[], ROUND, "again.json", &[]);
    let report = accepted_report(&out);
    assert_eq!(report["summary"]["posted"], "created");
    assert_eq!(record_of(&path)["summary_comment"]["id"], "cmt-1");
    let posts = lines(&log);
    assert_eq!(posts.len(), 5, "{posts:?}");
    assert_eq!(
        posts[3],
        format!("comments create KEN-4687 --body-file {}", summary.display())
    );
}

/// A round records the item body revision its caller read and says when it is
/// later than the kind's previous round's; a first round, an equal or older
/// revision and a round handed none report no move. The defect: a round that
/// reads a moved body and says nothing.
#[test]
fn begin_round_records_the_body_revision_and_reports_body_moved_past_the_previous_rounds() {
    let dir = tempfile::tempdir().unwrap();
    let path = item_file(dir.path());
    let rows = [
        (
            RoundKind::Dev,
            Some("2026-01-29T15:20:00.000Z"),
            false,
            "the first recorded revision",
        ),
        (
            RoundKind::Dev,
            Some("2026-01-29T15:20:00.000Z"),
            false,
            "an equal revision",
        ),
        (
            RoundKind::Dev,
            Some("2026-01-29T16:00:00.000Z"),
            true,
            "a later revision",
        ),
        (RoundKind::Dev, None, false, "none handed"),
        (
            RoundKind::Review,
            Some("2026-01-29T16:30:00.000Z"),
            false,
            "another kind's first",
        ),
        (
            RoundKind::Dev,
            Some("2026-01-29T15:30:00.000Z"),
            false,
            "an older one, recorded and not judged",
        ),
        (
            RoundKind::Dev,
            Some("2026-01-29T17:00:00.000Z"),
            true,
            "later than the last recorded",
        ),
    ];
    for (kind, revision, moved, note) in rows {
        let request = Request::BeginRound(BeginRound {
            kind,
            body_revision: revision.map(str::to_owned),
            group: None,
            exception: None,
            checkpoint_base: None,
        });
        let b = begun(run(&path, &request).unwrap());
        assert_eq!(b.body_moved, moved, "{note}");
        let doc = object(&path);
        let last = doc["stages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["round_id"], b.round_id, "{note}");
        assert_eq!(
            last.get("body_revision").and_then(Value::as_str),
            revision,
            "{note}"
        );
    }
    // The wire names.
    let request = write(
        dir.path(),
        "begin.json",
        r#"{"op": "begin-round", "kind": "dev", "body_revision": "2026-01-29T18:00:00.000Z"}"#,
    );
    let out = op(&path, &request);
    assert!(out.status.success(), "{}", first_stderr_line(&out));
    let report = reply(&out)["result"]["report"].clone();
    assert_eq!(report["body_moved"], true);
    let state = record_of(&path);
    let last = state["stages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["body_revision"], "2026-01-29T18:00:00.000Z");
}
