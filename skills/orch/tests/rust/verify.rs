//! The `verify-head` operation through the built binary
//! against a fake `gh` on PATH: the pinned reads, the closed decoding and
//! completeness of every reply, the decision rows the verdict pins, the
//! required workflow's binding proof, the `none` route over every absence
//! page, and the record written on `complete`. The fake answers from a
//! JSON map the row builds, starting from the documented replies beside
//! it, and logs every call, so a row can assert what was read and what
//! never was. Recorded answer sets under `fixtures/gh/witnesses/` are
//! the verdict's correctness floor, one table row each
//! (`the_recorded_witnesses_keep_their_verdicts`).
//!
//! The `verify-pr` operation is the same verification over the head
//! one `gh pr view` answers for a pull request; its rows at the end pin the
//! read of the pull request, the refusal of one that is not open, and the
//! head re-read on every call.
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests run the built binary against a fake gh on PATH"
)]

use agent_runtime::record::Locking;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
mod support;

use std::process::Output;

use agent_runtime::journal::Env;
use orch_runtime::error::Error;
use orch_runtime::ops::{Request, VerifyHead, VerifyPr, apply};
use serde_json::{Map, Value, json};
use tempfile::TempDir;

const ITEM: &str = include_str!("fixtures/workflow-state-KEN-4687.json");
const REPO: &str = "owner/repo";
/// The consumer repository's id, as the branch and run objects name it.
const REPO_ID: u64 = 1_296_269;
const BASE: &str = "main";
/// The pinned head every fixture reply is about.
const HEAD: &str = "737bce791577e140436490e0fed5751bb5144a61";
/// Where the branch moved to after publication; never read.
const MOVED: &str = "e99849b1c72b1c082cf8325f316799e753f99561";
/// The source commit a `workflows` rule pins the required workflow to.
const WORKFLOW_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
/// Another source commit, which binds no rule.
const OTHER_SHA: &str = "89abcdef0123456789abcdef0123456789abcdef";
const WORKFLOW_PATH: &str = ".github/workflows/required.yml";
/// The required workflow's source repository and its id, the rule's
/// `repository_id`.
const SOURCE_REPO: &str = "owner/source";
const SOURCE_REPO_ID: u64 = 7;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("tests/rust/fixtures/gh")
}

fn fixture(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(fixtures().join(name)).unwrap()).unwrap()
}

// --- the paths the operation requests --------------------------------------

fn page(path: &str, n: usize) -> String {
    let join = if path.contains('?') { '&' } else { '?' };
    format!("{path}{join}per_page=100&page={n}")
}

/// Every check run on the commit, not GitHub's `latest` selection, which
/// the suite read below consumes.
fn check_runs(head: &str, n: usize) -> String {
    page(
        &format!("repos/{REPO}/commits/{head}/check-runs?filter=all"),
        n,
    )
}

/// The ref's check-suites count, the completeness proof of the check-runs
/// read.
fn check_suites(head: &str, n: usize) -> String {
    page(&format!("repos/{REPO}/commits/{head}/check-suites"), n)
}

fn statuses(head: &str, n: usize) -> String {
    page(&format!("repos/{REPO}/commits/{head}/status"), n)
}

fn runs(head: &str, n: usize) -> String {
    page(&format!("repos/{REPO}/actions/runs?head_sha={head}"), n)
}

fn rules(n: usize) -> String {
    page(&format!("repos/{REPO}/rules/branches/{BASE}"), n)
}

fn branch() -> String {
    format!("repos/{REPO}/branches/{BASE}")
}

fn workflows(n: usize) -> String {
    page(&format!("repos/{REPO}/actions/workflows"), n)
}

/// A required workflow candidate's suite as GitHub lists its check runs
/// under the endpoint's default `filter=latest`: the bound-job list.
fn suite_check_runs(suite: u64, n: usize) -> String {
    page(&format!("repos/{REPO}/check-suites/{suite}/check-runs"), n)
}

/// The fake's key for the GraphQL suite-nodes query.
const GRAPHQL: &str = "graphql";

/// The source repository's lookup, for the id its proof is matched by.
fn source_repository() -> String {
    format!("repos/{SOURCE_REPO}")
}

// --- reply builders -----------------------------------------------------------

/// The fixture run's check suite.
const SUITE: u64 = 5;

/// When every built check run started and completed, unless a row says
/// otherwise.
const STARTED: &str = "2026-01-29T15:10:00Z";
const COMPLETED: &str = "2026-01-29T15:15:00Z";

/// A check run in the fixture run's suite.
fn check_run(name: Value, status: &str, conclusion: Value) -> Value {
    check_run_in(Some(SUITE), 9, name, status, conclusion)
}

/// A check run with its suite (`None` for a check with no suite) and id.
/// Its two URLs are one page, its job page under the suite's run or its
/// check page, as the Actions app sets them; a row that needs them apart
/// sets one.
fn check_run_in(
    suite: Option<u64>,
    id: u64,
    name: Value,
    status: &str,
    conclusion: Value,
) -> Value {
    let check_suite = suite.map_or(Value::Null, |id| json!({"id": id}));
    let html_url = match suite {
        Some(run) => format!("https://github.com/{REPO}/actions/runs/{run}/job/{id}"),
        None => format!("https://github.com/{REPO}/runs/{id}"),
    };
    json!({"id": id, "node_id": check_node_id(id), "name": name, "status": status, "conclusion": conclusion, "head_sha": HEAD, "app": {"slug": "github-actions"}, "check_suite": check_suite, "started_at": STARTED, "completed_at": COMPLETED, "html_url": html_url, "details_url": html_url})
}

fn check_node_id(check: u64) -> String {
    format!("CR_{check}")
}

/// A check run's GraphQL node, the suite join the operation reads where
/// REST omits it: the suite's id, and its run, where an Actions workflow
/// made the suite, with the run's `databaseId` as GitHub identifies it
/// (an id, or null), a `push` dispatch and the run's workflow name.
fn check_node(check: u64, suite: Option<u64>, run: Option<(Value, &str)>) -> Value {
    let workflow_run = run.map_or(
        Value::Null,
        |(id, workflow)| json!({"databaseId": id, "event": "push", "workflow": {"name": workflow}}),
    );
    json!({"id": check_node_id(check), "checkSuite": {"databaseId": suite, "workflowRun": workflow_run}})
}

/// The read of a workflow by id, gh's route for a run whose workflow the
/// repository's list lacks.
fn workflow_by_id(id: u64) -> String {
    format!("repos/{REPO}/actions/workflows/{id}")
}

/// A workflow object as the read by id answers it.
fn workflow_object(id: u64, name: &str) -> Value {
    json!({"id": id, "node_id": format!("W_{id}"), "name": name, "path": ".github/workflows/old-ci.yml", "state": "deleted"})
}

/// The documented Actions run beside this file naming a workflow the
/// repository's list lacks.
fn unlisted_run() -> Value {
    let mut runs = fixture("actions-runs.json");
    runs["workflow_runs"][0]["workflow_id"] = json!(424_242);
    runs
}

/// The nodes of the documented check runs beside this file, each in the
/// suite of `run`, whose workflow the graph names `workflow`: the route
/// `gh pr checks` read every workflow name through.
fn fixture_check_nodes(run: u64, workflow: &str) -> Vec<Value> {
    fixture("check-runs.json")["check_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            json!({"__typename": "CheckRun", "id": c["node_id"], "checkSuite": {"workflowRun": {"databaseId": run, "event": "push", "workflow": {"name": workflow}}}})
        })
        .collect()
}

/// The check-run nodes of the check runs no run among `runs` owns through
/// its `check_suite_id`: external suites, which the operation asks GitHub
/// about.
fn external_nodes(check_runs: &[Value], runs: &[Value]) -> Vec<Value> {
    let owned: BTreeSet<u64> = runs
        .iter()
        .filter_map(|r| r["check_suite_id"].as_u64())
        .collect();
    check_runs
        .iter()
        .filter(|c| {
            !c["check_suite"]["id"]
                .as_u64()
                .is_some_and(|s| owned.contains(&s))
        })
        .map(|c| {
            check_node(
                c["id"].as_u64().unwrap(),
                c["check_suite"]["id"].as_u64(),
                None,
            )
        })
        .collect()
}

fn check_runs_page(total: usize, members: Vec<Value>) -> Value {
    json!({"total_count": total, "check_runs": members})
}

/// The check-suites count page for these check runs: one suite per
/// distinct `check_suite.id`.
fn check_suites_for(check_runs: &[Value]) -> Value {
    let ids: BTreeSet<u64> = check_runs
        .iter()
        .filter_map(|c| c["check_suite"]["id"].as_u64())
        .collect();
    check_suites_page(ids.len(), ids.into_iter().collect())
}

fn check_suites_page(total: usize, ids: Vec<u64>) -> Value {
    let members: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
    json!({"total_count": total, "check_suites": members})
}

fn status(context: &str, state: &str) -> Value {
    json!({"context": context, "state": state, "description": null, "target_url": null})
}

fn statuses_page(members: Vec<Value>) -> Value {
    json!({"state": "pending", "total_count": members.len(), "statuses": members, "sha": HEAD})
}

/// The fixture run's workflow, and the required workflow's own, the next
/// in the fixture's list.
const WORKFLOW_ID: u64 = 161_335;
const REQUIRED_WORKFLOW_ID: u64 = 161_336;

fn run(id: u64, head: &str, status: &str, conclusion: Value) -> Value {
    execution(id, 1, "2026-01-29T15:09:00Z", head, status, conclusion)
}

/// A run of the fixture workflow: `attempt` and `started` are what the
/// current-execution selection reads. Its check suite id is its run id and
/// its suite node `suite-{id}`; a `push` dispatch, as the documented reply
/// beside this file.
fn execution(
    id: u64,
    attempt: u64,
    started: &str,
    head: &str,
    status: &str,
    conclusion: Value,
) -> Value {
    json!({
        "id": id, "name": "CI", "path": ".github/workflows/ci.yml", "head_sha": head,
        "status": status, "conclusion": conclusion, "event": "push",
        "workflow_id": WORKFLOW_ID, "check_suite_id": id, "check_suite_node_id": suite_node_id(id),
        "run_attempt": attempt, "run_started_at": started, "created_at": started,
        "updated_at": started, "head_branch": null,
        "repository": {"id": REPO_ID, "full_name": REPO}, "head_repository": {"id": REPO_ID, "full_name": REPO}, "pull_requests": [],
    })
}

fn suite_node_id(run: u64) -> String {
    format!("suite-{run}")
}

/// A run of the required workflow's own file (`WORKFLOW_PATH`), the
/// candidate a `workflows` rule may bind; its proof is the node
/// `required_node` gives. A `pull_request` dispatch, one of the events a
/// ruleset workflow runs on.
fn required_run(id: u64, attempt: u64, started: &str, status: &str, conclusion: Value) -> Value {
    with(
        with(
            with(
                execution(id, attempt, started, HEAD, status, conclusion),
                "path",
                json!(WORKFLOW_PATH),
            ),
            "workflow_id",
            json!(REQUIRED_WORKFLOW_ID),
        ),
        "event",
        json!("pull_request"),
    )
}

/// The workflow file a run executed, as its suite node proves it: the file
/// at `sha` in `repository`, readable by the viewer.
fn source_file(repository: &str, sha: &str) -> Value {
    json!({
        "path": WORKFLOW_PATH, "repositoryName": repository,
        "repositoryFileUrl": format!("https://github.com/{repository}/blob/{sha}/{WORKFLOW_PATH}"),
        "viewerCanReadRepository": true,
    })
}

/// The suite node of `run` (attempt `attempt`) with `file` as its executed
/// workflow file.
fn suite_node(run: u64, attempt: u64, file: Value) -> Value {
    json!({
        "__typename": "CheckSuite", "id": suite_node_id(run), "databaseId": run,
        "workflowRun": {"databaseId": run, "runAttempt": attempt, "file": file},
    })
}

/// The fake's GraphQL answer: the nodes by id.
fn nodes(nodes: &[Value]) -> Value {
    let by_id: Map<String, Value> = nodes
        .iter()
        .map(|n| (n["id"].as_str().unwrap().to_owned(), n.clone()))
        .collect();
    json!({"nodes": by_id})
}

/// The source repository's documented reply, with the id the rule names.
fn repository(id: u64, full_name: &str) -> Value {
    json!({"id": id, "node_id": "R_kgDOAA", "name": full_name.rsplit('/').next().unwrap(), "full_name": full_name, "default_branch": "main"})
}

/// A bound required workflow in the green world: one proven run of
/// `WORKFLOW_PATH` at `WORKFLOW_SHA` in the source repository, its one
/// check run `request`, on the ref and in its suite's `latest` listing
/// alike, and the rule naming that definition.
fn bound_world() -> Github {
    let request = check_run_in(
        Some(700),
        9,
        json!("request"),
        "completed",
        json!("success"),
    );
    let mut gh = Github::green();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![request.clone()]),
    )
    .answer(&suite_check_runs(700, 1), check_runs_page(1, vec![request]))
    .answer(&check_suites(HEAD, 1), check_suites_page(1, vec![700]))
    .answer(
        &runs(HEAD, 1),
        runs_page(vec![required_run(
            700,
            1,
            "2026-01-29T15:09:00Z",
            "completed",
            json!("success"),
        )]),
    )
    .answer(&rules(1), json!([workflows_rule(Some(WORKFLOW_SHA))]))
    .answer(&workflows(1), workflows_page(2, &["active", "active"]))
    .answer(
        GRAPHQL,
        nodes(&[suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA))]),
    )
    .answer(
        &source_repository(),
        repository(SOURCE_REPO_ID, SOURCE_REPO),
    );
    gh
}

/// `object` with `field` set to `value`.
fn with(mut object: Value, field: &str, value: Value) -> Value {
    object
        .as_object_mut()
        .unwrap()
        .insert(field.to_owned(), value);
    object
}

/// `object` without `field`.
fn without(mut object: Value, field: &str) -> Value {
    object.as_object_mut().unwrap().remove(field);
    object
}

fn runs_page(members: Vec<Value>) -> Value {
    runs_page_of(members.len(), members)
}

fn runs_page_of(total: usize, members: Vec<Value>) -> Value {
    json!({"total_count": total, "workflow_runs": members})
}

/// A workflows page whose members are the fixture workflow and the ids
/// after it, in the given states.
fn workflows_page(total: usize, states: &[&str]) -> Value {
    workflows_page_from(total, WORKFLOW_ID, states)
}

fn workflows_page_from(total: usize, first_id: u64, states: &[&str]) -> Value {
    let members: Vec<Value> = states
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let id = first_id + i as u64;
            json!({"id": id, "node_id": format!("W_{id}"), "name": if id == WORKFLOW_ID { "CI".to_owned() } else { format!("wf-{id}") }, "path": format!(".github/workflows/wf-{id}.yml"), "state": s})
        })
        .collect();
    json!({"total_count": total, "workflows": members})
}

fn protected(protected: bool, contexts: &[&str]) -> Value {
    json!({"name": BASE, "commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": protected, "protection": {"enabled": protected, "required_status_checks": {"contexts": contexts, "checks": []}}})
}

/// A protected base whose classic `required_status_checks` is `checks`
/// verbatim.
fn classic(checks: Value) -> Value {
    json!({"name": BASE, "commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": true, "protection": {"enabled": true, "required_status_checks": checks}})
}

fn status_checks_rule(contexts: &[&str]) -> Value {
    let checks: Vec<Value> = contexts.iter().map(|c| json!({"context": c})).collect();
    json!({"type": "required_status_checks", "parameters": {"strict_required_status_checks_policy": false, "required_status_checks": checks}})
}

/// A `workflows` rule; without `sha` the key is absent, as GitHub omits an
/// unpinned source.
fn workflows_rule(sha: Option<&str>) -> Value {
    let mut workflow =
        json!({"path": WORKFLOW_PATH, "repository_id": SOURCE_REPO_ID, "ref": "refs/heads/main"});
    if let Some(sha) = sha {
        workflow["sha"] = json!(sha);
    }
    json!({"type": "workflows", "parameters": {"workflows": [workflow]}})
}

// --- the fake GitHub ------------------------------------------------------------

/// One row's GitHub: the replies the fake answers by path, the log it
/// writes, and the item file the operation records on.
struct Github {
    dir: TempDir,
    replies: Map<String, Value>,
}

impl Github {
    /// No replies: every read is a failed request.
    fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(support::item_record(dir.path(), "KEN-4687"), ITEM).unwrap();
        Github {
            dir,
            replies: Map::new(),
        }
    }

    /// The documented replies beside this file: two passing check runs in
    /// one suite, no statuses, one completed CI run, no rules, an
    /// unprotected base with an empty protection block, one active
    /// workflow.
    fn green() -> Self {
        let mut gh = Github::empty();
        gh.answer(&check_runs(HEAD, 1), fixture("check-runs.json"))
            .answer(&check_suites(HEAD, 1), fixture("check-suites.json"))
            .answer(&statuses(HEAD, 1), fixture("status.json"))
            .answer(&runs(HEAD, 1), fixture("actions-runs.json"))
            .answer(&rules(1), fixture("rules.json"))
            .answer(&branch(), fixture("branch.json"))
            .answer(&workflows(1), fixture("workflows.json"));
        gh
    }

    /// Nothing on the head and nothing configured: the `none` route.
    fn bare() -> Self {
        let mut gh = Github::green();
        gh.answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
            .answer(&check_suites(HEAD, 1), check_suites_page(0, vec![]))
            .answer(&statuses(HEAD, 1), statuses_page(vec![]))
            .answer(&runs(HEAD, 1), runs_page(vec![]))
            .answer(&workflows(1), workflows_page(0, &[]));
        gh
    }

    /// A recorded witness's replies (`fixtures/gh/witnesses/<name>.json`):
    /// the whole map the fake answers from, as one head's reads answered.
    fn recorded(name: &str) -> Self {
        let mut gh = Github::empty();
        gh.replies = fixture(&format!("witnesses/{name}.json"))
            .as_object()
            .unwrap()
            .clone();
        gh
    }

    fn answer(&mut self, path: &str, body: Value) -> &mut Self {
        self.replies.insert(path.to_owned(), json!({"body": body}));
        self
    }

    /// An answer that is not JSON.
    fn text(&mut self, path: &str, text: &str) -> &mut Self {
        self.replies.insert(path.to_owned(), json!({"text": text}));
        self
    }

    fn fail(&mut self, path: &str) -> &mut Self {
        self.replies.insert(
            path.to_owned(),
            json!({"text": "{\"message\":\"Server Error\"}", "exit": 1}),
        );
        self
    }

    /// A call that printed `body` and exited 1 with nothing on stderr: gh
    /// on an HTTP status above 299 whose body carries no error message
    /// (`api.go:553-557`), the failure's detail then the body it printed.
    fn failed_printing(&mut self, path: &str, body: Value) -> &mut Self {
        self.replies
            .insert(path.to_owned(), json!({"body": body, "exit": 1}));
        self
    }

    fn item(&self) -> PathBuf {
        support::item_record(self.dir.path(), "KEN-4687")
    }

    fn state(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.item()).unwrap()).unwrap()
    }

    fn log(&self) -> Vec<String> {
        fs::read_to_string(self.dir.path().join("gh.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The pull request `pr view` answers for `pr`: its head, base and
    /// state in gh's export, as the fake's `pr view N` entry.
    fn pull(&mut self, pr: u64, head: &str, base: &str, state: &str) -> &mut Self {
        self.answer(
            &format!("pr view {pr}"),
            json!({"headRefOid": head, "baseRefName": base, "state": state}),
        )
    }

    /// Run `verify-head` for `head` on the base as one call of the binary
    /// with the fake ahead of the inherited PATH.
    fn verify_head(&self, head: &str, required_only: bool) -> Output {
        self.verify_target(&["--item", "KEN-4687"], head, required_only)
    }

    fn verify_target(&self, target: &[&str], head: &str, required_only: bool) -> Output {
        self.op(
            target,
            json!({"op": "verify-head", "repo": REPO, "base": BASE, "head": head, "required_only": required_only}),
        )
    }

    /// Run `verify-pr` for `pr` as one call of the binary.
    fn verify_pr(&self, pr: u64, required_only: bool) -> Output {
        self.verify_pr_target(&["--item", "KEN-4687"], pr, required_only)
    }

    fn verify_pr_target(&self, target: &[&str], pr: u64, required_only: bool) -> Output {
        self.op(
            target,
            json!({"op": "verify-pr", "repo": REPO, "pr": pr, "required_only": required_only}),
        )
    }

    /// One call of the binary over `request`, the fake ahead of the
    /// inherited PATH, answering from this row's replies.
    fn op(&self, target: &[&str], request_body: Value) -> Output {
        let replies = self.dir.path().join("replies.json");
        fs::write(&replies, serde_json::to_vec(&self.replies).unwrap()).unwrap();
        let request = self.dir.path().join("request.json");
        fs::write(&request, request_body.to_string()).unwrap();
        support::isolated()
            .args(["--state-dir", &self.dir.path().display().to_string()])
            .arg("op")
            .args(target)
            .arg("--request")
            .arg(&request)
            .env("PATH", support::tool_path(&[fixtures().as_path()]))
            .env("GH_FAKE_REPLIES", &replies)
            .env("GH_FAKE_LOG", self.dir.path().join("gh.log"))
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    fn verify(&self, required_only: bool) -> Output {
        self.verify_head(HEAD, required_only)
    }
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

/// The result of a successful call.
fn ok_result(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let reply = reply(out);
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

type Reported = (String, String, String, String);

fn checks(result: &Value) -> Vec<Reported> {
    reports(&result["checks"])
}

/// The reply's non-required lines, absent when there are none.
fn non_required(result: &Value) -> Vec<Reported> {
    result.get("non_required").map_or_else(Vec::new, reports)
}

fn reports(list: &Value) -> Vec<Reported> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_owned(),
                c["source"].as_str().unwrap().to_owned(),
                c["state"].as_str().unwrap().to_owned(),
                c["bucket"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn row(name: &str, source: &str, state: &str, bucket: &str) -> Reported {
    (name.into(), source.into(), state.into(), bucket.into())
}

/// The stable key a `pending` or `unreadable` reason starts with.
fn key(result: &Value) -> &str {
    result["reason"]
        .as_str()
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
}

/// The one `pr view` line a `verify-pr` call writes to the log.
fn pr_view(pr: u64) -> String {
    format!("pr view {pr} --repo {REPO} --json headRefOid,baseRefName,state")
}

/// A `verify-pr` call's reads: the pull request by its number first, then
/// every read pinned to `head`, the head that answer named.
fn assert_pull_then_pinned(log: &[String], pr: u64, head: &str) {
    assert_eq!(log.first(), Some(&pr_view(pr)), "{log:?}");
    assert_pinned(&log[1..], head);
}

/// Every read named the pinned head or the base, a suite node or a
/// repository a proof named, and no pull request.
fn assert_pinned(log: &[String], head: &str) {
    assert!(!log.is_empty(), "no gh call");
    let repository_lookup = |line: &str| {
        line.strip_prefix("api repos/")
            .is_some_and(|name| name.split('/').count() == 2 && !name.contains(' '))
    };
    for line in log {
        assert!(
            line.starts_with("api repos/owner/repo/")
                || line.starts_with("api graphql ")
                || repository_lookup(line),
            "{line}"
        );
        assert!(!line.contains(" pr "), "{line}");
        if line.contains("/commits/") || line.contains("head_sha=") {
            assert!(line.contains(head), "{line}");
        }
        assert!(!line.contains(MOVED), "{line}");
    }
}

/// Which checks a row judges by: every check on the head, or the base's
/// required set under `required_only` with these rules (an empty list is
/// the flag with nothing named, which judges every check).
enum Scope {
    All,
    RequiredOnly(Vec<Value>),
}

/// One verdict row: the head's evidence and the answer, structured: the
/// status, the verdict, the pending cause key and the reported members.
struct Verdict {
    name: &'static str,
    check_runs: Vec<Value>,
    statuses: Vec<Value>,
    runs: Vec<Value>,
    scope: Scope,
    status: &'static str,
    verdict: Option<&'static str>,
    /// The reason's stable key on `pending`.
    cause: Option<&'static str>,
    checks: Vec<Reported>,
}

/// What a row expects of one call's answer: the status, the verdict, the
/// pending cause key and the reported members, with the record written
/// exactly when the verdict is final and every read pinned.
struct Answer {
    name: &'static str,
    status: &'static str,
    verdict: Option<&'static str>,
    cause: Option<&'static str>,
    checks: Vec<Reported>,
}

fn assert_answer(gh: &Github, result: &Value, a: &Answer) {
    assert_eq!(result["status"], a.status, "{}: {result}", a.name);
    assert_eq!(
        result["verdict"].as_str(),
        a.verdict,
        "{}: {result}",
        a.name
    );
    if let Some(cause) = a.cause {
        assert_eq!(key(result), cause, "{}: {result}", a.name);
    }
    assert_eq!(checks(result), a.checks, "{}: {result}", a.name);
    assert_eq!(
        result.get("recorded").is_some(),
        a.verdict.is_some(),
        "{}",
        a.name
    );
    assert_eq!(
        gh.state().get("verification").is_some(),
        a.verdict.is_some(),
        "{}",
        a.name
    );
    assert_pinned(&gh.log(), HEAD);
}

/// Run one verdict row against the green world and assert its answer.
fn assert_verdict(r: Verdict) {
    let mut gh = Github::green();
    let total = r.check_runs.len();
    let (required_only, rule_set) = match r.scope {
        Scope::All => (false, Vec::new()),
        Scope::RequiredOnly(rule_set) => (true, rule_set),
    };
    gh.answer(&check_suites(HEAD, 1), check_suites_for(&r.check_runs))
        .answer(GRAPHQL, nodes(&external_nodes(&r.check_runs, &r.runs)))
        .answer(&check_runs(HEAD, 1), check_runs_page(total, r.check_runs))
        .answer(&statuses(HEAD, 1), statuses_page(r.statuses))
        .answer(&runs(HEAD, 1), runs_page(r.runs))
        .answer(&rules(1), Value::Array(rule_set));
    let result = ok_result(&gh.verify(required_only));
    assert_answer(
        &gh,
        &result,
        &Answer {
            name: r.name,
            status: r.status,
            verdict: r.verdict,
            cause: r.cause,
            checks: r.checks,
        },
    );
}

/// A final verdict is recorded through `record-verification`
/// in the same call, and a later verdict replaces it. Without
/// `required_only` the base's rules and protection are not read; the
/// check-suites count is read beside the check runs, and the workflows
/// beside the runs, for the name each run's workflow carries. The two
/// documented check runs started alike, so the later-listed, higher id
/// is reported first.
#[test]
fn a_passing_head_is_complete_pass_and_recorded() {
    let gh = Github::green();
    let before = gh.state();
    assert!(before.get("verification").is_none());
    let result = ok_result(&gh.verify(false));
    assert_eq!(result["status"], "complete");
    assert_eq!(result["verdict"], "pass");
    assert_eq!(result["head"], HEAD);
    assert_eq!(result["repo"], REPO);
    assert_eq!(
        checks(&result),
        vec![
            row("test", "check-run", "success", "pass"),
            row("build", "check-run", "success", "pass"),
        ]
    );
    let recorded = &result["recorded"]["report"];
    assert_eq!(recorded["op"], "record-verification");
    assert_eq!(recorded["replaced"], false);
    assert_eq!(recorded["verdict"], "pass");
    let state = gh.state();
    let record = &state["verification"];
    assert_eq!(record["head"], HEAD);
    assert_eq!(record["verdict"], "pass");
    assert_eq!(record["source"], "verify-head");
    assert_eq!(record["reason"], result["reason"]);
    assert!(record["at"].as_str().unwrap().ends_with('Z'));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    assert_eq!(
        log,
        vec![
            format!("api {}", check_runs(HEAD, 1)),
            format!("api {}", check_suites(HEAD, 1)),
            format!("api {}", statuses(HEAD, 1)),
            format!("api {}", runs(HEAD, 1)),
            format!("api {}", workflows(1)),
        ]
    );
    let again = ok_result(&gh.verify(false));
    assert_eq!(again["recorded"]["report"]["replaced"], true);
}

/// The rules the verdict pins beyond the recorded witnesses: the check
/// taxonomy, the wire's nullable run status, the empty head, the
/// skipped-check flag, the substantive events and the held failure's
/// relabel. The witnesses' own answers are the witness rows
/// (`the_recorded_witnesses_keep_their_verdicts`).
#[test]
fn verdicts_follow_the_check_and_run_states() {
    let event = |run: Value, event: &str| with(run, "event", json!(event));
    // A check of no Actions suite whose details URL names a run: a run
    // status the correlation reads by that run.
    let linked_check = |name: &str, id: u64, run_id: u64| {
        with(
            check_run_in(None, id, json!(name), "completed", json!("failure")),
            "details_url",
            json!(format!("https://github.com/{REPO}/actions/runs/{run_id}")),
        )
    };
    let rows = [
        Verdict {
            name: "a neutral check run is skipping beside a green sibling, which passes",
            check_runs: vec![
                check_run(json!("build"), "completed", json!("neutral")),
                check_run_in(
                    Some(SUITE),
                    10,
                    json!("test"),
                    "completed",
                    json!("success"),
                ),
            ],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("success"))],
            scope: Scope::All,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![
                row("build", "check-run", "neutral", "skipping"),
                row("test", "check-run", "success", "pass"),
            ],
        },
        Verdict {
            name: "a stale check run alone is pending, with no record",
            check_runs: vec![check_run(json!("build"), "completed", json!("stale"))],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("success"))],
            scope: Scope::All,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("build", "check-run", "stale", "pending")],
        },
        Verdict {
            name: "a startup-failed check run is a recorded failure",
            check_runs: vec![check_run(
                json!("build"),
                "completed",
                json!("startup_failure"),
            )],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("startup_failure"))],
            scope: Scope::All,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![row("build", "check-run", "startup_failure", "fail")],
        },
        Verdict {
            name: "a neutral Actions run fails no run",
            check_runs: vec![check_run(json!("build"), "completed", json!("success"))],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("neutral"))],
            scope: Scope::All,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Verdict {
            name: "a run whose status is null is not completed",
            check_runs: vec![check_run(json!("build"), "completed", json!("success"))],
            statuses: vec![],
            runs: vec![with(
                run(701, HEAD, "queued", Value::Null),
                "status",
                Value::Null,
            )],
            scope: Scope::All,
            status: "pending",
            verdict: None,
            cause: Some("actions-run-active"),
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Verdict {
            name: "no check and no run, not required-only, is not final",
            check_runs: vec![],
            statuses: vec![],
            runs: vec![],
            scope: Scope::All,
            status: "pending",
            verdict: None,
            cause: Some("checks-unregistered"),
            checks: vec![],
        },
        Verdict {
            name: "a skipped-only rollup without required_only never passes",
            check_runs: vec![check_run(json!("build"), "completed", json!("skipped"))],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("skipped"))],
            scope: Scope::All,
            status: "pending",
            verdict: None,
            cause: Some("skipped-only"),
            checks: vec![row("build", "check-run", "skipped", "skipping")],
        },
        Verdict {
            name: "a skipped-only rollup under required_only with an empty required set passes",
            check_runs: vec![check_run(json!("build"), "completed", json!("skipped"))],
            statuses: vec![],
            runs: vec![run(700, HEAD, "completed", json!("skipped"))],
            scope: Scope::RequiredOnly(vec![]),
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "skipped", "skipping")],
        },
        Verdict {
            name: "a newer successful push run on the pinned head supersedes an earlier check failure of the same workflow",
            check_runs: vec![
                check_run_in(Some(701), 10, json!("lint"), "completed", json!("success")),
                linked_check("CI Required", 11, 700),
            ],
            statuses: vec![],
            runs: vec![
                event(run(700, HEAD, "completed", json!("failure")), "push"),
                event(
                    execution(
                        701,
                        1,
                        "2026-01-29T15:20:00Z",
                        HEAD,
                        "completed",
                        json!("success"),
                    ),
                    "push",
                ),
            ],
            scope: Scope::All,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("lint", "check-run", "success", "pass")],
        },
        Verdict {
            name: "a check failure whose newer same-workflow execution is not substantive stays terminal",
            check_runs: vec![
                check_run_in(Some(701), 10, json!("lint"), "completed", json!("success")),
                linked_check("CI Required", 11, 700),
            ],
            statuses: vec![],
            runs: vec![
                event(run(700, HEAD, "completed", json!("failure")), "schedule"),
                event(
                    execution(
                        701,
                        1,
                        "2026-01-29T15:20:00Z",
                        HEAD,
                        "completed",
                        json!("success"),
                    ),
                    "schedule",
                ),
            ],
            scope: Scope::All,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("lint", "check-run", "success", "pass"),
                row("CI Required", "check-run", "failure", "fail"),
            ],
        },
        Verdict {
            name: "a failed check held by its unfinished run is reported expected",
            check_runs: vec![check_run_in(
                Some(700),
                9,
                json!("build"),
                "completed",
                json!("failure"),
            )],
            statuses: vec![],
            runs: vec![run(700, HEAD, "in_progress", Value::Null)],
            scope: Scope::All,
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            checks: vec![row("build", "check-run", "expected", "pending")],
        },
    ];
    for r in rows {
        assert_verdict(r);
    }
}

/// One recorded witness of the verdict: the answers one head's reads
/// gave, as one reply map under `fixtures/gh/witnesses/`, and the verdict
/// recorded over them under the recorded corrections. The row is named
/// for the defect it catches.
struct Witness {
    defect: &'static str,
    /// The reply map's name under `fixtures/gh/witnesses/`.
    fixture: &'static str,
    required_only: bool,
    status: &'static str,
    verdict: Option<&'static str>,
    /// The reason's stable key on `pending`.
    cause: Option<&'static str>,
    checks: Vec<Reported>,
}

/// The recorded verdict is the correctness floor. Each row is a recorded
/// witness, one head's answers (superseded runs, stale pre-approval
/// failures, request-only rollups, rerun attempts and newer siblings,
/// required sets and bound workflows, the suite join's omissions, the
/// `latest` listing, gh's slash-joined key, the order among equal or absent
/// starts, the run-less pick, the graph's null nodes and the startup-failure
/// correction), with the status, verdict, cause key and reported members
/// recorded over the same answers under the recorded corrections. A verdict
/// that changes here is one named correction.
#[test]
fn the_recorded_witnesses_keep_their_verdicts() {
    let rows = [
        Witness {
            defect: "the cancelled jobs of a superseded run counted as failures",
            fixture: "superseded-run-cancelled-jobs",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![
                row("License Key Guard", "check-run", "success", "pass"),
                row("Changes", "check-run", "in_progress", "pending"),
            ],
        },
        Witness {
            defect: "a stale pre-approval failure read as terminal while the approved run is active",
            fixture: "stale-preapproval-active-approved",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![
                row("Build", "check-run", "in_progress", "pending"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "a pre-approval failure with no fresh substantive run left pending",
            fixture: "stale-preapproval-no-fresh-run",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("CI Gate Publisher", "check-run", "skipped", "skipping"),
                row("Changes", "check-run", "skipped", "skipping"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "a failed approved run left pending beside its stale failure",
            fixture: "stale-preapproval-fresh-failed",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("Build", "check-run", "failure", "fail"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "a lagging aggregate judged settled on the approved run's green jobs alone",
            fixture: "stale-preapproval-status-lag",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("Build", "check-run", "success", "pass"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "the replacement status published against the approved run read as stale",
            fixture: "approved-status-replaced",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![
                row("CI Gate Publisher", "check-run", "success", "pass"),
                row("Build", "check-run", "success", "pass"),
                row("CI Required", "commit-status", "success", "pass"),
            ],
        },
        Witness {
            defect: "a request-only rollup judged final while a substantive run is active",
            fixture: "request-only-run-active",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("actions-run-active"),
            checks: vec![row("request", "check-run", "success", "pass")],
        },
        Witness {
            defect: "a request-only rollup held after its substantive run completed",
            fixture: "request-only-run-completed",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("request", "check-run", "success", "pass")],
        },
        Witness {
            defect: "an active optional check holding a satisfied required set",
            fixture: "required-build-optional-docs-active",
            required_only: true,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "a required context nothing reports yet read as satisfied",
            fixture: "required-build-missing",
            required_only: true,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("build", "required", "expected", "pending")],
        },
        Witness {
            defect: "a failed latest run hidden behind a request-only rollup",
            fixture: "failed-run-behind-request-only",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("request", "check-run", "success", "pass"),
                row(
                    ".github/workflows/wf-245303662.yml",
                    "workflow-run",
                    "failure",
                    "fail",
                ),
            ],
        },
        Witness {
            defect: "another workflow's newer success erasing a failure",
            fixture: "other-workflow-success-beside-failure",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("request", "check-run", "success", "pass"),
                row(
                    ".github/workflows/wf-245303662.yml",
                    "workflow-run",
                    "failure",
                    "fail",
                ),
            ],
        },
        Witness {
            defect: "a later skipped dispatch erasing a substantive failure",
            fixture: "skipped-dispatch-after-failure",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("request", "check-run", "success", "pass"),
                row(
                    ".github/workflows/wf-245303662.yml",
                    "workflow-run",
                    "failure",
                    "fail",
                ),
            ],
        },
        Witness {
            defect: "a successful rerun attempt of an older run id read as superseded by the failed newer dispatch",
            fixture: "rerun-attempt-success-older-id",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("request", "check-run", "success", "pass")],
        },
        Witness {
            defect: "a cancelled run's failure read as terminal while a newer sibling is active",
            fixture: "newer-sibling-active",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            checks: vec![
                row("CI Gate Publisher", "check-run", "expected", "pending"),
                row("Lint", "check-run", "expected", "pending"),
                row("Changes", "check-run", "expected", "pending"),
                row("CI Required", "commit-status", "expected", "pending"),
            ],
        },
        Witness {
            defect: "a cancelled run's frozen failures kept beside the newer sibling's success",
            fixture: "newer-sibling-success",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("CI Required", "commit-status", "success", "pass")],
        },
        Witness {
            defect: "a cancelled run with no newer sibling left pending",
            fixture: "cancelled-run-alone",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("CI Gate Publisher", "check-run", "failure", "fail"),
                row("Lint", "check-run", "cancelled", "fail"),
                row("Changes", "check-run", "cancelled", "fail"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "an in-flight attempt of an older run id not read as the current run",
            fixture: "rerun-attempt-active",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            checks: vec![
                row("CI Gate Publisher", "check-run", "expected", "pending"),
                row("Lint", "check-run", "expected", "pending"),
                row("Changes", "check-run", "expected", "pending"),
                row("CI Required", "commit-status", "expected", "pending"),
            ],
        },
        Witness {
            defect: "a later skipped job of one name read past for its earlier success",
            fixture: "later-skipped-job",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("skipped-only"),
            checks: vec![row("build", "check-run", "skipped", "skipping")],
        },
        Witness {
            defect: "a run-less check's later failure hidden by its earlier success",
            fixture: "runless-later-failure",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![row("external", "check-run", "failure", "fail")],
        },
        Witness {
            defect: "a failed newer run hidden by the older run's green jobs and aggregate",
            fixture: "rerun-incident",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("CI Gate Publisher", "check-run", "success", "pass"),
                row("build", "check-run", "success", "pass"),
                row("CI Required", "commit-status", "success", "pass"),
                row(
                    ".github/workflows/ci.yml",
                    "workflow-run",
                    "failure",
                    "fail",
                ),
            ],
        },
        Witness {
            defect: "a job's later failure hidden by its earlier success",
            fixture: "later-failed-job",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![row("build", "check-run", "failure", "fail")],
        },
        Witness {
            defect: "an older run's aggregate status scoped out with that run's job",
            fixture: "stale-aggregate-status",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![
                row("build", "check-run", "success", "pass"),
                row("CI Required", "commit-status", "success", "pass"),
            ],
        },
        Witness {
            defect: "a failed aggregate status targeting a job-less run dropped as stale",
            fixture: "failed-run-status-no-jobs",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("build", "check-run", "success", "pass"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "a bound job scoped out by a later-started execution read as satisfied",
            fixture: "required-two-runs-bound-dropped",
            required_only: true,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("request", "required", "expected", "pending")],
        },
        Witness {
            defect: "a required context's older-run aggregate scoped out as stale",
            fixture: "required-stale-aggregate",
            required_only: true,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("CI Required", "commit-status", "success", "pass")],
        },
        Witness {
            defect: "a bound successful run passing over its failed own check",
            fixture: "bound-run-failed-own-check",
            required_only: true,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![row("request", "check-run", "failure", "fail")],
        },
        Witness {
            defect: "an external failed check whose details URL names an active run read as terminal",
            fixture: "external-check-linking-active-run",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            checks: vec![row("build", "check-run", "expected", "pending")],
        },
        Witness {
            defect: "a bound job whose details URL is not its page matched by id",
            fixture: "bound-job-details-url-apart",
            required_only: true,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("request", "required", "expected", "pending")],
        },
        Witness {
            defect: "a startup-failed job bucketed pending beside a failed status targeting an unheld run",
            fixture: "startup-failure-beside-unheld-status",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![
                row("request", "check-run", "startup_failure", "fail"),
                row("CI Required", "commit-status", "failure", "fail"),
            ],
        },
        Witness {
            defect: "two workflow ids sharing a display name grouped apart",
            fixture: "two-workflow-ids-one-name",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "null REST run names breaking the grouping of a later rerun",
            fixture: "rerun-null-run-names",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "a bound suite's in-progress rerun read as its completed predecessor",
            fixture: "bound-suite-rerun-in-progress",
            required_only: true,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("request", "check-run", "in_progress", "pending")],
        },
        Witness {
            defect: "gh's slash-joined key not colliding `build/CI` under `tests` with `build` under `CI/tests`",
            fixture: "slash-key-collision",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "two undated check runs of one name ordered by id before listing position",
            fixture: "undated-pair-listing-order",
            required_only: false,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            checks: vec![row("build", "check-run", "failure", "fail")],
        },
        Witness {
            defect: "a run-less status outranking the queued check sharing its name",
            fixture: "runless-status-beside-queued-check",
            required_only: false,
            status: "pending",
            verdict: None,
            cause: Some("checks-pending"),
            checks: vec![row("build", "check-run", "queued", "pending")],
        },
        Witness {
            defect: "a null node read by the detail while an unjoined sibling's node identifies the held run",
            fixture: "unjoined-sibling-node-names-run",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![
                row("test", "check-run", "success", "pass"),
                row("build", "check-run", "success", "pass"),
            ],
        },
        Witness {
            defect: "a run-less failed status outranking the successful check sharing its name",
            fixture: "runless-status-beside-success-check",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "two check runs of one name started alike ordered by id before listing position",
            fixture: "dated-pair-listing-order",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![row("build", "check-run", "success", "pass")],
        },
        Witness {
            defect: "the older run's build selected in place of the newer run's build and skipped docs",
            fixture: "newer-run-build-and-skipped-docs",
            required_only: false,
            status: "complete",
            verdict: Some("pass"),
            cause: None,
            checks: vec![
                row("docs", "check-run", "skipped", "skipping"),
                row("build", "check-run", "success", "pass"),
            ],
        },
    ];
    for w in rows {
        let gh = Github::recorded(w.fixture);
        let result = ok_result(&gh.verify(w.required_only));
        assert_answer(
            &gh,
            &result,
            &Answer {
                name: w.defect,
                status: w.status,
                verdict: w.verdict,
                cause: w.cause,
                checks: w.checks,
            },
        );
    }
}

/// A failed job's run is read from its link, the check run's `details_url`,
/// with the suite as the agreeing second source. With the check's REST
/// `check_suite` null the suite is read through the check-run node and the
/// failure is still held by its in-progress run; a failed check whose link
/// names a run the head does not hold is unresolved and held while a
/// substantive run is in flight, and terminal once none is; a check with no
/// link at all in an external suite is a proved external failure, terminal at
/// once; a check with no link whose node names a run GitHub does not identify
/// (`databaseId` null) is unresolved, held while the push run is in flight,
/// and records nothing.
#[test]
fn a_failed_check_is_associated_through_its_link_and_held_while_unresolved() {
    let in_flight = run(700, HEAD, "in_progress", Value::Null);
    let settled = run(700, HEAD, "completed", json!("success"));
    let linked_to = |run: u64, suite: Value| {
        with(
            with(
                check_run_in(Some(700), 9, json!("build"), "completed", json!("failure")),
                "details_url",
                json!(format!(
                    "https://github.com/{REPO}/actions/runs/{run}/job/9"
                )),
            ),
            "check_suite",
            suite,
        )
    };
    let unlinked = |suite: Value| {
        with(
            with(
                with(
                    check_run_in(
                        Some(SUITE),
                        9,
                        json!("build"),
                        "completed",
                        json!("failure"),
                    ),
                    "details_url",
                    Value::Null,
                ),
                "html_url",
                Value::Null,
            ),
            "check_suite",
            suite,
        )
    };
    struct Row {
        name: &'static str,
        check: Value,
        node: Value,
        run: Value,
        status: &'static str,
        verdict: Option<&'static str>,
        cause: Option<&'static str>,
        state: &'static str,
    }
    let rows = [
        Row {
            name: "a null REST check_suite, the node naming the in-progress run",
            check: linked_to(700, Value::Null),
            node: check_node(9, Some(700), Some((json!(700), "CI"))),
            run: in_flight.clone(),
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            state: "expected",
        },
        Row {
            name: "a null REST check_suite and null URLs, the node's run present but unidentified, a push run in flight",
            check: unlinked(Value::Null),
            node: check_node(9, Some(SUITE), Some((Value::Null, "CI"))),
            run: in_flight.clone(),
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            state: "expected",
        },
        Row {
            name: "a link naming a run the head does not hold, a substantive run in flight",
            check: linked_to(999, json!({"id": 700})),
            node: Value::Null,
            run: in_flight,
            status: "pending",
            verdict: None,
            cause: Some("failed-run-active"),
            state: "expected",
        },
        Row {
            name: "a link naming a run the head does not hold, every run settled",
            check: linked_to(999, json!({"id": 700})),
            node: Value::Null,
            run: settled.clone(),
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            state: "failure",
        },
        Row {
            name: "no link, an external suite: a proved external failure",
            check: unlinked(json!({"id": SUITE})),
            node: check_node(9, Some(SUITE), None),
            run: settled,
            status: "complete",
            verdict: Some("fail"),
            cause: None,
            state: "failure",
        },
    ];
    for r in rows {
        let mut gh = Github::green();
        let nodes: Vec<Value> = [r.node].into_iter().filter(|n| !n.is_null()).collect();
        gh.answer(&check_runs(HEAD, 1), check_runs_page(1, vec![r.check]))
            .answer(&runs(HEAD, 1), runs_page(vec![r.run]))
            .answer(GRAPHQL, self::nodes(&nodes));
        let result = ok_result(&gh.verify(false));
        assert_eq!(result["status"], r.status, "{}: {result}", r.name);
        assert_eq!(
            result["verdict"].as_str(),
            r.verdict,
            "{}: {result}",
            r.name
        );
        if let Some(cause) = r.cause {
            assert_eq!(key(&result), cause, "{}: {result}", r.name);
        }
        let bucket = if r.state == "expected" {
            "pending"
        } else {
            "fail"
        };
        assert_eq!(
            checks(&result),
            vec![row("build", "check-run", r.state, bucket)],
            "{}: {result}",
            r.name
        );
        assert_eq!(
            gh.state().get("verification").is_some(),
            r.verdict.is_some(),
            "{}",
            r.name
        );
        assert_pinned(&gh.log(), HEAD);
    }
}

/// A run whose workflow the repository's list lacks is
/// judged under the workflow fetched by id, as gh fetches it, so a
/// successful historical run of a deleted workflow passes; membership in
/// the list is no prerequisite. The fetch's refusals are in the malformed
/// table.
/// A job's workflow name the repository's list lacks is
/// read through the graph, the check's `checkSuite.workflowRun.workflow.name`
/// (the route `gh pr checks` read every name by), before the REST detail
/// by id, which is read only when the graph does not resolve the check's
/// node; a 404 on the detail (gh `shared.go:460-470`, an organization
/// ruleset workflow) refuses nothing while the graph names it.
#[test]
fn a_workflow_the_list_lacks_is_named_through_the_graph_then_by_id() {
    let passes = |result: &Value| {
        assert_eq!(result["status"], "complete", "{result}");
        assert_eq!(result["verdict"], "pass");
        assert_eq!(
            checks(result),
            vec![
                row("test", "check-run", "success", "pass"),
                row("build", "check-run", "success", "pass"),
            ]
        );
    };
    let by_id = format!("api {}", workflow_by_id(424_242));
    let graph = |l: &String| l.starts_with("api graphql ") && l.contains("MDg6Q2hlY2tSdW40");

    // The graph names it; the detail answers 404 and is never asked.
    let mut gh = Github::green();
    gh.answer(&runs(HEAD, 1), unlisted_run())
        .answer(GRAPHQL, nodes(&fixture_check_nodes(700, "Old CI")));
    passes(&ok_result(&gh.verify(false)));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    assert!(log.iter().any(graph), "{log:?}");
    assert!(!log.contains(&by_id), "{log:?}");

    // The graph does not resolve the check runs' nodes; the detail by id
    // answers, after the graph was asked.
    let mut gh = Github::green();
    gh.answer(&runs(HEAD, 1), unlisted_run())
        .answer(GRAPHQL, nodes(&[]))
        .answer(&workflow_by_id(424_242), workflow_object(424_242, "Old CI"));
    passes(&ok_result(&gh.verify(false)));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    let graph_at = log.iter().position(graph);
    let by_id_at = log.iter().position(|l| *l == by_id);
    assert!(
        graph_at.is_some() && by_id_at.is_some() && graph_at < by_id_at,
        "{log:?}"
    );

    // The graph request fails: a failed route for check runs REST already
    // joined to the run, so the detail by id is still tried and names it.
    let mut gh = Github::green();
    gh.answer(&runs(HEAD, 1), unlisted_run())
        .fail(GRAPHQL)
        .answer(&workflow_by_id(424_242), workflow_object(424_242, "Old CI"));
    passes(&ok_result(&gh.verify(false)));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    let graph_at = log.iter().position(graph);
    let by_id_at = log.iter().position(|l| *l == by_id);
    assert!(
        graph_at.is_some() && by_id_at.is_some() && graph_at < by_id_at,
        "{log:?}"
    );

    // The graph call fails having printed the complete answer with no
    // errors: its output is admitted through no error, so this is a failed
    // route for check runs REST already joined, and the detail by id is
    // tried and names it, after the graph was asked.
    let mut gh = Github::green();
    gh.answer(&runs(HEAD, 1), unlisted_run())
        .failed_printing(
            GRAPHQL,
            json!({"data": {"nodes": fixture_check_nodes(700, "Old CI")}}),
        )
        .answer(&workflow_by_id(424_242), workflow_object(424_242, "Old CI"));
    passes(&ok_result(&gh.verify(false)));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    let graph_at = log.iter().position(graph);
    let by_id_at = log.iter().position(|l| *l == by_id);
    assert!(
        graph_at.is_some() && by_id_at.is_some() && graph_at < by_id_at,
        "{log:?}"
    );

    // GitHub cannot resolve one check's node and says so with a field
    // error at its path, a reply gh prints with a nonzero exit (the fake
    // exits 1 on it as gh does); the sibling node in the same reply names
    // the workflow, so the detail, answering 404, is never asked.
    let mut gh = Github::green();
    let fixture_nodes = fixture_check_nodes(700, "Old CI");
    let errored = fixture_nodes[0]["id"].clone();
    gh.answer(&runs(HEAD, 1), unlisted_run()).answer(
        GRAPHQL,
        with(nodes(&fixture_nodes[1..]), "errored", json!([errored])),
    );
    passes(&ok_result(&gh.verify(false)));
    let log = gh.log();
    assert_pinned(&log, HEAD);
    assert!(log.iter().any(graph), "{log:?}");
    assert!(!log.contains(&by_id), "{log:?}");
}

/// Under `required_only` the base's named contexts alone decide; a context
/// no check reports yet is expected, and a red optional check is not a
/// failure.
#[test]
fn required_only_judges_the_named_contexts_alone() {
    let mut gh = Github::green();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(
            2,
            vec![
                check_run(json!("build"), "completed", json!("success")),
                check_run(json!("lint"), "completed", json!("failure")),
            ],
        ),
    )
    .answer(&rules(1), json!([status_checks_rule(&["build"])]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "pass");
    assert_eq!(
        checks(&result),
        vec![row("build", "check-run", "success", "pass")]
    );
    assert_pinned(&gh.log(), HEAD);

    // A classic protection context not on the head yet.
    let mut gh = Github::green();
    gh.answer(&branch(), protected(true, &["build", "deploy"]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(key(&result), "checks-pending");
    assert_eq!(
        checks(&result),
        vec![
            row("build", "check-run", "success", "pass"),
            row("deploy", "required", "expected", "pending"),
        ]
    );
    assert!(gh.state().get("verification").is_none());
}

/// `none` holds only once every absence probe was read to its
/// last page; a later page that says CI exists keeps it off.
#[test]
fn none_needs_every_absence_probe_read_to_its_last_page() {
    let disabled = ["disabled_manually"; 100];
    let mut gh = Github::bare();
    gh.answer(&workflows(1), workflows_page(150, &disabled))
        .answer(
            &workflows(2),
            workflows_page_from(150, WORKFLOW_ID + 100, &disabled[..50]),
        );
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "none");
    assert_eq!(result["checks"], json!([]));
    assert_eq!(gh.state()["verification"]["verdict"], "none");
    let log = gh.log();
    assert_pinned(&log, HEAD);
    for read in [
        check_runs(HEAD, 1),
        check_suites(HEAD, 1),
        statuses(HEAD, 1),
        runs(HEAD, 1),
        rules(1),
        branch(),
        workflows(1),
        workflows(2),
    ] {
        assert!(
            log.contains(&format!("api {read}")),
            "{read} not in {log:?}"
        );
    }
    assert!(!log.contains(&format!("api {}", workflows(3))), "{log:?}");

    struct Row {
        name: &'static str,
        set: fn(&mut Github),
    }
    let rows = [
        Row {
            name: "an active workflow on the second page",
            set: |gh| {
                let disabled = ["disabled_manually"; 100];
                gh.answer(&workflows(1), workflows_page(101, &disabled))
                    .answer(
                        &workflows(2),
                        workflows_page_from(101, WORKFLOW_ID + 100, &["active"]),
                    );
            },
        },
        Row {
            name: "a protected base",
            set: |gh| {
                gh.answer(&branch(), protected(true, &[]));
            },
        },
        Row {
            name: "a gating rule that names no context",
            set: |gh| {
                gh.answer(&rules(1), json!([status_checks_rule(&[])]));
            },
        },
        Row {
            name: "a run on the head",
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![run(702, HEAD, "completed", json!("success"))]),
                )
                .answer(&workflows(1), workflows_page(1, &["disabled_manually"]));
            },
        },
    ];
    for r in rows {
        let mut gh = Github::bare();
        (r.set)(&mut gh);
        let result = ok_result(&gh.verify(true));
        assert_eq!(result["status"], "pending", "{}: {result}", r.name);
        assert_eq!(key(&result), "checks-unregistered", "{}: {result}", r.name);
        assert!(gh.state().get("verification").is_none(), "{}", r.name);
    }
}

/// A reply outside the documented shape or value set, a page set that does
/// not add up, a collection at its endpoint's cap and a failed request
/// each end `unreadable` with the endpoint's cause, never a verdict,
/// whether or not the selection would have discarded the malformed
/// member. The rows cover malformed replies, the Actions replies, the
/// snapshot's own, absent or null required fields, present nulls on
/// fields documented optional and not nullable, and discarded members,
/// non-object parameters and caps.
#[test]
fn malformed_replies_are_unreadable_with_their_cause() {
    for r in malformed_rows() {
        assert_unreadable(r);
    }
}

/// One malformed reply: how to plant it in the green world, its cause, and
/// for a failed call the detail where the row fixes it: the line the fake
/// wrote to stderr, as gh writes `gh: <message>` for a reply carrying
/// errors (`api.go:557`), which the transport takes before the body it
/// printed; `None` asserts a non-empty detail alone.
struct Malformed {
    name: &'static str,
    required_only: bool,
    set: fn(&mut Github),
    cause: &'static str,
    detail: Option<&'static str>,
}

fn malformed_rows() -> Vec<Malformed> {
    vec![
        Malformed {
            name: "a check run without a name",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        1,
                        vec![check_run(Value::Null, "completed", json!("success"))],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check run with an undocumented conclusion",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        1,
                        vec![check_run(json!("build"), "completed", json!("mystery"))],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a completed check run without a conclusion",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(1, vec![check_run(json!("build"), "completed", Value::Null)]),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check run with an undocumented status",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(1, vec![check_run(json!("build"), "weird", Value::Null)]),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check-runs page set whose total disagrees",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        3,
                        vec![
                            check_run(json!("build"), "completed", json!("success")),
                            check_run(json!("test"), "completed", json!("success")),
                        ],
                    ),
                )
                .answer(&check_runs(HEAD, 2), check_runs_page(3, vec![]));
            },
            cause: "check-runs-total-mismatch",
            detail: None,
        },
        Malformed {
            name: "a check-runs page short of the total that a later page would complete",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        3,
                        vec![
                            check_run(json!("build"), "completed", json!("success")),
                            check_run(json!("test"), "completed", json!("success")),
                        ],
                    ),
                )
                .answer(
                    &check_runs(HEAD, 2),
                    check_runs_page(
                        3,
                        vec![check_run(json!("lint"), "completed", json!("success"))],
                    ),
                );
            },
            cause: "check-runs-total-mismatch",
            detail: None,
        },
        Malformed {
            name: "a commit status with an undocumented state",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &statuses(HEAD, 1),
                    statuses_page(vec![status("external", "weird")]),
                );
            },
            cause: "statuses-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run with an undocumented conclusion",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![run(700, HEAD, "completed", json!("mystery"))]),
                );
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a completed Actions run without a conclusion",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![run(700, HEAD, "completed", Value::Null)]),
                );
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run with an undocumented status",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![run(700, HEAD, "weird", Value::Null)]),
                );
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run of another head",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![run(700, MOVED, "completed", json!("success"))]),
                );
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "rules {}",
            required_only: true,
            set: |gh| {
                gh.answer(&rules(1), json!({}));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a required_status_checks rule without its parameters",
            required_only: true,
            set: |gh| {
                gh.answer(
                    &rules(1),
                    json!([{"type": "required_status_checks", "parameters": {}}]),
                );
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "rules [null]",
            required_only: true,
            set: |gh| {
                gh.answer(&rules(1), json!([null]));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a rule of an undocumented type",
            required_only: true,
            set: |gh| {
                gh.answer(&rules(1), json!([{"type": "mystery"}]));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a branch answer whose protection is null",
            required_only: true,
            set: |gh| {
                gh.answer(
                    &branch(),
                    json!({"name": "main", "commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": false, "protection": null}),
                );
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a branch answer without a protection object",
            required_only: true,
            set: |gh| {
                gh.answer(&branch(), json!({"name": "main", "commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": false}));
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a workflow member without a readable state",
            required_only: true,
            set: |gh| {
                gh.answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
                    .answer(&runs(HEAD, 1), runs_page(vec![]))
                    .answer(
                        &workflows(1),
                        json!({"total_count": 1, "workflows": [null]}),
                    );
            },
            cause: "workflows-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a workflows page set whose total disagrees",
            required_only: true,
            set: |gh| {
                gh.answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
                    .answer(&runs(HEAD, 1), runs_page(vec![]))
                    .answer(&workflows(1), workflows_page(2, &["disabled_manually"]))
                    .answer(&workflows(2), workflows_page_from(2, WORKFLOW_ID + 1, &[]));
            },
            cause: "workflows-total-mismatch",
            detail: None,
        },
        // A required field that is absent or null is not an
        // empty requirement or an admissible member.
        Malformed {
            name: "classic protection whose required_status_checks is {}",
            required_only: true,
            set: |gh| {
                gh.answer(&branch(), classic(json!({})));
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "classic protection with only checks: []",
            required_only: true,
            set: |gh| {
                gh.answer(&branch(), classic(json!({"checks": []})));
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "classic protection with only contexts: []",
            required_only: true,
            set: |gh| {
                gh.answer(&branch(), classic(json!({"contexts": []})));
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "classic protection whose required_status_checks is null",
            required_only: true,
            set: |gh| {
                gh.answer(&branch(), classic(Value::Null));
            },
            cause: "protection-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a queued check run without a conclusion key",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        2,
                        vec![
                            check_run(json!("build"), "completed", json!("success")),
                            without(
                                check_run(json!("test"), "queued", Value::Null),
                                "conclusion",
                            ),
                        ],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check run without a check_suite key",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        1,
                        vec![without(
                            check_run(json!("build"), "completed", json!("success")),
                            "check_suite",
                        )],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check run without a started_at key",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        1,
                        vec![without(
                            check_run(json!("build"), "completed", json!("success")),
                            "started_at",
                        )],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a required workflow without its repository_id",
            required_only: true,
            set: |gh| {
                gh.answer(
                    &rules(1),
                    json!([{"type": "workflows", "parameters": {"workflows": [{"path": WORKFLOW_PATH, "ref": "refs/heads/main", "sha": WORKFLOW_SHA}]}}]),
                );
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a queued Actions run without a conclusion key",
            required_only: false,
            set: |gh| {
                let queued = without(run(700, HEAD, "queued", Value::Null), "conclusion");
                gh.answer(&runs(HEAD, 1), runs_page(vec![queued]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run without its workflow_id",
            required_only: false,
            set: |gh| {
                let unowned = without(run(700, HEAD, "completed", json!("success")), "workflow_id");
                gh.answer(&runs(HEAD, 1), runs_page(vec![unowned]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run whose check_suite_node_id is null",
            required_only: false,
            set: |gh| {
                let odd = with(
                    run(700, HEAD, "completed", json!("success")),
                    "check_suite_node_id",
                    Value::Null,
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![odd]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a check run without an html_url key",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        1,
                        vec![without(
                            check_run(json!("build"), "completed", json!("success")),
                            "html_url",
                        )],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        // The binding proof's own replies refuse like
        // every other: a nodes answer without its data (gh exits nonzero
        // on every reply carrying errors, so its cause is the failed
        // call's, the line it wrote to stderr), one without its nodes, a
        // repository answer for another name, and failed requests. The one
        // reply carrying errors that is read, a field error at a node's
        // own path, leaves the candidate unproven instead (the binding
        // test's unproven rows). A failed call that printed a complete,
        // error-free answer is read through no error: its output is not
        // admitted, and its failure is the cause with what it printed.
        Malformed {
            name: "a suite-nodes answer carrying errors",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(
                    GRAPHQL,
                    json!({"data": null, "errors": [{"message": "Something went wrong"}]}),
                );
            },
            cause: "workflow-files-read-failed",
            detail: Some("gh: Something went wrong"),
        },
        Malformed {
            name: "a failed suite-nodes call that printed the complete answer with no errors",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.failed_printing(
                    GRAPHQL,
                    json!({"data": {"nodes": [suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA))]}}),
                );
            },
            cause: "workflow-files-read-failed",
            detail: None,
        },
        Malformed {
            name: "a failed suite-nodes call that printed the complete answer with an empty errors list",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.failed_printing(
                    GRAPHQL,
                    json!({"data": {"nodes": [suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA))]}, "errors": []}),
                );
            },
            cause: "workflow-files-read-failed",
            detail: None,
        },
        Malformed {
            name: "a suite-nodes answer whose nodes are not an array",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(
                    GRAPHQL,
                    json!({"data": {"nodes": {"__typename": "CheckSuite", "id": "CS_1", "databaseId": 1, "workflowRun": null}}}),
                );
            },
            cause: "workflow-files-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a suite node whose runAttempt is null",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                let mut node = suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA));
                node["workflowRun"]["runAttempt"] = Value::Null;
                gh.answer(GRAPHQL, nodes(&[node]));
            },
            cause: "workflow-files-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a failed suite-nodes request",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.fail(GRAPHQL);
            },
            cause: "workflow-files-read-failed",
            detail: None,
        },
        Malformed {
            name: "a source repository answer for another name",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(
                    &source_repository(),
                    repository(SOURCE_REPO_ID, "owner/renamed"),
                );
            },
            cause: "source-repository-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a source repository answer without its id",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(&source_repository(), json!({"full_name": SOURCE_REPO}));
            },
            cause: "source-repository-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a failed source repository request",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.fail(&source_repository());
            },
            cause: "source-repository-read-failed",
            detail: None,
        },
        // A present null on a field documented optional and not nullable
        // is not the reading for omission.
        Malformed {
            name: "an Actions run whose run_attempt is null",
            required_only: false,
            set: |gh| {
                let odd = with(
                    run(700, HEAD, "completed", json!("success")),
                    "run_attempt",
                    Value::Null,
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![odd]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run whose run_started_at is null",
            required_only: false,
            set: |gh| {
                let odd = with(
                    run(700, HEAD, "completed", json!("success")),
                    "run_started_at",
                    Value::Null,
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![odd]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run whose check_suite_id is null",
            required_only: false,
            set: |gh| {
                let odd = with(
                    run(700, HEAD, "completed", json!("success")),
                    "check_suite_id",
                    Value::Null,
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![odd]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run without its event",
            required_only: false,
            set: |gh| {
                let odd = without(run(700, HEAD, "completed", json!("success")), "event");
                gh.answer(&runs(HEAD, 1), runs_page(vec![odd]));
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a required workflow whose sha is null",
            required_only: true,
            set: |gh| {
                let mut rule = workflows_rule(None);
                rule["parameters"]["workflows"][0]["sha"] = Value::Null;
                gh.answer(&rules(1), json!([rule]));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a rule whose parameters are null",
            required_only: true,
            set: |gh| {
                gh.answer(&rules(1), json!([{"type": "creation", "parameters": null}]));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        // A member the selection would discard is validated
        // first; a declared object is an object for every kind; a
        // collection at its endpoint's cap is not complete.
        Malformed {
            name: "a discarded check run of a re-run attempt whose conclusion is null",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(
                        2,
                        vec![
                            check_run_in(Some(SUITE), 9, json!("build"), "completed", Value::Null),
                            check_run_in(
                                Some(SUITE),
                                12,
                                json!("build"),
                                "completed",
                                json!("success"),
                            ),
                        ],
                    ),
                );
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an older Actions run the selection would drop whose conclusion is null",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &runs(HEAD, 1),
                    runs_page(vec![
                        run(700, HEAD, "completed", Value::Null),
                        execution(
                            701,
                            1,
                            "2026-01-29T15:20:00Z",
                            HEAD,
                            "completed",
                            json!("success"),
                        ),
                    ]),
                );
            },
            cause: "actions-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a rule whose parameters are an array",
            required_only: true,
            set: |gh| {
                gh.answer(
                    &rules(1),
                    json!([{"type": "code_quality", "parameters": []}, status_checks_rule(&["build"])]),
                );
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a rule whose parameters are a string",
            required_only: true,
            set: |gh| {
                gh.answer(&rules(1), json!([{"type": "creation", "parameters": "x"}]));
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a rule whose parameters are a number",
            required_only: true,
            set: |gh| {
                gh.answer(
                    &rules(1),
                    json!([{"type": "required_status_checks", "parameters": 7}]),
                );
            },
            cause: "rules-response-invalid",
            detail: None,
        },
        Malformed {
            name: "an Actions run set at the search cap",
            required_only: false,
            set: |gh| {
                for p in 1..=10u64 {
                    let members: Vec<Value> = (0..100u64)
                        .map(|i| run(10_000 + p * 100 + i, HEAD, "completed", json!("success")))
                        .collect();
                    gh.answer(&runs(HEAD, p as usize), runs_page_of(1000, members));
                }
            },
            cause: "actions-runs-capped",
            detail: None,
        },
        Malformed {
            name: "a head whose check suites reach the endpoint's cap",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &check_suites(HEAD, 1),
                    check_suites_page(1000, (1..=100).collect()),
                );
            },
            cause: "check-runs-capped",
            detail: None,
        },
        Malformed {
            name: "a check-suites count answer without its total",
            required_only: false,
            set: |gh| {
                gh.answer(&check_suites(HEAD, 1), json!({"check_suites": [{"id": 5}]}));
            },
            cause: "check-suites-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a failed check-suites count read",
            required_only: false,
            set: |gh| {
                gh.fail(&check_suites(HEAD, 1));
            },
            cause: "check-suites-read-failed",
            detail: None,
        },
        Malformed {
            name: "a check-runs answer that is not JSON",
            required_only: false,
            set: |gh| {
                gh.text(&check_runs(HEAD, 1), "<html>502</html>");
            },
            cause: "check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a failed check-runs request",
            required_only: false,
            set: |gh| {
                gh.fail(&check_runs(HEAD, 1));
            },
            cause: "check-runs-read-failed",
            detail: None,
        },
        Malformed {
            name: "a check-runs request that answered nothing",
            required_only: false,
            set: |gh| {
                gh.text(&check_runs(HEAD, 1), "\n");
            },
            cause: "check-runs-read-failed",
            detail: None,
        },
        Malformed {
            name: "a failed rules request",
            required_only: true,
            set: |gh| {
                gh.fail(&rules(1));
            },
            cause: "rules-read-failed",
            detail: None,
        },
        Malformed {
            name: "a failed protection request",
            required_only: true,
            set: |gh| {
                gh.fail(&branch());
            },
            cause: "protection-read-failed",
            detail: None,
        },
        // The check-run nodes read, made for a check
        // whose suite no run on the head carries, refuses like every
        // other; a run whose workflow the repository's list lacks is not
        // the documented answer.
        Malformed {
            name: "a check-run nodes answer carrying errors",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), runs_page(vec![]))
                    .answer(GRAPHQL, json!({"data": null, "errors": [{"message": "x"}]}));
            },
            cause: "check-run-suites-read-failed",
            detail: Some("gh: x"),
        },
        // gh prints a reply carrying errors and exits nonzero; an error at
        // a node's own path leaves that node null and the reply readable
        // through that exit, and an error at any other path, or beside a
        // present node, leaves the call's failure as the cause. A failed
        // call that printed a complete, error-free answer is read through
        // no error, so for an unjoined check nothing names its suite.
        Malformed {
            name: "a check-run nodes answer whose error names a path other than a node",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), runs_page(vec![])).answer(
                    GRAPHQL,
                    json!({"data": {"nodes": [null, null]}, "errors": [{"path": ["nodes", 0, "checkSuite"], "message": "x"}]}),
                );
            },
            cause: "check-run-suites-read-failed",
            detail: Some("gh: x"),
        },
        Malformed {
            name: "a check-run nodes answer whose error names a present node",
            required_only: false,
            set: |gh| {
                let nodes = external_nodes(
                    fixture("check-runs.json")["check_runs"].as_array().unwrap(),
                    &[],
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![])).answer(
                    GRAPHQL,
                    json!({"data": {"nodes": nodes}, "errors": [{"path": ["nodes", 0], "message": "x"}]}),
                );
            },
            cause: "check-run-suites-read-failed",
            detail: Some("gh: x"),
        },
        Malformed {
            name: "a failed check-run nodes call that printed the complete answer with no errors",
            required_only: false,
            set: |gh| {
                let nodes = external_nodes(
                    fixture("check-runs.json")["check_runs"].as_array().unwrap(),
                    &[],
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![]))
                    .failed_printing(GRAPHQL, json!({"data": {"nodes": nodes}}));
            },
            cause: "check-run-suites-read-failed",
            detail: None,
        },
        Malformed {
            name: "a null check-run node for a listed check run",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), runs_page(vec![]))
                    .answer(GRAPHQL, nodes(&[]));
            },
            cause: "check-run-suites-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a failed check-run nodes request",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), runs_page(vec![])).fail(GRAPHQL);
            },
            cause: "check-run-suites-read-failed",
            detail: None,
        },
        // A job's workflow name the list lacks is read through the graph,
        // then by id; the detail is reached once the graph did not resolve
        // the check's node or the graph request failed, and a detail that
        // fails or answers another shape leaves the name unreadable by every
        // route.
        Malformed {
            name: "a joined check run whose workflow the list lacks, its node unresolved and the fetch by id failing",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run())
                    .answer(GRAPHQL, nodes(&[]));
            },
            cause: "workflow-read-failed",
            detail: None,
        },
        Malformed {
            name: "a joined check run whose workflow the list lacks, the graph request and the fetch by id both failing",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run()).fail(GRAPHQL);
            },
            cause: "workflow-read-failed",
            detail: None,
        },
        Malformed {
            name: "a joined check run whose workflow the list lacks, the graph answer carrying an error at another path and the fetch by id failing",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run()).answer(
                    GRAPHQL,
                    json!({"data": {"nodes": [null, null]}, "errors": [{"path": ["nodes", 0, "checkSuite"], "message": "x"}]}),
                );
            },
            cause: "workflow-read-failed",
            detail: None,
        },
        Malformed {
            name: "a workflow fetched by id without its name",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run())
                    .answer(GRAPHQL, nodes(&[]))
                    .answer(
                        &workflow_by_id(424_242),
                        without(workflow_object(424_242, "Old CI"), "name"),
                    );
            },
            cause: "workflow-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a workflow fetched by id naming another id",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run())
                    .answer(GRAPHQL, nodes(&[]))
                    .answer(&workflow_by_id(424_242), workflow_object(424_243, "Old CI"));
            },
            cause: "workflow-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a joined check run whose workflow the list lacks and whose node's suite names no run",
            required_only: false,
            set: |gh| {
                gh.answer(&runs(HEAD, 1), unlisted_run()).answer(
                    GRAPHQL,
                    nodes(
                        &fixture_check_nodes(700, "Old CI")
                            .into_iter()
                            .map(|n| with(n, "checkSuite", json!({"workflowRun": null})))
                            .collect::<Vec<_>>(),
                    ),
                );
            },
            cause: "check-run-suites-response-invalid",
            detail: None,
        },
        // The suite read of a bound run refuses like
        // every other collection; its members decode as check runs.
        Malformed {
            name: "a suite check run without a name",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(
                    &suite_check_runs(700, 1),
                    check_runs_page(
                        1,
                        vec![check_run_in(
                            Some(700),
                            9,
                            Value::Null,
                            "completed",
                            json!("success"),
                        )],
                    ),
                );
            },
            cause: "suite-check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a completed suite check run without a conclusion",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(
                    &suite_check_runs(700, 1),
                    check_runs_page(
                        1,
                        vec![check_run_in(
                            Some(700),
                            9,
                            json!("request"),
                            "completed",
                            Value::Null,
                        )],
                    ),
                );
            },
            cause: "suite-check-runs-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a suite check-runs page set whose total disagrees",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.answer(&suite_check_runs(700, 1), check_runs_page(2, vec![]));
            },
            cause: "suite-check-runs-total-mismatch",
            detail: None,
        },
        Malformed {
            name: "a failed suite check-runs request",
            required_only: true,
            set: |gh| {
                *gh = bound_world();
                gh.fail(&suite_check_runs(700, 1));
            },
            cause: "suite-check-runs-read-failed",
            detail: None,
        },
        Malformed {
            name: "a workflow member without its name",
            required_only: false,
            set: |gh| {
                gh.answer(
                    &workflows(1),
                    json!({"total_count": 1, "workflows": [{"id": WORKFLOW_ID, "state": "active"}]}),
                );
            },
            cause: "workflows-response-invalid",
            detail: None,
        },
        Malformed {
            name: "a second workflows page that fails",
            required_only: true,
            set: |gh| {
                let disabled = ["disabled_manually"; 100];
                gh.answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
                    .answer(&runs(HEAD, 1), runs_page(vec![]))
                    .answer(&workflows(1), workflows_page(101, &disabled))
                    .fail(&workflows(2));
            },
            cause: "workflows-read-failed",
            detail: None,
        },
    ]
}

/// A malformed reply ends `unreadable` with its cause: no verdict, no
/// record, no reported check, the item untouched, every read pinned.
fn assert_unreadable(r: Malformed) {
    let mut gh = Github::green();
    (r.set)(&mut gh);
    let before = fs::read(gh.item()).unwrap();
    let result = ok_result(&gh.verify(r.required_only));
    assert_eq!(result["status"], "unreadable", "{}: {result}", r.name);
    assert_eq!(result["reason"], r.cause, "{}: {result}", r.name);
    assert!(result.get("verdict").is_none(), "{}: {result}", r.name);
    assert!(result.get("recorded").is_none(), "{}: {result}", r.name);
    assert_eq!(result["checks"], json!([]), "{}", r.name);
    match r.detail {
        Some(line) => assert_eq!(result["detail"], line, "{}: {result}", r.name),
        None if r.cause.ends_with("-read-failed") => assert!(
            !result["detail"].as_str().unwrap_or_default().is_empty(),
            "{}: {result}",
            r.name
        ),
        None => {}
    }
    assert_eq!(fs::read(gh.item()).unwrap(), before, "{}", r.name);
    assert_pinned(&gh.log(), HEAD);
}

/// Every read names the pinned sha; the branch's later head
/// is never asked for, so what it carries cannot change the verdict.
#[test]
fn a_moved_branch_head_is_never_read() {
    let mut gh = Github::green();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![check_run(json!("build"), "queued", Value::Null)]),
    )
    .answer(&runs(HEAD, 1), runs_page(vec![]))
    .answer(GRAPHQL, nodes(&[check_node(9, Some(SUITE), None)]))
    .answer(&check_runs(MOVED, 1), fixture("check-runs.json"))
    .answer(&check_suites(MOVED, 1), fixture("check-suites.json"))
    .answer(&statuses(MOVED, 1), fixture("status.json"))
    .answer(
        &runs(MOVED, 1),
        runs_page(vec![run(800, MOVED, "completed", json!("success"))]),
    );
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(key(&result), "checks-pending");
    assert_eq!(
        checks(&result),
        vec![row("build", "check-run", "queued", "pending")]
    );
    let log = gh.log();
    assert_pinned(&log, HEAD);
    assert!(log.iter().any(|l| l.contains(HEAD)), "{log:?}");
    assert!(gh.state().get("verification").is_none());
}

/// A required workflow binds to a run only when the run's own workflow file
/// is the rule's path and its suite node proves that file at the rule's
/// explicit source sha in the repository whose id the rule names; never
/// through a resolved ref. Its members are the bound run's check runs as its
/// suite's `latest` listing names them. Every unproven part leaves the
/// requirement expected, never passed and never failed.
#[test]
fn a_required_workflow_binds_only_through_its_proven_source() {
    // Bound: the run's path, its proof's path, repository and sha match the
    // rule, so its check run is the member.
    let gh = bound_world();
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "pass");
    assert_eq!(
        checks(&result),
        vec![row("request", "check-run", "success", "pass")]
    );
    let log = gh.log();
    assert_pinned(&log, HEAD);
    assert!(
        log.iter()
            .any(|l| l.starts_with("api graphql ") && l.contains(&suite_node_id(700))),
        "{log:?}"
    );
    assert!(
        log.contains(&format!("api {}", source_repository())),
        "{log:?}"
    );

    // The bound run's jobs are its suite's own listing, so a check run whose
    // suite the ref's listing nulls is the bound run's job whether its node
    // identifies the run or names it without an id; the member is the job the
    // rollup links to the run.
    for run_id in [json!(700), Value::Null] {
        let unsuited = check_run_in(None, 9, json!("request"), "completed", json!("success"));
        let mut gh = bound_world();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![unsuited.clone()]),
        )
        .answer(
            &suite_check_runs(700, 1),
            check_runs_page(1, vec![unsuited]),
        )
        .answer(
            GRAPHQL,
            nodes(&[
                suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA)),
                check_node(9, None, Some((run_id.clone(), "wf-161336"))),
            ]),
        );
        let result = ok_result(&gh.verify(true));
        assert_eq!(result["status"], "complete", "{run_id}: {result}");
        assert_eq!(result["verdict"], "pass", "{run_id}");
        assert_eq!(
            checks(&result),
            vec![row("request", "check-run", "success", "pass")],
            "{run_id}"
        );
    }

    // The suite lists `request` twice, completed in the
    // same second; which the `latest` listing names is the server's answer,
    // consumed as given. The rollup keeps the later-started one (gh's
    // rule), so the listing naming it passes and the listing naming the
    // other leaves that job missing.
    let twins = || {
        let older = check_run_in(
            Some(700),
            9,
            json!("request"),
            "completed",
            json!("success"),
        );
        let newer = with(
            check_run_in(
                Some(700),
                12,
                json!("request"),
                "completed",
                json!("success"),
            ),
            "started_at",
            json!("2026-01-29T15:12:00Z"),
        );
        (older, newer)
    };
    let (older, newer) = twins();
    let mut gh = bound_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(2, vec![older.clone(), newer.clone()]),
    )
    .answer(&suite_check_runs(700, 1), check_runs_page(1, vec![newer]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "pass");
    assert_eq!(
        checks(&result),
        vec![row("request", "check-run", "success", "pass")]
    );
    let (older, newer) = twins();
    let mut gh = bound_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(2, vec![older.clone(), newer]),
    )
    .answer(&suite_check_runs(700, 1), check_runs_page(1, vec![older]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(key(&result), "checks-pending");
    assert_eq!(
        checks(&result),
        vec![row("request", "required", "expected", "pending")]
    );
    assert!(gh.state().get("verification").is_none());

    struct Unproven {
        name: &'static str,
        set: fn(&mut Github),
    }
    let rows = [
        Unproven {
            name: "the proof names another source commit",
            set: |gh| {
                gh.answer(
                    GRAPHQL,
                    nodes(&[suite_node(700, 1, source_file(SOURCE_REPO, OTHER_SHA))]),
                );
            },
        },
        Unproven {
            name: "the rule names a repository the proof does not",
            set: |gh| {
                let mut rule = workflows_rule(Some(WORKFLOW_SHA));
                rule["parameters"]["workflows"][0]["repository_id"] = json!(8);
                gh.answer(&rules(1), json!([rule]));
            },
        },
        Unproven {
            name: "the proof names a fork with the same file at the same commit",
            set: |gh| {
                gh.answer(
                    GRAPHQL,
                    nodes(&[suite_node(700, 1, source_file("owner/fork", WORKFLOW_SHA))]),
                )
                .answer("repos/owner/fork", repository(9, "owner/fork"));
            },
        },
        Unproven {
            name: "the run's own file is the consumer's, a caller at the required path",
            set: |gh| {
                gh.answer(
                    GRAPHQL,
                    nodes(&[suite_node(700, 1, source_file(REPO, HEAD))]),
                )
                .answer(&format!("repos/{REPO}"), repository(REPO_ID, REPO));
            },
        },
        Unproven {
            name: "the viewer cannot read the source repository",
            set: |gh| {
                let mut file = source_file(SOURCE_REPO, WORKFLOW_SHA);
                file["viewerCanReadRepository"] = json!(false);
                gh.answer(GRAPHQL, nodes(&[suite_node(700, 1, file)]));
            },
        },
        Unproven {
            name: "the node proves another attempt",
            set: |gh| {
                gh.answer(
                    GRAPHQL,
                    nodes(&[suite_node(700, 2, source_file(SOURCE_REPO, WORKFLOW_SHA))]),
                );
            },
        },
        Unproven {
            name: "the node's file is null",
            set: |gh| {
                gh.answer(GRAPHQL, nodes(&[suite_node(700, 1, Value::Null)]));
            },
        },
        Unproven {
            // GitHub cannot resolve the suite node and says so with a field
            // error at its path, a reply gh prints with a nonzero exit: the
            // node is null and the candidate unproven, so an unreadable
            // required set is held pending.
            name: "the proof's suite node is one the viewer cannot resolve, with its field error",
            set: |gh| {
                gh.answer(
                    GRAPHQL,
                    with(nodes(&[]), "errored", json!([suite_node_id(700)])),
                );
            },
        },
        Unproven {
            name: "the run carries no suite node",
            set: |gh| {
                let unnoded = without(
                    required_run(
                        700,
                        1,
                        "2026-01-29T15:09:00Z",
                        "completed",
                        json!("success"),
                    ),
                    "check_suite_node_id",
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![unnoded]));
            },
        },
        Unproven {
            // Without the run's `check_suite_id` its check run's suite is
            // joined through the check-run node; the binding still needs
            // the run's suite and holds.
            name: "the run carries no check suite",
            set: |gh| {
                let unsuited = without(
                    required_run(
                        700,
                        1,
                        "2026-01-29T15:09:00Z",
                        "completed",
                        json!("failure"),
                    ),
                    "check_suite_id",
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![unsuited])).answer(
                    GRAPHQL,
                    nodes(&[
                        suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA)),
                        check_node(9, Some(700), Some((json!(700), "wf-161336"))),
                    ]),
                );
            },
        },
        Unproven {
            // A bound run whose suite lists no check run is `pending`.
            name: "the bound run's suite lists no check run",
            set: |gh| {
                gh.answer(&suite_check_runs(700, 1), check_runs_page(0, vec![]));
            },
        },
        Unproven {
            // A listed job without a page is an `error`.
            name: "the bound run's suite lists a check run without a page",
            set: |gh| {
                gh.answer(
                    &suite_check_runs(700, 1),
                    check_runs_page(
                        1,
                        vec![with(
                            check_run_in(
                                Some(700),
                                9,
                                json!("request"),
                                "completed",
                                json!("success"),
                            ),
                            "html_url",
                            Value::Null,
                        )],
                    ),
                );
            },
        },
        Unproven {
            name: "the run's own file is another path",
            set: |gh| {
                let other = with(
                    required_run(
                        700,
                        1,
                        "2026-01-29T15:09:00Z",
                        "completed",
                        json!("success"),
                    ),
                    "path",
                    json!(".github/workflows/caller.yml"),
                );
                gh.answer(&runs(HEAD, 1), runs_page(vec![other]));
            },
        },
    ];
    for r in rows {
        let mut gh = bound_world();
        (r.set)(&mut gh);
        let result = ok_result(&gh.verify(true));
        assert_eq!(result["status"], "pending", "{}: {result}", r.name);
        assert_eq!(key(&result), "checks-pending", "{}: {result}", r.name);
        assert_eq!(
            checks(&result),
            vec![row(WORKFLOW_PATH, "required", "expected", "pending")],
            "{}: {result}",
            r.name
        );
        assert!(gh.state().get("verification").is_none(), "{}", r.name);
        assert_pinned(&gh.log(), HEAD);
    }

    // No sha, absent or empty: refused before any binding, with no ref
    // resolved and no proof read.
    for sha in [None, Some("")] {
        let mut gh = bound_world();
        gh.answer(&rules(1), json!([workflows_rule(sha)]));
        let result = ok_result(&gh.verify(true));
        assert_eq!(result["status"], "unreadable", "{result}");
        assert_eq!(
            result["reason"],
            format!("workflow-source-unbound path={WORKFLOW_PATH}")
        );
        assert!(gh.state().get("verification").is_none());
        let log = gh.log();
        assert_pinned(&log, HEAD);
        assert!(
            log.iter()
                .all(|l| !l.contains(SOURCE_REPO) && !l.starts_with("api graphql ")),
            "{log:?}"
        );
    }
}

/// The definitions are walked in sorted order and the first that is not
/// ready ends the read: an earlier
/// unresolved definition holds the requirement expected though a later one
/// failed, and an earlier failed definition fails though a later one is
/// bound; a failed commit status whose target is the bound job's URL is a
/// required member by link.
#[test]
fn the_definition_walk_ends_at_the_first_unready_and_a_status_joins_by_its_link() {
    let unresolved_first = {
        let mut rule = workflows_rule(Some(WORKFLOW_SHA));
        rule["parameters"]["workflows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path": ".github/workflows/a.yml", "repository_id": SOURCE_REPO_ID, "sha": WORKFLOW_SHA, "ref": "refs/heads/main"}));
        rule
    };
    let mut gh = bound_world();
    gh.answer(
        &runs(HEAD, 1),
        runs_page(vec![required_run(
            700,
            1,
            "2026-01-29T15:09:00Z",
            "completed",
            json!("failure"),
        )]),
    )
    .answer(&rules(1), json!([unresolved_first]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(key(&result), "checks-pending");
    assert_eq!(
        checks(&result),
        vec![row(
            ".github/workflows/a.yml",
            "required",
            "expected",
            "pending"
        )]
    );
    assert!(gh.state().get("verification").is_none());

    let failed_first = {
        let mut rule = workflows_rule(Some(WORKFLOW_SHA));
        rule["parameters"]["workflows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path": ".github/workflows/z.yml", "repository_id": SOURCE_REPO_ID, "sha": WORKFLOW_SHA, "ref": "refs/heads/main"}));
        rule
    };
    let mut gh = bound_world();
    gh.answer(
        &runs(HEAD, 1),
        runs_page(vec![required_run(
            700,
            1,
            "2026-01-29T15:09:00Z",
            "completed",
            json!("failure"),
        )]),
    )
    .answer(&rules(1), json!([failed_first]));
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "fail");
    assert_eq!(
        checks(&result),
        vec![row(WORKFLOW_PATH, "workflow-run", "failure", "fail")]
    );

    let mut gh = bound_world();
    gh.answer(
        &statuses(HEAD, 1),
        statuses_page(vec![with(
            status("gate", "failure"),
            "target_url",
            json!(format!("https://github.com/{REPO}/actions/runs/700/job/9")),
        )]),
    );
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "fail");
    assert_eq!(
        checks(&result),
        vec![
            row("request", "check-run", "success", "pass"),
            row("gate", "commit-status", "failure", "fail"),
        ]
    );
}

/// Every documented rule type decodes, and the four that gate on
/// scanning results add nothing to the required set.
#[test]
fn documented_rule_kinds_outside_the_rollup_change_no_required_set() {
    for kind in [
        "code_scanning",
        "code_quality",
        "code_coverage",
        "license_compliance_scanning",
    ] {
        let mut gh = Github::green();
        gh.answer(
            &rules(1),
            json!([
                {"type": kind, "parameters": {"severity_threshold": "high"}},
                status_checks_rule(&["build"]),
            ]),
        );
        let result = ok_result(&gh.verify(true));
        assert_eq!(result["status"], "complete", "{kind}: {result}");
        assert_eq!(result["verdict"], "pass", "{kind}");
        assert_eq!(
            checks(&result),
            vec![row("build", "check-run", "success", "pass")],
            "{kind}"
        );
    }
}

/// The selection fields documented optional keep their reading for
/// omission (`run_attempt // 1`, `run_started_at //
/// updated_at`); only a present null refuses (the malformed table). The
/// bound run's own check runs carry the members, so each run here owns
/// one, and each run's suite node proves the required file at the rule's
/// sha for the attempt the run reads as.
#[test]
fn omitted_selection_fields_read_as_their_documented_defaults() {
    // Run 700's job started after run 701's, so gh's rule keeps whichever
    // run is current here by start, not by the tie order.
    let own = |id: u64, conclusion: &str| {
        with(
            check_run_in(
                Some(id),
                id + 1,
                json!("request"),
                "completed",
                json!(conclusion),
            ),
            "started_at",
            json!(if id == 700 {
                "2026-01-29T16:01:00Z"
            } else {
                STARTED
            }),
        )
    };
    // Each run's suite listing is its one job, read for every candidate.
    let suites = |gh: &mut Github| {
        gh.answer(
            &suite_check_runs(700, 1),
            check_runs_page(1, vec![own(700, "success")]),
        )
        .answer(
            &suite_check_runs(701, 1),
            check_runs_page(1, vec![own(701, "failure")]),
        );
    };
    let proofs = |older_attempt: u64| {
        nodes(&[
            suite_node(700, older_attempt, source_file(SOURCE_REPO, WORKFLOW_SHA)),
            suite_node(701, 1, source_file(SOURCE_REPO, WORKFLOW_SHA)),
        ])
    };
    // Without run_attempt the older run is not a re-run and cannot replace
    // the newer id through a later start.
    let older = without(
        required_run(
            700,
            2,
            "2026-01-29T16:00:00Z",
            "completed",
            json!("success"),
        ),
        "run_attempt",
    );
    let newer = required_run(
        701,
        1,
        "2026-01-29T15:30:00Z",
        "completed",
        json!("failure"),
    );
    let mut gh = bound_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(2, vec![own(700, "success"), own(701, "failure")]),
    )
    .answer(&check_suites(HEAD, 1), check_suites_page(2, vec![700, 701]))
    .answer(&runs(HEAD, 1), runs_page(vec![older, newer]))
    .answer(GRAPHQL, proofs(1));
    suites(&mut gh);
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["verdict"], "fail", "{result}");
    assert_eq!(
        checks(&result),
        vec![row(WORKFLOW_PATH, "workflow-run", "failure", "fail")]
    );

    // Without run_started_at the start is updated_at, so a re-run whose
    // updated_at is later than the newer run's still replaces it.
    let older = without(
        with(
            required_run(
                700,
                2,
                "2026-01-29T15:00:00Z",
                "completed",
                json!("success"),
            ),
            "updated_at",
            json!("2026-01-29T16:00:00Z"),
        ),
        "run_started_at",
    );
    let newer = required_run(
        701,
        1,
        "2026-01-29T15:30:00Z",
        "completed",
        json!("failure"),
    );
    let mut gh = bound_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(2, vec![own(700, "success"), own(701, "failure")]),
    )
    .answer(&check_suites(HEAD, 1), check_suites_page(2, vec![700, 701]))
    .answer(&runs(HEAD, 1), runs_page(vec![older, newer]))
    .answer(GRAPHQL, proofs(2));
    suites(&mut gh);
    let result = ok_result(&gh.verify(true));
    assert_eq!(result["verdict"], "pass", "{result}");
    assert_eq!(
        checks(&result),
        vec![row("request", "check-run", "success", "pass")]
    );
}

/// The target's kind is checked before any read, so a
/// verification aimed at the fleet refuses `op-kind` without reaching
/// GitHub.
#[test]
fn a_fleet_target_refuses_op_kind_before_any_read() {
    let gh = Github::green();
    let out = gh.verify_target(&["--fleet"], HEAD, true);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(reply(&out)["refusal"]["key"], "op-kind");
    assert!(gh.log().is_empty(), "{:?}", gh.log());
    assert!(gh.state().get("verification").is_none());
}

/// A request outside the pinned forms refuses on the keyed line before any
/// read.
#[test]
fn an_invalid_request_refuses_before_any_read() {
    let gh = Github::green();
    let out = gh.verify_head("737BCE791577E140436490E0FED5751BB5144A61", true);
    assert_eq!(out.status.code(), Some(1));
    let line = String::from_utf8_lossy(&out.stderr)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(line, "orch-runtime: verify-request-invalid field=head");
    assert_eq!(reply(&out)["refusal"]["key"], "verify-request-invalid");
    assert!(gh.log().is_empty(), "{:?}", gh.log());
    assert!(gh.state().get("verification").is_none());
}

/// `apply` is the transition path; the verifications' reads come before
/// their transition, so the library refuses both requests there.
#[test]
fn apply_refuses_the_verifications_as_transitions() {
    let gh = Github::empty();
    let env = Env {
        now_secs: 1_769_700_000,
        now_nanos: 1_769_700_000_123_456_789,
        nonce: 4242,
        owner: None,
    };
    let requests = [
        (
            "verify-head",
            Request::VerifyHead(VerifyHead {
                repo: REPO.into(),
                base: BASE.into(),
                head: HEAD.into(),
                required_only: true,
            }),
        ),
        (
            "verify-pr",
            Request::VerifyPr(VerifyPr {
                repo: REPO.into(),
                pr: PR,
                required_only: true,
            }),
        ),
    ];
    for (name, request) in requests {
        match apply(&gh.item(), &request, &env, Locking::FLOCK) {
            Err(Error::OpNotTransition { op }) => assert_eq!(op, name),
            other => panic!("{name}: {other:?}"),
        }
    }
    assert!(Path::new(&gh.item()).exists());
}

// --- verify-pr ------------------------------------------------------------------

/// The pull request every `verify-pr` row names.
const PR: u64 = 7;

#[test]
fn required_only_pull_request_follows_the_shared_merge_cases() {
    let shell_fixture = include_str!("../../../github/tests/lib/pr-merge-world.sh");
    let (_, body) = shell_fixture
        .split_once("<<'REQUIRED_MERGE_CASES'\n")
        .unwrap();
    let (table, _) = body.split_once("\nREQUIRED_MERGE_CASES\n").unwrap();
    let cases: Vec<Value> = serde_json::from_str(table).unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let label = case["name"].as_str().unwrap();
        let mut gh = Github::bare();
        let mut jobs = Vec::new();
        let mut executions = Vec::new();
        for (index, check) in case["checks"].as_array().unwrap().iter().enumerate() {
            let id = 700 + index as u64;
            let (state, conclusion) = match check[1].as_str().unwrap() {
                "in_progress" => ("in_progress", Value::Null),
                "failure" => ("completed", json!("failure")),
                other => panic!("{label}: unhandled check state {other}"),
            };
            jobs.push(check_run_in(
                Some(id),
                id,
                check[0].clone(),
                state,
                conclusion.clone(),
            ));
            executions.push(with(
                run(id, HEAD, state, conclusion),
                "event",
                json!("pull_request"),
            ));
        }
        if !jobs.is_empty() {
            gh.answer(&workflows(1), workflows_page(1, &["active"]));
        }
        gh.pull(PR, HEAD, BASE, "OPEN")
            .answer(&check_suites(HEAD, 1), check_suites_for(&jobs))
            .answer(&check_runs(HEAD, 1), check_runs_page(jobs.len(), jobs))
            .answer(&runs(HEAD, 1), runs_page(executions));
        match case.get("rules") {
            None => gh.answer(&rules(1), json!([])),
            Some(Value::Null) => gh.fail(&rules(1)),
            Some(value) => gh.answer(&rules(1), value.clone()),
        };
        if let Some(fields) = case["branch"].as_object() {
            let mut answer = fixture("branch.json");
            let answer_fields = answer.as_object_mut().unwrap();
            answer_fields.remove("protection");
            answer_fields.extend(fields.clone());
            gh.answer(&branch(), answer);
        } else {
            gh.fail(&branch());
        }

        let expected = case["expected"].as_str().unwrap();
        let (status, verdict) = match expected {
            "none" | "pass" | "fail" => ("complete", Some(expected)),
            "pending" | "unreadable" => (expected, None),
            other => panic!("{label}: unhandled verdict {other}"),
        };
        let result = ok_result(&gh.verify_pr(PR, true));
        assert_eq!(result["status"], status, "{label}: {result}");
        assert_eq!(result["verdict"].as_str(), verdict, "{label}: {result}");
        assert_eq!(
            gh.state()["verification"]["verdict"].as_str(),
            verdict,
            "{label}"
        );
        if matches!(expected, "none" | "pass") {
            assert!(checks(&result).is_empty(), "{label}: {result}");
        }
    }
}

/// Where the pull request's head moves to between two `verify-pr` calls:
/// read by the second, unlike `MOVED`, which no row reads.
const NEXT: &str = "d049a699ebe08c6b639fdc19855a7152ae768084";

/// `value` with `HEAD` replaced by `head` in every string it holds.
fn rehead(value: Value, head: &str) -> Value {
    match value {
        Value::String(s) => Value::String(s.replace(HEAD, head)),
        Value::Array(a) => Value::Array(a.into_iter().map(|v| rehead(v, head)).collect()),
        Value::Object(o) => {
            Value::Object(o.into_iter().map(|(k, v)| (k, rehead(v, head))).collect())
        }
        other => other,
    }
}

/// The green world's evidence for `head`: the documented replies with the
/// head rewritten, what a verify-pr call reads once the pull request's
/// head is `head`.
fn green_evidence(gh: &mut Github, head: &str) {
    gh.answer(
        &check_runs(head, 1),
        rehead(fixture("check-runs.json"), head),
    )
    .answer(
        &check_suites(head, 1),
        rehead(fixture("check-suites.json"), head),
    )
    .answer(&statuses(head, 1), rehead(fixture("status.json"), head))
    .answer(&runs(head, 1), rehead(fixture("actions-runs.json"), head));
}

/// The head is read from the pull request on every call, so a head that moved
/// between two calls is judged on the newer one and the older verdict is
/// replaced (`item.rs` `record_verification`'s `replaced`).
#[test]
fn a_pull_requests_moved_head_is_judged_on_the_newer_head_and_the_older_verdict_replaced() {
    let mut gh = Github::green();
    gh.pull(PR, HEAD, BASE, "OPEN");
    let first = ok_result(&gh.verify_pr(PR, false));
    assert_eq!(first["status"], "complete", "{first}");
    assert_eq!(first["verdict"], "pass");
    assert_eq!(first["pr"], PR);
    assert_eq!(first["head"], HEAD);
    assert_eq!(first["base"], BASE);
    assert_eq!(first["recorded"]["report"]["replaced"], false);
    let record = gh.state()["verification"].clone();
    assert_eq!(record["head"], HEAD);
    assert_eq!(record["verdict"], "pass");
    assert_eq!(record["source"], "verify-pr");
    let first_log = gh.log();
    assert_pull_then_pinned(&first_log, PR, HEAD);

    // The branch moved: the pull request now answers NEXT, whose evidence
    // is green too, so only the reads tell which head was judged.
    gh.pull(PR, NEXT, BASE, "OPEN");
    green_evidence(&mut gh, NEXT);
    let second = ok_result(&gh.verify_pr(PR, false));
    assert_eq!(second["status"], "complete", "{second}");
    assert_eq!(second["head"], NEXT);
    assert_eq!(second["recorded"]["report"]["replaced"], true);
    let record = gh.state()["verification"].clone();
    assert_eq!(record["head"], NEXT, "{record}");
    assert_eq!(record["source"], "verify-pr");
    let second_log: Vec<String> = gh.log()[first_log.len()..].to_vec();
    assert_pull_then_pinned(&second_log, PR, NEXT);
    assert!(
        second_log.iter().any(|l| l.contains(NEXT)),
        "{second_log:?}"
    );
    assert!(
        !second_log.iter().any(|l| l.contains(HEAD)),
        "{second_log:?}"
    );
}

/// A closed or merged pull request refuses `pr-not-open` after the one `pr
/// view` and before any verdict read, and records nothing, so a merged pull
/// request's head is never verified as if the wait were still open.
#[test]
fn a_closed_or_merged_pull_request_refuses_before_any_verdict_read() {
    for state in ["CLOSED", "MERGED"] {
        let mut gh = Github::green();
        gh.pull(PR, HEAD, BASE, state);
        let out = gh.verify_pr(PR, true);
        assert_eq!(out.status.code(), Some(1), "{state}");
        let line = String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            line,
            format!("orch-runtime: pr-not-open pr={PR} state={state}")
        );
        assert_eq!(reply(&out)["refusal"]["key"], "pr-not-open", "{state}");
        assert_eq!(gh.log(), vec![pr_view(PR)], "{state}");
        assert!(gh.state().get("verification").is_none(), "{state}");
    }
}

/// The pull request read is three-valued: a failed `pr view`, an answer
/// outside gh's shape and a head or base outside the pinned forms are each
/// `unreadable` with the read's cause, after that one read and before any
/// other; nothing is recorded and the call is not a refusal, so the caller
/// repeats it as it repeats `pending`. A request outside the pinned forms,
/// or aimed at the fleet, refuses before any read at all.
#[test]
fn an_unreadable_pull_request_is_a_result_with_its_cause_and_an_invalid_request_refuses_first() {
    let unreadable = [
        ("absent", None, "pull-request-read-failed"),
        (
            "no state",
            Some(json!({"headRefOid": HEAD, "baseRefName": BASE})),
            "pull-request-response-invalid",
        ),
        (
            "undocumented state",
            Some(json!({"headRefOid": HEAD, "baseRefName": BASE, "state": "DRAFT"})),
            "pull-request-response-invalid",
        ),
        (
            "short head",
            Some(json!({"headRefOid": "737bce7", "baseRefName": BASE, "state": "OPEN"})),
            "pull-request-response-invalid",
        ),
        (
            "blank base",
            Some(json!({"headRefOid": HEAD, "baseRefName": "", "state": "OPEN"})),
            "pull-request-response-invalid",
        ),
    ];
    for (name, body, cause) in unreadable {
        let mut gh = Github::green();
        if let Some(body) = body {
            gh.answer(&format!("pr view {PR}"), body);
        }
        let result = ok_result(&gh.verify_pr(PR, true));
        assert_eq!(result["status"], "unreadable", "{name}: {result}");
        assert_eq!(result["reason"], cause, "{name}: {result}");
        assert!(result.get("head").is_none(), "{name}: {result}");
        assert!(result.get("verdict").is_none(), "{name}: {result}");
        assert_eq!(
            result["detail"].is_string(),
            cause == "pull-request-read-failed",
            "{name}: {result}"
        );
        assert_eq!(gh.log(), vec![pr_view(PR)], "{name}");
        assert!(gh.state().get("verification").is_none(), "{name}");
    }

    let gh = Github::green();
    let refused = [
        (
            "pr",
            gh.op(
                &["--item", "KEN-4687"],
                json!({"op": "verify-pr", "repo": REPO, "pr": 0, "required_only": true}),
            ),
        ),
        (
            "repo",
            gh.op(
                &["--item", "KEN-4687"],
                json!({"op": "verify-pr", "repo": "owner", "pr": PR, "required_only": true}),
            ),
        ),
    ];
    for (field, out) in refused {
        assert_eq!(out.status.code(), Some(1), "{field}");
        assert_eq!(
            reply(&out)["refusal"]["key"],
            "verify-request-invalid",
            "{field}"
        );
        let line = String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            line,
            format!("orch-runtime: verify-request-invalid field={field}")
        );
    }
    let out = gh.verify_pr_target(&["--fleet"], PR, true);
    assert_eq!(reply(&out)["refusal"]["key"], "op-kind");
    assert!(gh.log().is_empty(), "{:?}", gh.log());
    assert!(gh.state().get("verification").is_none());
}

/// One row of the pull request's required set beside a `workflow_dispatch`
/// run of the same workflow on its head: the caller, the conclusions of
/// the pull request's `CI` job and of the later dispatch run's, and the
/// answer.
struct DispatchRow {
    name: &'static str,
    pull_request: bool,
    pr_ci: &'static str,
    dispatch_ci: &'static str,
    verdict: &'static str,
    checks: Vec<Reported>,
    non_required: Vec<Reported>,
}

/// GitHub evaluates a workflow job's check for a pull request's required
/// status checks only when its run's event is `push`, `pull_request`,
/// `pull_request_review`, `pull_request_target`, `deployment`,
/// `deployment_status` or, for the merge queue, `merge_group`
/// (docs.github.com, troubleshooting-required-status-checks, "Checks from
/// some workflow jobs are not evaluated"). So under `verify-pr` a later
/// `workflow_dispatch` run's `CI` neither fails nor passes the required
/// `CI`, nor supersedes the pull request's own failure; it is reported as
/// a non-required line, and a dispatch-only job (`miri`) is not reported.
/// The rule covers workflow job checks alone, so a required commit status
/// (`lint`) and a check whose suite has no run (`app`) count under it.
/// Each run concludes as its jobs did.
/// `verify-head` judges a head that may have no pull request, so it keeps
/// judging the newer run.
#[test]
fn the_pull_requests_required_set_counts_only_the_runs_github_evaluates_for_it() {
    let rows = [
        DispatchRow {
            name: "a failed dispatch run beside the pull request's passing CI passes",
            pull_request: true,
            pr_ci: "success",
            dispatch_ci: "failure",
            verdict: "pass",
            checks: vec![
                row("CI", "check-run", "success", "pass"),
                row("app", "check-run", "success", "pass"),
                row("lint", "commit-status", "success", "pass"),
            ],
            non_required: vec![row("CI", "check-run", "failure", "fail")],
        },
        DispatchRow {
            name: "a passing dispatch run does not supersede the pull request's failed CI",
            pull_request: true,
            pr_ci: "failure",
            dispatch_ci: "success",
            verdict: "fail",
            checks: vec![
                row("CI", "check-run", "failure", "fail"),
                row("app", "check-run", "success", "pass"),
                row("lint", "commit-status", "success", "pass"),
            ],
            non_required: vec![row("CI", "check-run", "success", "pass")],
        },
        DispatchRow {
            name: "verify-head judges the newer dispatch run",
            pull_request: false,
            pr_ci: "success",
            dispatch_ci: "failure",
            verdict: "fail",
            checks: vec![
                row("CI", "check-run", "failure", "fail"),
                row("app", "check-run", "success", "pass"),
                row("lint", "commit-status", "success", "pass"),
            ],
            non_required: vec![],
        },
    ];
    for r in rows {
        let dispatched = "2026-01-29T15:21:00Z";
        let jobs = vec![
            check_run_in(Some(700), 9, json!("CI"), "completed", json!(r.pr_ci)),
            with(
                check_run_in(
                    Some(701),
                    10,
                    json!("CI"),
                    "completed",
                    json!(r.dispatch_ci),
                ),
                "started_at",
                json!(dispatched),
            ),
            with(
                check_run_in(
                    Some(701),
                    11,
                    json!("miri"),
                    "completed",
                    json!(r.dispatch_ci),
                ),
                "started_at",
                json!(dispatched),
            ),
            check_run_in(None, 12, json!("app"), "completed", json!("success")),
        ];
        let executions = vec![
            with(
                execution(
                    700,
                    1,
                    "2026-01-29T15:09:00Z",
                    HEAD,
                    "completed",
                    json!(r.pr_ci),
                ),
                "event",
                json!("pull_request"),
            ),
            with(
                execution(
                    701,
                    1,
                    "2026-01-29T15:20:00Z",
                    HEAD,
                    "completed",
                    json!(r.dispatch_ci),
                ),
                "event",
                json!("workflow_dispatch"),
            ),
        ];
        let mut gh = Github::green();
        gh.pull(PR, HEAD, BASE, "OPEN")
            .answer(&check_suites(HEAD, 1), check_suites_for(&jobs))
            .answer(GRAPHQL, nodes(&external_nodes(&jobs, &executions)))
            .answer(&check_runs(HEAD, 1), check_runs_page(4, jobs))
            .answer(
                &statuses(HEAD, 1),
                statuses_page(vec![status("lint", "success")]),
            )
            .answer(&runs(HEAD, 1), runs_page(executions))
            .answer(
                &rules(1),
                json!([status_checks_rule(&["CI", "lint", "app"])]),
            );
        let result = if r.pull_request {
            ok_result(&gh.verify_pr(PR, true))
        } else {
            ok_result(&gh.verify(true))
        };
        assert_eq!(result["status"], "complete", "{}: {result}", r.name);
        assert_eq!(result["verdict"], r.verdict, "{}: {result}", r.name);
        assert_eq!(checks(&result), r.checks, "{}: {result}", r.name);
        assert_eq!(
            non_required(&result),
            r.non_required,
            "{}: {result}",
            r.name
        );
        assert_eq!(
            gh.state()["verification"]["verdict"],
            r.verdict,
            "{}",
            r.name
        );
        if r.pull_request {
            assert_pull_then_pinned(&gh.log(), PR, HEAD);
        } else {
            assert_pinned(&gh.log(), HEAD);
        }
    }
}

/// A required run-level aggregate keeps every run of its publisher's
/// workflow, so under `verify-pr` its failure on an older run is held
/// `expected` behind a newer green run of the workflow while that run
/// publishes its own, whatever the newer run's event. A commit status is
/// held only while that run is in flight: once it has concluded without
/// publishing the status, the failure is GitHub's latest status for the
/// context and fails. A check aggregate (a check of no Actions suite
/// linking the run) stays held, since a newer green run replaces a failed
/// check. The recorded `newer-sibling-active` witness's `CI Required`
/// targets its run and is published by `pull_request_review_comment` runs.
/// The newer run's `build` counts for no required context and is reported
/// as a non-required line.
#[test]
fn a_required_aggregate_is_held_behind_a_newer_green_run_of_any_event_while_it_can_publish() {
    // (newer run in flight, the aggregate is a check, answer)
    let cases: [(bool, bool, &str); 3] = [
        (true, false, "held"),
        (false, false, "fail"),
        (false, true, "held"),
    ];
    for event in ["pull_request_review_comment", "workflow_dispatch"] {
        for (in_flight, as_check, answer) in cases {
            let name = format!("{event}, in flight {in_flight}, check {as_check}");
            let mut jobs = vec![
                check_run_in(Some(700), 9, json!("build"), "completed", json!("success")),
                with(
                    check_run_in(Some(701), 10, json!("build"), "completed", json!("success")),
                    "started_at",
                    json!("2026-01-29T15:21:00Z"),
                ),
            ];
            let (run_status, conclusion) = if in_flight {
                ("in_progress", Value::Null)
            } else {
                ("completed", json!("success"))
            };
            let executions = vec![
                with(
                    run(700, HEAD, "completed", json!("failure")),
                    "event",
                    json!("pull_request"),
                ),
                with(
                    execution(701, 1, "2026-01-29T15:20:00Z", HEAD, run_status, conclusion),
                    "event",
                    json!(event),
                ),
            ];
            let run_700 = json!(format!("https://github.com/{REPO}/actions/runs/700"));
            let (statuses_listed, source) = if as_check {
                jobs.push(with(
                    check_run_in(
                        None,
                        11,
                        json!("CI Required"),
                        "completed",
                        json!("failure"),
                    ),
                    "details_url",
                    run_700,
                ));
                (vec![], "check-run")
            } else {
                (
                    vec![with(
                        status("CI Required", "failure"),
                        "target_url",
                        run_700,
                    )],
                    "commit-status",
                )
            };
            let mut gh = Github::green();
            gh.pull(PR, HEAD, BASE, "OPEN")
                .answer(&check_suites(HEAD, 1), check_suites_for(&jobs))
                .answer(GRAPHQL, nodes(&external_nodes(&jobs, &executions)))
                .answer(&check_runs(HEAD, 1), check_runs_page(jobs.len(), jobs))
                .answer(&statuses(HEAD, 1), statuses_page(statuses_listed))
                .answer(&runs(HEAD, 1), runs_page(executions))
                .answer(
                    &rules(1),
                    json!([status_checks_rule(&["CI Required", "build"])]),
                );
            let result = ok_result(&gh.verify_pr(PR, true));
            let build = row("build", "check-run", "success", "pass");
            if answer == "held" {
                assert_eq!(result["status"], "pending", "{name}: {result}");
                assert_eq!(key(&result), "checks-pending", "{name}: {result}");
                assert_eq!(
                    checks(&result),
                    vec![
                        row("CI Required", source, "expected", "pending"),
                        build.clone()
                    ],
                    "{name}: {result}"
                );
                assert!(gh.state().get("verification").is_none(), "{name}");
            } else {
                assert_eq!(result["status"], "complete", "{name}: {result}");
                assert_eq!(result["verdict"], "fail", "{name}: {result}");
                assert_eq!(
                    checks(&result),
                    vec![row("CI Required", source, "failure", "fail"), build.clone()],
                    "{name}: {result}"
                );
                assert_eq!(gh.state()["verification"]["verdict"], "fail", "{name}");
            }
            assert_eq!(non_required(&result), vec![build], "{name}: {result}");
            assert_pull_then_pinned(&gh.log(), PR, HEAD);
        }
    }
}

/// GitHub's event rule covers workflow job checks alone, so a required
/// commit status's failure under `verify-pr` is held while any run of its
/// publisher's workflow is in flight, whatever that run's event. The
/// recorded `newer-sibling-active` witness: a cancelled
/// `pull_request_review` run failed `CI Required`, and the
/// `pull_request_review_comment` run that publishes it again is in
/// progress.
#[test]
fn a_required_status_is_held_while_a_run_of_its_publisher_is_active() {
    let mut gh = Github::recorded("newer-sibling-active");
    gh.pull(PR, HEAD, BASE, "OPEN")
        .answer(&rules(1), json!([status_checks_rule(&["CI Required"])]));
    let result = ok_result(&gh.verify_pr(PR, true));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(key(&result), "failed-run-active", "{result}");
    assert_eq!(
        checks(&result),
        vec![row("CI Required", "commit-status", "expected", "pending")],
        "{result}"
    );
    assert_eq!(non_required(&result), vec![], "{result}");
    assert!(gh.state().get("verification").is_none());
    assert_pull_then_pinned(&gh.log(), PR, HEAD);
}

/// One row of a required commit status that a pull-request run of its
/// publisher's workflow failed, beside a later `workflow_dispatch` run:
/// that run's workflow and state, its one job, and the answer.
struct FailedStatusRow {
    name: &'static str,
    /// `lint`'s target: run 800 itself (a run-level aggregate) or the job
    /// of it that published the status.
    run_level: bool,
    later_workflow: u64,
    later_status: &'static str,
    later_conclusion: Value,
    later_job: &'static str,
    later_job_conclusion: Value,
    checks: Vec<Reported>,
    non_required: Vec<Reported>,
}

/// GitHub's combined status carries the latest status per context, so a
/// failed required commit status is replaced only by a newer status for
/// that context, and a run that published none replaces nothing: a later
/// green dispatch of the publisher's workflow whose publishing job was
/// skipped leaves the failure failed. A run in flight of another workflow
/// will publish nothing for the context either, so it holds no settled
/// failure pending. `lint` targets run 800 (`Lint`) or the job of it that
/// published it; `CI` passes on the pull request's run 700. The later run
/// also runs a green `test`, so it is substantive and, in the publisher's
/// workflow, ranks above run 800.
#[test]
fn a_failed_required_status_stands_until_its_context_reports_again() {
    const LINT_WORKFLOW_ID: u64 = REQUIRED_WORKFLOW_ID;
    let rows = [
        FailedStatusRow {
            name: "a green dispatch of the publisher's workflow that skipped the publishing job",
            run_level: false,
            later_workflow: LINT_WORKFLOW_ID,
            later_status: "completed",
            later_conclusion: json!("success"),
            later_job: "publish",
            later_job_conclusion: json!("skipped"),
            checks: vec![
                row("CI", "check-run", "success", "pass"),
                row("lint", "commit-status", "failure", "fail"),
            ],
            non_required: vec![],
        },
        FailedStatusRow {
            name: "the same dispatch beside a run-level aggregate",
            run_level: true,
            later_workflow: LINT_WORKFLOW_ID,
            later_status: "completed",
            later_conclusion: json!("success"),
            later_job: "publish",
            later_job_conclusion: json!("skipped"),
            checks: vec![
                row("CI", "check-run", "success", "pass"),
                row("lint", "commit-status", "failure", "fail"),
            ],
            non_required: vec![],
        },
        FailedStatusRow {
            name: "another workflow's dispatch in flight",
            run_level: false,
            later_workflow: WORKFLOW_ID,
            later_status: "in_progress",
            later_conclusion: Value::Null,
            later_job: "CI",
            later_job_conclusion: Value::Null,
            checks: vec![
                row("CI", "check-run", "success", "pass"),
                row("lint", "commit-status", "failure", "fail"),
            ],
            non_required: vec![row("CI", "check-run", "in_progress", "pending")],
        },
    ];
    for r in rows {
        let later_started = "2026-01-29T15:21:00Z";
        let later_check = with(
            check_run_in(
                Some(801),
                21,
                json!(r.later_job),
                if r.later_job_conclusion.is_null() {
                    "in_progress"
                } else {
                    "completed"
                },
                r.later_job_conclusion.clone(),
            ),
            "started_at",
            json!(later_started),
        );
        let jobs = vec![
            check_run_in(Some(700), 9, json!("CI"), "completed", json!("success")),
            check_run_in(
                Some(800),
                20,
                json!("publish"),
                "completed",
                json!("success"),
            ),
            later_check,
            with(
                check_run_in(Some(801), 22, json!("test"), "completed", json!("success")),
                "started_at",
                json!(later_started),
            ),
        ];
        let in_workflow = |run: Value, workflow: u64, event: &str| {
            with(
                with(run, "workflow_id", json!(workflow)),
                "event",
                json!(event),
            )
        };
        let executions = vec![
            in_workflow(
                run(700, HEAD, "completed", json!("success")),
                WORKFLOW_ID,
                "pull_request",
            ),
            in_workflow(
                run(800, HEAD, "completed", json!("success")),
                LINT_WORKFLOW_ID,
                "pull_request",
            ),
            in_workflow(
                execution(
                    801,
                    1,
                    later_started,
                    HEAD,
                    r.later_status,
                    r.later_conclusion.clone(),
                ),
                r.later_workflow,
                "workflow_dispatch",
            ),
        ];
        let lint = with(
            status("lint", "failure"),
            "target_url",
            json!(if r.run_level {
                format!("https://github.com/{REPO}/actions/runs/800")
            } else {
                format!("https://github.com/{REPO}/actions/runs/800/job/20")
            }),
        );
        let mut gh = Github::green();
        gh.pull(PR, HEAD, BASE, "OPEN")
            .answer(&check_suites(HEAD, 1), check_suites_for(&jobs))
            .answer(GRAPHQL, nodes(&external_nodes(&jobs, &executions)))
            .answer(&check_runs(HEAD, 1), check_runs_page(4, jobs))
            .answer(&statuses(HEAD, 1), statuses_page(vec![lint]))
            .answer(&runs(HEAD, 1), runs_page(executions))
            .answer(&workflows(1), workflows_page(2, &["active", "active"]))
            .answer(&rules(1), json!([status_checks_rule(&["CI", "lint"])]));
        let result = ok_result(&gh.verify_pr(PR, true));
        assert_eq!(result["status"], "complete", "{}: {result}", r.name);
        assert_eq!(result["verdict"], "fail", "{}: {result}", r.name);
        assert_eq!(checks(&result), r.checks, "{}: {result}", r.name);
        assert_eq!(
            non_required(&result),
            r.non_required,
            "{}: {result}",
            r.name
        );
        assert_eq!(gh.state()["verification"]["verdict"], "fail", "{}", r.name);
        assert_pull_then_pinned(&gh.log(), PR, HEAD);
    }
}

/// One row of a `workflows` rule beside a `workflow_dispatch` run of its
/// workflow file: whether the rule's own `pull_request` run is on the head,
/// the dispatch run's one job, the status rule's contexts, and the answer.
struct DispatchedRequiredRow {
    name: &'static str,
    pull_request_run: bool,
    dispatch_job: &'static str,
    contexts: &'static [&'static str],
    key: &'static str,
    checks: Vec<Reported>,
    non_required: Vec<Reported>,
}

/// A ruleset workflow runs on the `pull_request`, `pull_request_target`
/// and `merge_group` events alone ("Ruleset workflows support using the
/// pull_request, pull_request_target and merge_group events", docs.github.com,
/// available-rules-for-rulesets, "Supported event triggers"), so a
/// `workflow_dispatch` run of the rule's file at its pinned source is no
/// run of the rule: it neither binds the definition nor displaces the
/// rule's own `pull_request` run, and its job, a check of a run GitHub does
/// not evaluate for a pull request, satisfies no `required_status_checks`
/// context either. The dispatch run is the later one, so it would be the
/// definition's current execution if it bound.
#[test]
fn a_dispatch_of_a_required_workflow_satisfies_no_rule() {
    let rows = [
        DispatchedRequiredRow {
            name: "beside the rule's own run, a status rule naming the dispatch's job",
            pull_request_run: true,
            dispatch_job: "CI",
            contexts: &["CI"],
            key: "checks-pending",
            checks: vec![
                row("CI", "required", "expected", "pending"),
                row("request", "check-run", "success", "pass"),
            ],
            non_required: vec![row("CI", "check-run", "success", "pass")],
        },
        DispatchedRequiredRow {
            name: "alone, under the workflows rule alone",
            pull_request_run: false,
            dispatch_job: "request",
            contexts: &[],
            key: "checks-pending",
            checks: vec![row(WORKFLOW_PATH, "required", "expected", "pending")],
            non_required: vec![],
        },
    ];
    for r in rows {
        let dispatched = "2026-01-29T15:21:00Z";
        let dispatch_check = with(
            check_run_in(
                Some(701),
                10,
                json!(r.dispatch_job),
                "completed",
                json!("success"),
            ),
            "started_at",
            json!(dispatched),
        );
        let request = check_run_in(
            Some(700),
            9,
            json!("request"),
            "completed",
            json!("success"),
        );
        let event = |run: Value, event: &str| with(run, "event", json!(event));
        let mut jobs = vec![dispatch_check.clone()];
        let mut executions = vec![event(
            required_run(701, 1, dispatched, "completed", json!("success")),
            "workflow_dispatch",
        )];
        let mut suites = vec![suite_node(701, 1, source_file(SOURCE_REPO, WORKFLOW_SHA))];
        if r.pull_request_run {
            jobs.insert(0, request.clone());
            executions.insert(
                0,
                required_run(
                    700,
                    1,
                    "2026-01-29T15:09:00Z",
                    "completed",
                    json!("success"),
                ),
            );
            suites.push(suite_node(700, 1, source_file(SOURCE_REPO, WORKFLOW_SHA)));
        }
        let mut rule_set = vec![workflows_rule(Some(WORKFLOW_SHA))];
        if !r.contexts.is_empty() {
            rule_set.push(status_checks_rule(r.contexts));
        }
        let mut gh = bound_world();
        gh.pull(PR, HEAD, BASE, "OPEN")
            .answer(
                &check_runs(HEAD, 1),
                check_runs_page(jobs.len(), jobs.clone()),
            )
            .answer(&check_suites(HEAD, 1), check_suites_for(&jobs))
            .answer(&suite_check_runs(700, 1), check_runs_page(1, vec![request]))
            .answer(
                &suite_check_runs(701, 1),
                check_runs_page(1, vec![dispatch_check]),
            )
            .answer(&runs(HEAD, 1), runs_page(executions))
            .answer(&rules(1), json!(rule_set))
            .answer(GRAPHQL, nodes(&suites));
        let result = ok_result(&gh.verify_pr(PR, true));
        assert_eq!(result["status"], "pending", "{}: {result}", r.name);
        assert_eq!(key(&result), r.key, "{}: {result}", r.name);
        assert_eq!(checks(&result), r.checks, "{}: {result}", r.name);
        assert_eq!(
            non_required(&result),
            r.non_required,
            "{}: {result}",
            r.name
        );
        assert!(gh.state().get("verification").is_none(), "{}", r.name);
        assert_pull_then_pinned(&gh.log(), PR, HEAD);
    }
}

// --- verify-review: the review gate --------------------------------------------

/// The review gate's reviewer: the GraphQL actor login its `latestReviews`
/// rows carry, and the REST login with its suffix.
const COPILOT: &str = "copilot-pull-request-reviewer";
const COPILOT_REST: &str = "copilot-pull-request-reviewer[bot]";
const COPILOT_ERROR: &str =
    "Copilot encountered an error and was unable to review this pull request.";
/// The POST the gate makes once per head, as the fake logs it.
const REQUEST_LINE: &str = "api repos/owner/repo/pulls/7/requested_reviewers --method POST -f reviewers[]=copilot-pull-request-reviewer[bot]";

fn reviews_path() -> String {
    page(&format!("repos/{REPO}/pulls/{PR}/reviews"), 1)
}

fn timeline_path() -> String {
    page(&format!("repos/{REPO}/issues/{PR}/timeline"), 1)
}

fn pull_path() -> String {
    format!("repos/{REPO}/pulls/{PR}")
}

fn classic_path() -> String {
    format!("repos/{REPO}/branches/{BASE}/protection")
}

const THREADS: &str = "graphql number=7 cursor=";

/// The pull request as `pr view` exports it for the gate.
fn review_view(decision: &str, latest: &[(&str, &str)], draft: bool) -> Value {
    let latest: Vec<Value> = latest
        .iter()
        .map(|(login, state)| json!({"author": {"login": login}, "state": state}))
        .collect();
    json!({"headRefOid": HEAD, "baseRefName": BASE, "state": "OPEN", "isDraft": draft, "reviewDecision": decision, "latestReviews": latest, "author": {"login": "app/lane-app"}})
}

fn threads_page(unresolved: usize) -> Value {
    let nodes: Vec<Value> = (0..unresolved)
        .map(|_| json!({"isResolved": false}))
        .collect();
    json!({"data": {"repository": {"pullRequest": {"reviewThreads": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes}}}}})
}

fn rest_pull(draft: bool, branch: &str, login: &str, kind: &str) -> Value {
    json!({"number": PR, "state": "open", "title": "the reviewed change", "body": null, "draft": draft, "merged_at": null, "merge_commit_sha": null, "author_association": "NONE", "head": {"sha": HEAD, "ref": branch, "repo": null}, "base": {"ref": BASE, "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": {"login": login, "type": kind}})
}

/// One review by Copilot on the head.
fn copilot_review(id: u64, state: &str, body: &str, submitted: &str) -> Value {
    json!({"id": id, "user": {"login": COPILOT_REST, "type": "Bot"}, "body": body, "state": state, "commit_id": HEAD, "submitted_at": submitted})
}

/// A Copilot check run on the head in `status`.
fn copilot_check(id: u64, status: &str) -> Value {
    let conclusion = if status == "completed" {
        json!("success")
    } else {
        Value::Null
    };
    check_run_in(None, id, json!(COPILOT), status, conclusion)
}

impl Github {
    /// The gate's world: an open, ready pull request with no review, no
    /// thread, no Copilot work, a base whose rules require one approval,
    /// and a consumer base checkout under `enforce`.
    fn review_world() -> Self {
        let mut gh = Github::empty();
        fs::create_dir_all(gh.base()).unwrap();
        fs::write(
            gh.base().join("kendex.settings.toml"),
            "[env]\nREVIEW_GATE_MODE = \"enforce\"\n",
        )
        .unwrap();
        gh.answer(&format!("pr view {PR}"), review_view("", &[], false))
            .answer(THREADS, threads_page(0))
            .answer(
                &rules(1),
                json!([{"type": "pull_request", "parameters": {"required_approving_review_count": 1}}]),
            )
            .answer(&pull_path(), rest_pull(false, "feat", "lane-app[bot]", "Bot"))
            .answer(&reviews_path(), json!([]))
            .answer(&timeline_path(), json!([]))
            .answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
            .answer(&format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers"), json!({}));
        gh
    }

    fn off_draft() -> Self {
        let mut gh = Self::review_world();
        gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
        gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
            .answer(
                &pull_path(),
                rest_pull(true, "feat", "lane-app[bot]", "Bot"),
            )
            .answer(&format!("pr ready {PR}"), json!({}));
        gh
    }

    fn base(&self) -> PathBuf {
        self.dir.path().join("base")
    }

    fn policy(&self, text: &str) {
        fs::write(self.base().join("kendex.settings.toml"), text).unwrap();
    }

    /// One `verify-review` call with `env` over the isolated environment.
    fn review(&self, mark_ready: bool, env: &[(&str, &str)]) -> Output {
        self.review_in(self.dir.path(), mark_ready, env)
    }

    /// One `verify-review` call run from the checkout `cwd`.
    fn review_in(&self, cwd: &Path, mark_ready: bool, env: &[(&str, &str)]) -> Output {
        let replies = self.dir.path().join("replies.json");
        fs::write(&replies, serde_json::to_vec(&self.replies).unwrap()).unwrap();
        let request = self.dir.path().join("request.json");
        fs::write(
            &request,
            json!({"op": "verify-review", "repo": REPO, "pr": PR, "base_checkout": self.base(), "mark_ready": mark_ready}).to_string(),
        )
        .unwrap();
        let mut command = support::isolated();
        command
            .args(["--state-dir", &self.dir.path().display().to_string()])
            .arg("op")
            .args(["--item", "KEN-4687"])
            .arg("--request")
            .arg(&request)
            .env("PATH", support::tool_path(&[fixtures().as_path()]))
            .env("GH_FAKE_REPLIES", &replies)
            .env("GH_FAKE_LOG", self.dir.path().join("gh.log"))
            .current_dir(cwd);
        for (key, value) in env {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    /// The log lines since `from`.
    fn log_since(&self, from: usize) -> Vec<String> {
        self.log()[from..].to_vec()
    }

    fn requests(&self) -> usize {
        self.log().iter().filter(|l| *l == REQUEST_LINE).count()
    }

    fn review_record(&self) -> Value {
        self.state()["pr_review"].clone()
    }

    fn quick_range(&mut self, login: &str, merge: &str, base: &str, parent: &str) {
        let mut pull = rest_pull(false, "feat", login, "Bot");
        pull["merge_commit_sha"] = json!(merge);
        self.answer(&pull_path(), pull).answer(
            &format!("repos/{REPO}/git/commits/{merge}"),
            json!({"sha": merge, "parents": [{"sha": base}, {"sha": parent}]}),
        );
    }

    fn quick_tools(&self, checkout: &Path, base: &str, quick: bool, class: &str) -> String {
        let scripts = checkout.join(".agents/skills/change-scope/scripts");
        fs::create_dir_all(&scripts).unwrap();
        support::write_executable(
            &scripts.join("change-scope"),
            format!(
                r#"#!/bin/sh
[ "$#" -eq 8 ] &&
  [ "$1 $2 $3 $4 $5 $6 $7" = '--event pull_request --base {base} --head {HEAD} --repo' ] &&
  [ "$0" = './.agents/skills/change-scope/scripts/change-scope' ] &&
  [ "$8" -ef . ] || exit 2
printf '%s\n' 'quick-proof: proved={quick}' '{class}' >&2
"#
            ),
        );
        let bin = self.dir.path().join("tools");
        fs::create_dir_all(&bin).unwrap();
        let git = support::program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(git.status.success(), "{}", support::stderr(&git));
        let git = String::from_utf8(git.stdout).unwrap();
        let git = git.trim();
        support::write_executable(
            &bin.join("git"),
            format!(
                r#"#!/bin/sh
if [ "$1" != rev-list ]; then
  exec '{git}' "$@"
fi
[ "$*" = 'rev-list --no-walk --quiet {base} {HEAD} --' ]
"#
            ),
        );
        support::tool_path(&[bin.as_path(), fixtures().as_path()])
    }

    fn approve_quick_notice(
        &self,
        checkout: &Path,
        path: &str,
        head: &str,
        notice: &str,
    ) -> Output {
        let scripts = checkout.join(".agents/skills/github/scripts");
        fs::create_dir_all(&scripts).unwrap();
        support::write_executable(
            &scripts.join("github.sh"),
            format!("#!/bin/sh\nprintf '%s\\n' 'review-replies: pass head={head}'\n"),
        );
        let approval_bin = self.dir.path().join("approval-bin");
        fs::create_dir_all(&approval_bin).unwrap();
        let fixture = fixtures().join("gh");
        support::write_executable(
            &approval_bin.join("gh"),
            format!(
                r#"#!/bin/sh
case "$*" in
  'api repos/{REPO}/pulls/{PR}'|'api repos/{REPO}/git/commits/'*)
    [ "$GH_TOKEN" = 'approval-fixture-token' ] || exit 4 ;;
esac
case "$*" in
  'api repos/{REPO}/pulls/{PR} --jq .head.sha') printf '%s\n' '{head}' ;;
  'api --method POST repos/{REPO}/pulls/{PR}/reviews --input -')
    printf '%s\n' "$*" >> "$GH_FAKE_LOG"
    cat > /dev/null
    printf '%s\n' '{{"state":"APPROVED","commit_id":"{head}","user":{{"login":"review-app[bot]"}}}}' ;;
  *) exec '{}' "$@" ;;
esac
"#,
                fixture.display()
            ),
        );
        let credentials = self.dir.path().join("approval-credentials");
        fs::create_dir_all(&credentials).unwrap();
        fs::set_permissions(&credentials, fs::Permissions::from_mode(0o700)).unwrap();
        let token = credentials.join("token");
        fs::write(&token, "approval-fixture-token\n").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let replies = self.dir.path().join("replies.json");
        fs::write(&replies, serde_json::to_vec(&self.replies).unwrap()).unwrap();
        let body = self.dir.path().join("approval-body");
        fs::write(&body, "Lane review passed.").unwrap();
        let request = self.dir.path().join("approve-request.json");
        fs::write(
            &request,
            json!({"op": "approve-head", "repo": REPO, "pr": PR, "head": head, "body_file": body,
                "hold_copilot": true, "quick_notice": notice})
            .to_string(),
        )
        .unwrap();
        support::isolated()
            .args([
                "--state-dir",
                &self.dir.path().display().to_string(),
                "op",
                "--item",
                "KEN-4687",
                "--request",
            ])
            .arg(&request)
            .env("PATH", format!("{}:{path}", approval_bin.display()))
            .env("GH_FAKE_REPLIES", &replies)
            .env("GH_FAKE_LOG", self.dir.path().join("gh.log"))
            .env("ORCH_OVERSEER_REVIEW_TOKEN_FILE", token)
            .env("ORCH_OVERSEER_REVIEW_LOGIN", "review-app[bot]")
            .current_dir(checkout)
            .output()
            .unwrap()
    }

    fn head_record(&self) -> Value {
        self.review_record()["heads"][HEAD].clone()
    }

    /// End the fake GitHub timeline's latest request without a submitted review.
    fn remove_copilot_request(&self) {
        let path = self.dir.path().join("replies.acts.json");
        let mut acts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let events = acts["events"][PR.to_string()].as_array_mut().unwrap();
        let created_at = events.last().unwrap()["created_at"].clone();
        events.push(json!({"event": "review_request_removed", "id": events.len(), "created_at": created_at, "requested_reviewer": {"login": COPILOT_REST}}));
        fs::write(path, acts.to_string()).unwrap();
    }

    /// A call to `path` killed by a signal: gh ended with no exit status,
    /// whether or not the call reached GitHub.
    fn killed(&mut self, path: &str) -> &mut Self {
        self.replies
            .insert(path.to_owned(), json!({"signal": "TERM"}));
        self
    }

    /// GitHub's refusal of `path` as gh reports one: the reply's message
    /// on stderr with its status, `gh: <message> (HTTP <status>)`, the body
    /// on stdout, exit 1.
    fn refused(&mut self, path: &str, status: u16, message: &str) -> &mut Self {
        self.replies.insert(
            path.to_owned(),
            json!({"body": {"message": message}, "stderr": format!("gh: {message} (HTTP {status})"), "exit": 1}),
        );
        self
    }

    /// A call to `path` whose transport failed, as gh 2.103.3 reports a
    /// host it cannot reach: nothing on stdout, exit 1; `landed` where
    /// GitHub took the request before its answer was lost.
    fn unreachable(&mut self, path: &str, landed: bool) -> &mut Self {
        self.replies.insert(
            path.to_owned(),
            json!({"text": "", "stderr": "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com", "exit": 1, "landed": landed}),
        );
        self
    }

    /// Rewrite one field of the head's record in the item file.
    fn set_head(&self, field: &str, value: Value) {
        let mut state = self.state();
        state["pr_review"]["heads"][HEAD][field] = value;
        fs::write(self.item(), serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    }
}

/// The ISO stamp `ago` seconds before now, the record's own clock.
fn stamp_ago(ago: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    agent_runtime::clock::iso_utc(now - ago)
}

const BLOCK: &[(&str, &str)] = &[("PR_REVIEW_ON_TIMEOUT", "block")];

/// Run the gate on a head whose period is spent: one call records the
/// head, its stamps are moved past the review budget and Copilot's hold,
/// as time passing moves both, and the second call reads the verdict.
fn review_spent(gh: &Github, env: &[(&str, &str)]) -> Value {
    let first = ok_result(&gh.review(false, env));
    if first["status"] != "pending" {
        return first;
    }
    gh.set_head("at", json!(stamp_ago(901)));
    gh.set_head("period_started", json!(stamp_ago(901)));
    ok_result(&gh.review(false, env))
}

/// The request is the gate's one effect, claimed under the head's key before
/// the POST: a second call on the same head finds the key and asks nothing,
/// Copilot's work already in flight is recorded as existing and asked
/// nothing, and an error answer standing on the head makes the one request
/// its retry, claimed in the same write.
#[test]
fn a_second_run_requests_no_second_review() {
    let gh = Github::review_world();
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["status"], "pending", "{first}");
    assert_eq!(first["mode"], "approval");
    assert_eq!(first["request"]["outcome"], "requested", "{first}");
    assert_eq!(first["request"]["recorded_now"], true);
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert_eq!(gh.head_record()["request"]["outcome"], "requested");
    let second = ok_result(&gh.review(false, &[]));
    assert_eq!(second["status"], "pending", "{second}");
    assert_eq!(second["request"]["outcome"], "requested");
    assert_eq!(second["request"]["recorded_now"], false);
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    // Copilot's work already in flight on the head is the standing request.
    let mut gh = Github::review_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "queued")]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["request"]["outcome"], "existing", "{result}");
    assert_eq!(result["request"]["reason"], "existing-run");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["request"]["recorded_now"], false, "{result}");
    assert_eq!(gh.requests(), 0);

    // An error answer standing on the head: the one request is its retry.
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("", &[(COPILOT, "COMMENTED")], false),
    )
    .answer(
        &reviews_path(),
        json!([copilot_review(
            11,
            "COMMENTED",
            COPILOT_ERROR,
            "2026-01-01T00:00:00Z"
        )]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["request"]["outcome"], "requested");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert_eq!(gh.head_record()["retry"]["review_id"], 11);
    assert_eq!(gh.head_record()["retry"]["outcome"], "requested");
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    // A Copilot review already on the head, one that is no error, is the
    // request answered: nothing is asked again.
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("", &[(COPILOT, "COMMENTED")], false),
    )
    .answer(
        &reviews_path(),
        json!([copilot_review(
            12,
            "COMMENTED",
            "Reviewed.",
            "2026-01-01T00:00:00Z"
        )]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["request"]["outcome"], "existing", "{result}");
    assert_eq!(result["request"]["reason"], "existing-review");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    // A human's review on the head, or Copilot's review of an earlier head,
    // is no Copilot review of this head: the request still goes out.
    for (name, latest, review) in [
        (
            "a human's comment on the head",
            ("colleague", "COMMENTED"),
            json!({"id": 21, "user": {"login": "colleague", "type": "User"}, "body": "Looks fine.", "state": "COMMENTED", "commit_id": HEAD, "submitted_at": "2026-01-01T00:00:00Z"}),
        ),
        (
            "Copilot's review of the previous head",
            (COPILOT, "COMMENTED"),
            with(
                copilot_review(22, "COMMENTED", "Reviewed.", "2026-01-01T00:00:00Z"),
                "commit_id",
                json!(OTHER_SHA),
            ),
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), review_view("", &[latest], false))
            .answer(&reviews_path(), json!([review]));
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["status"], "pending", "{name}: {result}");
        assert_eq!(
            result["request"]["outcome"], "requested",
            "{name}: {result}"
        );
        assert_eq!(gh.requests(), 1, "{name}: {:?}", gh.log());
    }

    // The reviews read failing, or the timeline read failing, is unreadable:
    // no request goes out on identities that could not be read, and nothing
    // is claimed under the head. The reviews case runs with no Copilot
    // check, whose settlement would read the reviews too; in the timeline
    // case Copilot's check in flight ends the work read before its own
    // timeline read, so the reviews' timeline read is the one that meets
    // the failure.
    for (name, failing, reason, checks) in [
        ("the reviews", reviews_path(), "reviews-read-failed", vec![]),
        (
            "the timeline",
            timeline_path(),
            "timeline-read-failed",
            vec![copilot_check(31, "in_progress")],
        ),
    ] {
        let mut gh = Github::review_world();
        let count = checks.len();
        gh.answer(&check_runs(HEAD, 1), check_runs_page(count, checks))
            .fail(&failing);
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["status"], "unreadable", "{name}: {result}");
        assert_eq!(result["reason"], reason, "{name}: {result}");
        assert_eq!(gh.requests(), 0, "{name}: {:?}", gh.log());
        assert!(
            gh.head_record()["request"].is_null(),
            "{name}: {}",
            gh.head_record()
        );
    }
}

/// An approval standing from the commit before a push, with Copilot's
/// review of that commit and no thread open, is no review of the head the
/// push landed: the call requests Copilot on it, and the approval waits on
/// that review, the request standing and then Copilot's check running,
/// until Copilot's review of the head lands, its check still running; one
/// request goes out throughout.
#[test]
fn an_approval_from_before_a_push_draws_copilot_to_the_pushed_head() {
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view(
            "APPROVED",
            &[(COPILOT, "COMMENTED"), ("colleague", "APPROVED")],
            false,
        ),
    )
    .answer(
        &reviews_path(),
        json!([
            with(
                copilot_review(22, "COMMENTED", "Reviewed.", "2026-01-01T00:00:00Z"),
                "commit_id",
                json!(OTHER_SHA)
            ),
            {"id": 24, "user": {"login": "colleague", "type": "User"}, "body": "Approved.", "state": "APPROVED", "commit_id": OTHER_SHA, "submitted_at": "2026-01-01T00:00:00Z"}
        ]),
    );
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["status"], "pending", "{first}");
    assert_eq!(first["copilot"]["state"], "pending", "{first}");
    assert_eq!(first["request"]["outcome"], "requested", "{first}");
    assert_eq!(first["request"]["recorded_now"], true, "{first}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    let standing = ok_result(&gh.review(false, &[]));
    assert_eq!(standing["status"], "pending", "{standing}");
    assert_eq!(standing["copilot"]["state"], "pending", "{standing}");
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let running = ok_result(&gh.review(false, &[]));
    assert_eq!(running["status"], "pending", "{running}");
    assert_eq!(running["copilot"]["run"], 31, "{running}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    // GitHub publishes Copilot's review before its check reads completed: a
    // review of the head submitted at or after the check's start settles
    // the check; an older review, one of another head, a dismissed one or
    // another reviewer's does not.
    let earlier = with(
        copilot_review(22, "COMMENTED", "Reviewed.", "2026-01-01T00:00:00Z"),
        "commit_id",
        json!(OTHER_SHA),
    );
    let human = json!({"id": 24, "user": {"login": "colleague", "type": "User"}, "body": "Approved.", "state": "APPROVED", "commit_id": OTHER_SHA, "submitted_at": "2026-01-01T00:00:00Z"});
    let running_at = "2026-01-29T15:12:00Z";
    let on = |state: &str, commit: &str, submitted: &str| {
        with(
            copilot_review(32, state, "Reviewed.", submitted),
            "commit_id",
            json!(commit),
        )
    };
    for (name, review, settled) in [
        (
            "a review of the head from before the check started",
            on("COMMENTED", HEAD, "2026-01-29T15:09:59Z"),
            false,
        ),
        (
            "a review of another head after the check started",
            on("COMMENTED", OTHER_SHA, running_at),
            false,
        ),
        (
            "a dismissed review of the head",
            on("DISMISSED", HEAD, running_at),
            false,
        ),
        (
            "another reviewer's review of the head",
            json!({"id": 33, "user": {"login": "colleague", "type": "User"}, "body": "Still fine.", "state": "APPROVED", "commit_id": HEAD, "submitted_at": running_at}),
            false,
        ),
        (
            "a review of the head as the check started",
            on("COMMENTED", HEAD, STARTED),
            true,
        ),
        (
            "a review of the head while the check runs",
            on("COMMENTED", HEAD, running_at),
            true,
        ),
    ] {
        gh.answer(
            &reviews_path(),
            json!([earlier.clone(), human.clone(), review]),
        );
        let result = ok_result(&gh.review(false, &[]));
        if settled {
            assert_eq!(result["status"], "complete", "{name}: {result}");
            assert_eq!(result["verdict"], "approved", "{name}: {result}");
            assert_eq!(result["copilot"]["state"], "none", "{name}: {result}");
        } else {
            assert_eq!(result["status"], "pending", "{name}: {result}");
            assert_eq!(result["copilot"]["run"], 31, "{name}: {result}");
        }
        assert_eq!(gh.requests(), 1, "{name}: {:?}", gh.log());
    }
}

/// A head a human's open thread or objection holds, pushed after Copilot
/// reviewed the head before it, is requested beside the `comments` or
/// `changes_requested` verdict: the request goes out on that call, so the
/// human's approval that later clears the thread or the objection waits on
/// Copilot's review of the commit that answered it.
#[test]
fn a_head_a_thread_or_an_objection_holds_is_requested_beside_its_verdict() {
    let earlier = with(
        copilot_review(22, "COMMENTED", "Reviewed.", "2026-01-01T00:00:00Z"),
        "commit_id",
        json!(OTHER_SHA),
    );
    let human = |state: &str| json!({"id": 23, "user": {"login": "colleague", "type": "User"}, "body": "One question.", "state": state, "commit_id": HEAD, "submitted_at": "2026-01-01T00:00:00Z"});
    for (name, decision, state, unresolved, verdict) in [
        ("a human's open thread", "", "COMMENTED", 1, "comments"),
        (
            "a human's objection",
            "CHANGES_REQUESTED",
            "CHANGES_REQUESTED",
            0,
            "changes_requested",
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view(
                decision,
                &[(COPILOT, "COMMENTED"), ("colleague", state)],
                false,
            ),
        )
        .answer(THREADS, threads_page(unresolved))
        .answer(&reviews_path(), json!([earlier.clone(), human(state)]));
        let held = ok_result(&gh.review(false, &[]));
        assert_eq!(held["status"], "complete", "{name}: {held}");
        assert_eq!(held["verdict"], verdict, "{name}: {held}");
        assert_eq!(held["request"]["outcome"], "requested", "{name}: {held}");
        assert_eq!(held["request"]["recorded_now"], true, "{name}: {held}");
        assert_eq!(gh.requests(), 1, "{name}: {:?}", gh.log());
        assert_eq!(
            gh.head_record()["request"]["outcome"],
            "requested",
            "{name}"
        );

        // The human approves and the thread resolves: the approval waits on
        // the Copilot review the first call asked for, and no second request
        // goes out.
        gh.answer(
            &format!("pr view {PR}"),
            review_view(
                "APPROVED",
                &[(COPILOT, "COMMENTED"), ("colleague", "APPROVED")],
                false,
            ),
        )
        .answer(THREADS, threads_page(0))
        .answer(&reviews_path(), json!([earlier.clone(), human("APPROVED")]));
        let approved = ok_result(&gh.review(false, &[]));
        assert_eq!(approved["status"], "pending", "{name}: {approved}");
        assert_eq!(
            approved["copilot"]["state"], "pending",
            "{name}: {approved}"
        );
        assert_eq!(gh.requests(), 1, "{name}: {:?}", gh.log());
    }
}

/// Each verdict word is read from the head's reviews, threads and the
/// period's budget, and recorded under `pr_review.verdict`: the aggregate
/// approval or a latest approval with no objection, an objection, an open
/// thread, a spent period under `block` or with a reviewer engaged, a spent
/// period on a silent reviewer under `proceed`, an off gate, a second Copilot
/// error after the retry, and a Copilot approval GitHub re-pointed to a
/// force-pushed head, which carries no verdict until a review follows the
/// head's arrival.
#[test]
fn each_verdict_word_is_read_from_the_head() {
    struct Row {
        name: &'static str,
        view: Value,
        unresolved: usize,
        env: &'static [(&'static str, &'static str)],
        /// Whether the verdict is read on a spent period.
        spent: bool,
        verdict: &'static str,
    }
    // An approval with no Copilot review of the head waits on the request
    // the call makes (`an_approval_from_before_a_push_draws_copilot_to_the_pushed_head`):
    // the approval rows read their word with Copilot requests off.
    const NO_REQUEST: &[(&str, &str)] = &[("PR_COPILOT_REQUESTS", "off")];
    let rows = [
        Row {
            name: "the aggregate approval",
            view: review_view("APPROVED", &[("colleague", "APPROVED")], false),
            unresolved: 0,
            env: NO_REQUEST,
            spent: false,
            verdict: "approved",
        },
        Row {
            name: "a latest approval with no decision",
            view: review_view("", &[("colleague", "APPROVED")], false),
            unresolved: 0,
            env: NO_REQUEST,
            spent: false,
            verdict: "approved",
        },
        Row {
            name: "an objection beside an approval",
            view: review_view(
                "",
                &[("colleague", "APPROVED"), ("other", "CHANGES_REQUESTED")],
                false,
            ),
            unresolved: 0,
            env: &[],
            spent: false,
            verdict: "changes_requested",
        },
        Row {
            name: "an objection outranks open threads",
            view: review_view(
                "CHANGES_REQUESTED",
                &[("other", "CHANGES_REQUESTED")],
                false,
            ),
            unresolved: 2,
            env: &[],
            spent: false,
            verdict: "changes_requested",
        },
        Row {
            name: "an open thread beside an approval",
            view: review_view("APPROVED", &[("colleague", "APPROVED")], false),
            unresolved: 1,
            env: &[],
            spent: false,
            verdict: "comments",
        },
        Row {
            name: "a required review keeps a latest approval from approving",
            view: review_view("REVIEW_REQUIRED", &[("colleague", "APPROVED")], false),
            unresolved: 0,
            env: BLOCK,
            spent: true,
            verdict: "timeout",
        },
        Row {
            name: "a silent reviewer under block",
            view: review_view("", &[], false),
            unresolved: 0,
            env: BLOCK,
            spent: true,
            verdict: "timeout",
        },
        Row {
            name: "a reviewer who commented is engaged, not silent",
            view: review_view("", &[("colleague", "COMMENTED")], false),
            unresolved: 0,
            env: &[],
            spent: true,
            verdict: "timeout",
        },
        Row {
            name: "the author's own comment is silence",
            view: review_view("", &[("lane-app", "COMMENTED")], false),
            unresolved: 0,
            env: &[],
            spent: true,
            verdict: "proceeded",
        },
        Row {
            name: "a silent reviewer under proceed",
            view: review_view("", &[], false),
            unresolved: 0,
            env: &[],
            spent: true,
            verdict: "proceeded",
        },
    ];
    for row in rows {
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), row.view)
            .answer(THREADS, threads_page(row.unresolved));
        let result = if row.spent {
            review_spent(&gh, row.env)
        } else {
            ok_result(&gh.review(false, row.env))
        };
        assert_eq!(result["status"], "complete", "{}: {result}", row.name);
        assert_eq!(result["verdict"], row.verdict, "{}: {result}", row.name);
        assert_eq!(result["unresolved_count"], row.unresolved, "{}", row.name);
        let record = gh.review_record()["verdict"].clone();
        assert_eq!(record["verdict"], row.verdict, "{}: {record}", row.name);
        assert_eq!(record["head"], HEAD, "{}", row.name);
        assert_eq!(result["recorded"]["replaced"], false, "{}", row.name);
    }

    // An off gate is the verdict before any review read; only Copilot's
    // work on the head is read, for the hold.
    let gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "off");
    assert_eq!(result["mode"], "off");
    assert_eq!(gh.review_record()["mode"], "off");
    assert_eq!(
        gh.log(),
        vec![
            format!(
                "pr view {PR} --repo {REPO} --json headRefOid,baseRefName,state,isDraft,reviewDecision,latestReviews,author"
            ),
            format!("api {}", check_runs(HEAD, 1)),
            format!("api {}", timeline_path()),
        ]
    );

    // A second error after the retry is the fallback cause the overseer
    // approves on; the same error keeps waiting.
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("", &[(COPILOT, "COMMENTED")], false),
    )
    .answer(
        &reviews_path(),
        json!([copilot_review(
            11,
            "COMMENTED",
            COPILOT_ERROR,
            "2026-01-01T00:00:00Z"
        )]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(gh.head_record()["retry"]["review_id"], 11);
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    gh.answer(
        &reviews_path(),
        json!([
            copilot_review(11, "COMMENTED", COPILOT_ERROR, "2026-01-01T00:00:00Z"),
            copilot_review(12, "COMMENTED", COPILOT_ERROR, "2026-01-01T00:01:00Z")
        ]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "copilot-error");
    assert_eq!(result["reason"], "copilot-error cause=error");
    assert_eq!(gh.head_record()["retry"]["outcome"], "fallback");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    // A Copilot approval re-pointed to the pushed head carries no verdict;
    // one submitted after the head arrived does.
    for (name, submitted, verdict) in [
        ("re-pointed", "2026-01-01T00:00:00Z", "timeout"),
        ("after the push", "2026-01-03T00:00:00Z", "approved"),
    ] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[(COPILOT, "APPROVED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(5, "APPROVED", "Looks good.", submitted)]),
        )
        .answer(
            &timeline_path(),
            json!([{"event": "head_ref_force_pushed", "commit_id": HEAD, "created_at": "2026-01-02T00:00:00Z"}]),
        );
        let result = review_spent(&gh, BLOCK);
        assert_eq!(result["verdict"], verdict, "{name}: {result}");
        if verdict == "timeout" {
            assert_eq!(result["review_decision"], "REVIEW_REQUIRED", "{name}");
        }
    }
}

/// The period is judged on the head record's own stamp, the caller's clock
/// against it: a fresh period is `pending`, held on the request's own
/// Copilot work within the hold, a stamp older than the budget and the hold
/// is `timeout`, which ends the period and counts it, and the next call runs
/// a new period.
#[test]
fn the_timeout_is_judged_on_the_recorded_stamp() {
    let gh = Github::review_world();
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["status"], "pending", "{first}");
    assert!(
        first["reason"]
            .as_str()
            .unwrap()
            .starts_with("copilot-pending"),
        "{first}"
    );
    assert_eq!(gh.head_record()["timeouts"], 0);
    let started = gh.head_record()["period_started"]
        .as_str()
        .unwrap()
        .to_owned();
    gh.set_head("at", json!(stamp_ago(901)));
    gh.set_head("period_started", json!(stamp_ago(901)));
    let second = ok_result(&gh.review(false, &[("PR_REVIEW_ON_TIMEOUT", "block")]));
    assert_eq!(second["status"], "complete", "{second}");
    assert_eq!(second["verdict"], "timeout");
    assert_eq!(gh.head_record()["timeouts"], 1);
    assert!(gh.head_record()["period_started"].as_str().unwrap() >= started.as_str());
    let third = ok_result(&gh.review(false, &[("PR_REVIEW_ON_TIMEOUT", "block")]));
    assert_eq!(third["status"], "pending", "{third}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
}

#[test]
fn a_standing_request_with_a_no_files_review_falls_back_when_work_ends() {
    // Requests and resends spend a POST. Copilot work can stand for a
    // request before a POST or when a refused POST reveals a live run.
    let rows = [
        ("requested", json!({"outcome": "requested"})),
        ("resent", json!({"outcome": "requested", "resent": true})),
        (
            "existing run",
            json!({"outcome": "existing", "reason": "existing-run"}),
        ),
        (
            "existing run after a refusal",
            json!({"outcome": "existing", "reason": "existing-run", "exit": 1}),
        ),
    ];
    for (name, standing) in rows {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        // A review submitted before the active check started leaves that
        // check in flight.
        let check = |status| {
            with(
                copilot_check(31, status),
                "started_at",
                json!("2026-01-29T15:11:00Z"),
            )
        };
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![check("in_progress")]),
        );
        lane.review(&gh, &lane.root, &[]);
        gh.set_head("request", standing.clone());

        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                9,
                "COMMENTED",
                "Copilot wasn't able to review any files in this pull request.",
                "2026-01-29T15:10:00Z"
            )]),
        );
        let running = lane.review(&gh, &lane.root, &[]);
        assert_eq!(gh.head_record()["request"], standing, "{name}: {running}");
        assert_eq!(lane.calls(), 0, "{name}: {running}");

        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![check("completed")]),
        );
        let fallback = lane.review(&gh, &lane.root, &[]);
        assert_eq!(fallback["head"], HEAD, "{name}: {fallback}");
        assert_eq!(
            fallback["request"]["outcome"], "fallback",
            "{name}: {fallback}"
        );
        assert_eq!(
            fallback["request"]["cause"], "no-files",
            "{name}: {fallback}"
        );
        assert_eq!(
            fallback["request"]["recorded_now"], true,
            "{name}: {fallback}"
        );
        let owed = lane.head_at_send(0);
        assert_eq!(
            owed["request"],
            json!({"outcome": "fallback", "cause": "no-files"}),
            "{name}"
        );
        assert_eq!(
            owed["notices"],
            json!([{"key": "copilot-fallback", "text": fallback_line("no-files"), "to": "KEN-4687", "owner": "owed"}]),
            "{name}"
        );

        let again = lane.review(&gh, &lane.root, &[]);
        assert_eq!(again["request"]["outcome"], "fallback", "{name}: {again}");
        assert_eq!(again["request"]["cause"], "no-files", "{name}: {again}");
        assert_eq!(again["request"]["recorded_now"], false, "{name}: {again}");
        assert_eq!(lane.calls(), 1, "{name}: {again}");
        assert_eq!(gh.requests(), 0, "{name}: {:?}", gh.log());
    }
}

/// A request whose Copilot work ended with no review of the head, its check
/// cancelled, is no landed request: the next call sends it once more, and
/// the approval standing beside it waits on that review; a resend whose work
/// ends the same way falls back `unconfirmed`, with no third request, and
/// the approval then completes the call. A run that stood for the request
/// and ended so is claimed and sent the same way. The early request is
/// planted as GitHub recorded it, earlier than the call that reads it, as a
/// push-first head's request is.
#[test]
fn a_request_whose_work_ended_with_no_review_is_sent_once_more_then_falls_back() {
    let remove = format!("pr edit {PR} --repo {REPO} --remove-reviewer @copilot");
    let request_calls = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|line| line == REQUEST_LINE || line.starts_with("pr edit "))
            .collect()
    };
    let cancelled = |id: u64, started: &str| {
        with(
            with(
                copilot_check(id, "completed"),
                "conclusion",
                json!("cancelled"),
            ),
            "started_at",
            json!(started),
        )
    };
    for (standing, remove_exit) in [(true, 0), (true, 1), (false, 0)] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[("colleague", "APPROVED")], false),
        );
        let bin = gh.dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let (owner, name) = REPO.split_once('/').unwrap();
        support::write_executable(
            &bin.join("gh"),
            format!(
                r#"#!/bin/sh
case "$*" in
    "api graphql "*reviewRequests*|"api graphql "*reviewThreads*)
        for field in "-f owner={owner}" "-f name={name}" "-F number={PR}"; do
            case " $* " in *" $field "*) ;; *) exit 1 ;; esac
        done ;;
esac
case "$*" in
    "pr edit "*)
        printf '%s\n' "$*" >> "$GH_FAKE_LOG"
        exit {remove_exit} ;;
    "api graphql "*reviewRequests*)
        printf '%s\n' "$*" >> "$GH_FAKE_LOG"
        exec jq -c '."review requests".body' "$GH_FAKE_REPLIES" ;;
esac
exec '{}' "$@"
"#,
                fixtures().join("gh").display()
            ),
        );
        let path = support::tool_path(&[bin.as_path()]);
        let env = [("PATH", path.as_str())];
        let first = ok_result(&gh.review(false, &env));
        assert_eq!(first["status"], "pending", "{first}");
        assert_eq!(first["request"]["outcome"], "requested", "{first}");
        let first_log = gh.log();
        assert!(!first_log.iter().any(|line| line.contains("reviewRequests")));
        assert_eq!(request_calls(first_log.clone()), [REQUEST_LINE]);

        let mut requests = vec![json!({"requestedReviewer": {"__typename": "User"}})];
        if standing {
            requests.push(json!({"requestedReviewer": {"__typename": "Bot", "login": COPILOT}}));
        }
        gh.answer(
            "review requests",
            json!({"data": {"repository": {"pullRequest": {"reviewRequests": {"nodes": requests}}}}}),
        );
        let acts_path = gh.dir.path().join("replies.acts.json");
        let mut acts: Value = serde_json::from_slice(&fs::read(&acts_path).unwrap()).unwrap();
        acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
        fs::write(&acts_path, acts.to_string()).unwrap();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![cancelled(31, "2026-01-29T15:00:30Z")]),
        );
        let resent = ok_result(&gh.review(false, &env));
        let expected = if standing {
            vec![remove.as_str(), REQUEST_LINE]
        } else {
            vec![REQUEST_LINE]
        };
        assert_eq!(request_calls(gh.log_since(first_log.len())), expected);
        assert_eq!(resent["status"], "pending", "{resent}");
        assert_eq!(resent["copilot"]["state"], "pending", "{resent}");
        assert_eq!(resent["request"]["outcome"], "requested", "{resent}");
        assert_eq!(gh.head_record()["request"]["resent"], true);
        let acts: Value = serde_json::from_slice(&fs::read(&acts_path).unwrap()).unwrap();
        let again = acts["events"][PR.to_string()][1]["created_at"]
            .as_str()
            .unwrap();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(
                2,
                vec![cancelled(31, "2026-01-29T15:00:30Z"), cancelled(32, again)],
            ),
        );
        let fell_back = ok_result(&gh.review(false, &env));
        assert_eq!(fell_back["request"]["outcome"], "fallback", "{fell_back}");
        assert_eq!(fell_back["request"]["cause"], "unconfirmed", "{fell_back}");
        assert_eq!(fell_back["request"]["recorded_now"], true, "{fell_back}");
        assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    }

    // Copilot's run in flight stood for the request, and ended cancelled
    // with no review: the next call claims the request and sends it, under
    // the same bound of two requests on the head, the approval standing
    // beside it waiting on that review until the fallback.
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("APPROVED", &[("colleague", "APPROVED")], false),
    )
    .answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let running = ok_result(&gh.review(false, &[]));
    assert_eq!(running["status"], "pending", "{running}");
    assert_eq!(running["request"]["reason"], "existing-run", "{running}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![cancelled(31, "2026-01-29T15:10:00Z")]),
    );
    let claimed = ok_result(&gh.review(false, &[]));
    assert_eq!(claimed["status"], "pending", "{claimed}");
    assert_eq!(claimed["copilot"]["state"], "pending", "{claimed}");
    assert_eq!(claimed["request"]["outcome"], "requested", "{claimed}");
    assert_eq!(claimed["request"]["recorded_now"], true, "{claimed}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert_eq!(gh.head_record()["request"]["outcome"], "requested");
    let acts_path = gh.dir.path().join("replies.acts.json");
    let mut acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
    fs::write(&acts_path, acts.to_string()).unwrap();
    let resent = ok_result(&gh.review(false, &[]));
    assert_eq!(resent["status"], "pending", "{resent}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    assert_eq!(gh.head_record()["request"]["resent"], true);
    let acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    let again = acts["events"][PR.to_string()][1]["created_at"]
        .as_str()
        .unwrap()
        .to_owned();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(
            2,
            vec![cancelled(31, "2026-01-29T15:10:00Z"), cancelled(32, &again)],
        ),
    );
    let fell_back = ok_result(&gh.review(false, &[]));
    assert_eq!(fell_back["request"]["outcome"], "fallback", "{fell_back}");
    assert_eq!(fell_back["request"]["cause"], "unconfirmed", "{fell_back}");
    assert_eq!(fell_back["status"], "complete", "{fell_back}");
    assert_eq!(fell_back["verdict"], "approved", "{fell_back}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());

    // The claim and the resend are requests, so each waits on the head's
    // eligibility as a fresh head's request does. On a head the call keeps
    // as a draft, or one the refresh policy newly names its refresh head, a
    // run that ended is not claimed and a request whose work ended is not
    // sent once more; neither spends the head's request or its resend, and
    // the call where the head is eligible again sends it.
    let ready = review_view("APPROVED", &[("colleague", "APPROVED")], false);
    let as_draft = review_view("APPROVED", &[("colleague", "APPROVED")], true);
    let enforce = "[env]\nREVIEW_GATE_MODE = \"enforce\"\n";
    let refresh = "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_BRANCH = \"feat\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n";
    for case in ["draft", "refresh"] {
        let suppressed = |gh: &mut Github| {
            match case {
                "draft" => {
                    gh.answer(&format!("pr view {PR}"), as_draft.clone())
                        .answer(
                            &pull_path(),
                            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
                        );
                }
                _ => gh.policy(refresh),
            }
            let result = ok_result(&gh.review(false, &[]));
            gh.answer(&format!("pr view {PR}"), ready.clone()).answer(
                &pull_path(),
                rest_pull(false, "feat", "lane-app[bot]", "Bot"),
            );
            gh.policy(enforce);
            result
        };

        // The claim: the run that stood for the request ended.
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), ready.clone()).answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![copilot_check(31, "in_progress")]),
        );
        let running = ok_result(&gh.review(false, &[]));
        assert_eq!(
            running["request"]["reason"], "existing-run",
            "{case}: {running}"
        );
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![cancelled(31, "2026-01-29T15:10:00Z")]),
        );
        let held = suppressed(&mut gh);
        assert_eq!(gh.requests(), 0, "{case}: claimed: {held}");
        assert_eq!(held["request"]["reason"], "existing-run", "{case}: {held}");
        assert_eq!(
            gh.head_record()["request"]["reason"],
            "existing-run",
            "{case}"
        );
        let claimed = ok_result(&gh.review(false, &[]));
        assert_eq!(
            claimed["request"]["outcome"], "requested",
            "{case}: {claimed}"
        );
        assert_eq!(
            claimed["request"]["recorded_now"], true,
            "{case}: {claimed}"
        );
        assert_eq!(gh.requests(), 1, "{case}: {:?}", gh.log());

        // The resend: the request's own work ended.
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), ready.clone());
        let first = ok_result(&gh.review(false, &[]));
        assert_eq!(first["request"]["outcome"], "requested", "{case}: {first}");
        let acts_path = gh.dir.path().join("replies.acts.json");
        let mut acts: Value =
            serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
        acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
        fs::write(&acts_path, acts.to_string()).unwrap();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![cancelled(31, "2026-01-29T15:00:30Z")]),
        );
        let held = suppressed(&mut gh);
        assert_eq!(gh.requests(), 1, "{case}: resent: {held}");
        assert!(
            gh.head_record()["request"].get("resent").is_none(),
            "{case}"
        );
        let resent = ok_result(&gh.review(false, &[]));
        assert_eq!(
            resent["request"]["outcome"], "requested",
            "{case}: {resent}"
        );
        assert_eq!(gh.requests(), 2, "{case}: {:?}", gh.log());
        assert_eq!(gh.head_record()["request"]["resent"], true, "{case}");
    }

    // `PR_COPILOT_REQUESTS=off` is the consumer's choice for the pull
    // request: over an unspent request record, a run that stood for the
    // request or a request sent, the next call under it falls back
    // `cause=off` and owes its notice, which goes into the lane's box once;
    // nothing is sent.
    for route in ["the run that stood for the request", "the request sent"] {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        if route == "the request sent" {
            let first = lane.review(&gh, &lane.root, &[]);
            assert_eq!(first["request"]["outcome"], "requested", "{route}: {first}");
        } else {
            gh.answer(
                &check_runs(HEAD, 1),
                check_runs_page(1, vec![copilot_check(31, "in_progress")]),
            );
            let running = lane.review(&gh, &lane.root, &[]);
            assert_eq!(
                running["request"]["reason"], "existing-run",
                "{route}: {running}"
            );
        }
        let posts = gh.requests();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![cancelled(31, "2026-01-29T15:10:00Z")]),
        );
        let off = lane.review(&gh, &lane.root, REQUESTS_OFF);
        assert_eq!(off["request"]["outcome"], "fallback", "{route}: {off}");
        assert_eq!(off["request"]["cause"], "off", "{route}: {off}");
        assert_eq!(off["request"]["recorded_now"], true, "{route}: {off}");
        let line = fallback_line("off");
        assert_eq!(
            off["notices"],
            json!([{"notice": line, "owner": "sent", "sent_now": true}]),
            "{route}: {off}"
        );
        let again = lane.review(&gh, &lane.root, REQUESTS_OFF);
        assert_eq!(again["request"]["recorded_now"], false, "{route}: {again}");
        assert_eq!(lane.calls(), 1, "{route}: the notice goes once");
        assert_eq!(lane.box_notices(&lane.root).len(), 1, "{route}");
        assert_eq!(gh.requests(), posts, "{route}: {:?}", gh.log());
    }

    // A head that already fell back keeps that fallback under `off`: the
    // setting spends no settled record, and the head owes no second
    // notice.
    let mut gh = Github::review_world();
    let lane = LaneWorld::new(&gh, true);
    let first = lane.review(&gh, &lane.root, &[]);
    assert_eq!(first["request"]["outcome"], "requested", "{first}");
    let acts_path = gh.dir.path().join("replies.acts.json");
    let mut acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
    fs::write(&acts_path, acts.to_string()).unwrap();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![cancelled(31, "2026-01-29T15:00:30Z")]),
    );
    let resent = lane.review(&gh, &lane.root, &[]);
    assert_eq!(resent["request"]["outcome"], "requested", "{resent}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    let acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    let again = acts["events"][PR.to_string()][1]["created_at"]
        .as_str()
        .unwrap()
        .to_owned();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(
            2,
            vec![cancelled(31, "2026-01-29T15:00:30Z"), cancelled(32, &again)],
        ),
    );
    let fell_back = lane.review(&gh, &lane.root, &[]);
    assert_eq!(fell_back["request"]["cause"], "unconfirmed", "{fell_back}");
    let line = fallback_line("unconfirmed");
    assert_eq!(
        fell_back["notices"],
        json!([{"notice": line, "owner": "sent", "sent_now": true}]),
        "{fell_back}"
    );
    let (request, notices) = (
        gh.head_record()["request"].clone(),
        gh.head_record()["notices"].clone(),
    );
    let off = lane.review(&gh, &lane.root, REQUESTS_OFF);
    assert_eq!(off["request"]["outcome"], "fallback", "{off}");
    assert_eq!(off["request"]["cause"], "unconfirmed", "{off}");
    assert_eq!(off["request"]["recorded_now"], false, "{off}");
    assert_eq!(
        off["notices"],
        json!([{"notice": line, "owner": "sent", "sent_now": false}]),
        "{off}"
    );
    assert_eq!(gh.head_record()["request"], request, "the fallback stands");
    assert_eq!(gh.head_record()["notices"], notices, "no second notice");
    assert_eq!(lane.calls(), 1, "the one notice went once");
    assert_eq!(lane.box_notices(&lane.root).len(), 1);
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());

    // Under `off` the head's eligibility is judged in its order: refresh
    // first, so a refresh head keeps its refresh route and owes no notice;
    // then `off`, before a draft the call keeps, so a draft head falls back
    // `off` and owes its notice.
    let off_notice = json!([{"notice": fallback_line("off"), "owner": "sent", "sent_now": true}]);
    for (case, cause, notices) in [
        ("draft", "off", off_notice),
        ("refresh", "refresh", Value::Null),
    ] {
        let mut gh = Github::review_world();
        match case {
            "draft" => {
                gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
                    .answer(
                        &pull_path(),
                        rest_pull(true, "feat", "lane-app[bot]", "Bot"),
                    );
            }
            _ => gh.policy(refresh),
        }
        let lane = LaneWorld::new(&gh, true);
        let off = lane.review(&gh, &lane.root, REQUESTS_OFF);
        assert_eq!(off["request"]["outcome"], "fallback", "{case}: {off}");
        assert_eq!(off["request"]["cause"], cause, "{case}: {off}");
        assert_eq!(off["request"]["recorded_now"], true, "{case}: {off}");
        assert_eq!(off["notices"], notices, "{case}: {off}");
        let sent = usize::from(case == "draft");
        assert_eq!(lane.calls(), sent, "{case}");
        assert_eq!(lane.box_notices(&lane.root).len(), sent, "{case}");
        assert_eq!(gh.requests(), 0, "{case}: {:?}", gh.log());
    }
}

/// A micro-entry or forced merge arms on an unapproved head's period
/// answer, so the gate holds that answer on Copilot's work in flight within
/// the hold, `pending copilot-pending`; past the hold the period answers
/// `review-pending` with `copilot=expired`; past the period, `timeout`. The
/// clock is stepped by the head record's stamps.
#[test]
fn copilot_work_in_flight_holds_an_unapproved_heads_period_answers_within_the_hold() {
    let mut gh = Github::review_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let held = ok_result(&gh.review(false, BLOCK));
    assert_eq!(held["status"], "pending", "{held}");
    assert_eq!(key(&held), "copilot-pending", "{held}");
    assert!(
        held["reason"]
            .as_str()
            .unwrap()
            .starts_with("copilot-pending run=31 remaining="),
        "{held}"
    );
    assert_eq!(held["copilot"]["state"], "pending", "{held}");
    gh.set_head("at", json!(stamp_ago(601)));
    let expired = ok_result(&gh.review(false, BLOCK));
    assert_eq!(expired["status"], "pending", "{expired}");
    assert!(
        expired["reason"]
            .as_str()
            .unwrap()
            .starts_with("review-pending copilot=expired remaining="),
        "{expired}"
    );
    gh.set_head("period_started", json!(stamp_ago(901)));
    let spent = ok_result(&gh.review(false, BLOCK));
    assert_eq!(spent["status"], "complete", "{spent}");
    assert_eq!(spent["verdict"], "timeout", "{spent}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
}

/// The item's lane as its launch leaves it: the main checkout and the
/// item's linked worktree as git makes them, and, where `marked`, the
/// launch record the shipped `lane-marker` writes; and the real mailbox
/// program behind a wrapper that keeps the item's record as each run meets
/// it (`state.N.json`), counts its runs (`calls`), and on a `kill-after`
/// mark ends itself by a signal once the program has answered, on a
/// `kill-self` mark ends itself by a signal before the program starts, on a
/// `kill-caller` mark ends its caller before the program starts, each mark
/// taken by the one run that meets it; under a standing `late` mark the
/// program's clock reads two minutes ahead, past its repeat window.
struct LaneWorld {
    main: PathBuf,
    root: PathBuf,
    dir: PathBuf,
    cli: PathBuf,
}

impl LaneWorld {
    fn new(gh: &Github, marked: bool) -> LaneWorld {
        LaneWorld::laid_out(gh, marked, false)
    }

    /// The same world, its main checkout made with `--separate-git-dir`
    /// where `separate`, so its `.git` is a file naming a git directory
    /// beside it, the common directory every worktree's marker lives under.
    fn laid_out(gh: &Github, marked: bool, separate: bool) -> LaneWorld {
        let base = fs::canonicalize(gh.dir.path()).unwrap();
        let main = base.join("main");
        let root = base.join("lane");
        let dir = base.join("mail-wrapper");
        fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = support::program("git").args(args).output().unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                support::stderr(&out)
            );
        };
        let main_text = main.display().to_string();
        let git_dir = format!("--separate-git-dir={}", base.join("main.git").display());
        if separate {
            git(&["init", "-q", "-b", "main", &git_dir, &main_text]);
        } else {
            git(&["init", "-q", "-b", "main", &main_text]);
        }
        for (key, value) in [("gc.auto", "0"), ("maintenance.auto", "false")] {
            git(&["-C", &main_text, "config", key, value]);
        }
        git(&[
            "-C",
            &main_text,
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ]);
        let root_text = root.display().to_string();
        git(&[
            "-C", &main_text, "worktree", "add", "-q", "-b", "ken-4687", &root_text,
        ]);
        if marked {
            let marker = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts/lane-marker");
            let out = support::program(&marker)
                .args([&root_text, "KEN-4687"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "lane-marker: {}",
                support::stderr(&out)
            );
        }
        let real = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../mailbox/scripts/lane-mail")
            .canonicalize()
            .unwrap();
        let cli = dir.join("lane-mail");
        fs::create_dir_all(dir.join("clock")).unwrap();
        support::write_executable(
            &dir.join("clock/date"),
            "#!/bin/sh\nif [ \"$*\" = '-u +%s' ]; then echo $(( $(\"$REAL_DATE\" -u +%s) + 120 )); else exec \"$REAL_DATE\" \"$@\"; fi\n",
        );
        support::write_executable(
            &cli,
            format!(
                "#!/bin/sh\nd='{dir}'\nn=$(wc -l < \"$d/calls\" 2>/dev/null || echo 0)\ncp '{item}' \"$d/state.$((n + 0)).json\"\necho \"$*\" >> \"$d/calls\"\nif [ -e \"$d/late\" ]; then REAL_DATE=$(command -v date); export REAL_DATE; PATH=\"$d/clock:$PATH\"; export PATH; fi\nif [ -e \"$d/kill-caller\" ]; then rm -f \"$d/kill-caller\"; kill -KILL \"$PPID\"; exit 1; fi\nif [ -e \"$d/kill-self\" ]; then rm -f \"$d/kill-self\"; kill -KILL $$; fi\n'{real}' \"$@\"\nrc=$?\nif [ -e \"$d/kill-after\" ]; then rm -f \"$d/kill-after\"; kill -KILL $$; fi\nexit $rc\n",
                dir = dir.display(),
                item = gh.item().display(),
                real = real.display(),
            ),
        );
        LaneWorld {
            main,
            root,
            dir,
            cli,
        }
    }

    /// One call from `cwd` with the wrapper as the mailbox program.
    fn review(&self, gh: &Github, cwd: &Path, env: &[(&str, &str)]) -> Value {
        let cli = self.cli.display().to_string();
        let mut env = env.to_vec();
        env.push(("LANE_MAIL_CLI", &cli));
        ok_result(&gh.review_in(cwd, false, &env))
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The head's record as the mailbox program's run `n` met it.
    fn head_at_send(&self, n: usize) -> Value {
        let text = fs::read_to_string(self.dir.join(format!("state.{n}.json"))).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["pr_review"]["heads"][HEAD].clone()
    }

    /// The notices the lane's own box holds, the box the watch drains.
    fn box_notices(&self, at: &Path) -> Vec<Value> {
        fs::read_to_string(at.join("tmp/lane-mail/KEN-4687/to-overseer.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e["kind"] == "notice")
            .collect()
    }

    /// The notice's text as the overseer reads it: its first line, then the
    /// lane's status file.
    fn text(&self, first: &str) -> String {
        format!(
            "{first}\n{}",
            self.root.join("tmp/lane-status-KEN-4687.md").display()
        )
    }

    fn mark(&self, name: &str) {
        fs::write(self.dir.join(name), "").unwrap();
    }
}

/// The first line of the fallback notice this head owes, for `cause`.
fn fallback_line(cause: &str) -> String {
    format!("copilot-fallback PR #7 head {HEAD} cause={cause}")
}

#[test]
fn a_refused_post_survives_an_unreadable_work_check() {
    for (off, in_flight, verdict, notices) in [
        (false, false, "approved", 1),
        (true, false, "off", 0),
        (true, true, "", 0),
    ] {
        let mut gh = if off {
            Github::off_draft()
        } else {
            Github::review_world()
        };
        if !off {
            gh.answer(
                &format!("pr view {PR}"),
                review_view(
                    "APPROVED",
                    &[("colleague", "APPROVED"), (COPILOT, "COMMENTED")],
                    false,
                ),
            )
            .answer(
                &reviews_path(),
                json!([copilot_review(
                    11,
                    "COMMENTED",
                    COPILOT_ERROR,
                    "2026-01-01T00:00:00Z"
                )]),
            );
        }
        let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
        gh.refused(&post, 422, "Validation Failed");
        gh.replies.get_mut(&post).unwrap()["landed"] = json!(in_flight);

        let bin = gh.dir.path().join("fail-after-post");
        fs::create_dir_all(&bin).unwrap();
        support::write_executable(
            &bin.join("gh"),
            format!(
                r#"#!/bin/sh
marker="$GH_FAKE_REPLIES.fail-checks"
case "$*" in
  '{REQUEST_LINE}') : > "$marker" ;;
  'api {checks}')
    if [ -f "$marker" ]; then
      rm -- "$marker"
      printf '%s\n' 'gh: Bad Gateway (HTTP 502)' >&2
      exit 1
    fi ;;
esac
exec '{fixture}' "$@"
"#,
                checks = check_runs(HEAD, 1),
                fixture = fixtures().join("gh").display(),
            ),
        );
        let lane = LaneWorld::new(&gh, true);
        let cli = lane.cli.display().to_string();
        let path = support::tool_path(&[&bin, fixtures().as_path()]);
        let env = [("PATH", path.as_str()), ("LANE_MAIL_CLI", cli.as_str())];
        let unreadable = ok_result(&gh.review_in(&lane.root, off, &env));
        assert_eq!(unreadable["status"], "unreadable", "{unreadable}");
        assert_eq!(key(&unreadable), "check-runs-read-failed", "{unreadable}");
        assert_eq!(gh.head_record()["request"]["outcome"], "requested");
        assert_eq!(gh.head_record()["request"]["exit"], 1);
        assert_eq!(lane.calls(), 0);

        let recovered = lane.review(&gh, &lane.root, &[]);
        if in_flight {
            assert_eq!(recovered["status"], "pending", "{recovered}");
            assert_eq!(key(&recovered), "copilot-pending", "{recovered}");
            assert_eq!(
                recovered["request"]["reason"], "existing-run",
                "{recovered}"
            );
        } else {
            assert_eq!(recovered["status"], "complete", "{recovered}");
            assert_eq!(recovered["verdict"], verdict, "{recovered}");
            assert_eq!(recovered["request"]["cause"], "refused", "{recovered}");
            assert_eq!(recovered["request"]["exit"], 1, "{recovered}");
        }
        assert_eq!(lane.box_notices(&lane.root).len(), notices);
        assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    }
}

#[test]
fn a_refused_request_falls_back_only_without_work_in_flight() {
    let rows = [
        (
            true,
            json!({"outcome": "existing", "reason": "existing-run", "exit": 1}),
            json!({"review_id": 11, "outcome": "existing"}),
            "pending",
            0,
        ),
        (
            false,
            json!({"outcome": "fallback", "cause": "refused", "exit": 1}),
            json!({"review_id": 11, "outcome": "fallback", "cause": "refused", "exit": 1}),
            "complete",
            1,
        ),
    ];
    for (in_flight, request, retry, status, notices) in rows {
        let mut gh = Github::review_world();
        let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
        gh.answer(
            &format!("pr view {PR}"),
            review_view(
                "APPROVED",
                &[("colleague", "APPROVED"), (COPILOT, "COMMENTED")],
                false,
            ),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                11,
                "COMMENTED",
                COPILOT_ERROR,
                "2026-01-01T00:00:00Z"
            )]),
        )
        .refused(&post, 422, "Validation Failed");
        // Replay the PR timeline request first visible after the refusal.
        // The fake's `landed` overlay publishes it without changing the 422.
        gh.replies.get_mut(&post).unwrap()["landed"] = json!(in_flight);
        let lane = LaneWorld::new(&gh, true);
        let result = lane.review(&gh, &lane.root, &[]);
        assert_eq!(gh.head_record()["request"], request, "{result}");
        assert_eq!(gh.head_record()["retry"], retry, "{result}");
        assert_eq!(result["status"], status, "{result}");
        assert_eq!(result["request"]["outcome"], request["outcome"], "{result}");
        assert_eq!(result["request"]["recorded_now"], true, "{result}");
        assert_eq!(lane.box_notices(&lane.root).len(), notices, "{result}");
        if in_flight {
            assert_eq!(result["request"]["reason"], "existing-run", "{result}");
            assert_eq!(result["request"]["exit"], Value::Null, "{result}");
            assert_eq!(key(&result), "copilot-pending", "{result}");
            assert_eq!(result["copilot"]["state"], "pending", "{result}");
            assert_eq!(gh.head_record()["notices"], Value::Null, "{result}");
        } else {
            assert_eq!(result["verdict"], "approved", "{result}");
            assert_eq!(gh.head_record()["notices"][0]["key"], "copilot-fallback");
        }
        let repeated = lane.review(&gh, &lane.root, &[]);
        assert_eq!(repeated["request"]["recorded_now"], false, "{repeated}");
        assert_eq!(gh.requests(), 1, "{:?}", gh.log());
        assert_eq!(lane.calls(), notices, "{repeated}");
    }
}

#[test]
fn existing_runs_preserve_the_two_post_budget() {
    let mut gh = Github::review_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "queued")]),
    );
    let before_any_post = ok_result(&gh.review(false, &[]));
    assert_eq!(before_any_post["request"]["reason"], "existing-run");
    assert_eq!(gh.requests(), 0);

    let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
    gh.answer(&check_runs(HEAD, 1), check_runs_page(0, vec![]))
        .refused(&post, 422, "Validation Failed");
    gh.replies.get_mut(&post).unwrap()["landed"] = json!(true);
    for sent in 1..=2 {
        let held = ok_result(&gh.review(false, &[]));
        assert_eq!(held["request"]["reason"], "existing-run", "{held}");
        assert_eq!(key(&held), "copilot-pending", "{held}");
        assert_eq!(gh.requests(), sent, "{:?}", gh.log());

        gh.remove_copilot_request();
    }

    let exhausted = ok_result(&gh.review(false, &[]));
    assert_eq!(exhausted["request"]["outcome"], "fallback", "{exhausted}");
    assert_eq!(exhausted["request"]["cause"], "unconfirmed", "{exhausted}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
}

#[test]
fn a_recovered_retry_uses_the_remaining_post_when_work_ends() {
    for refused_again in [false, true] {
        let mut gh = Github::review_world();
        let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                11,
                "COMMENTED",
                COPILOT_ERROR,
                "2026-01-01T00:00:00Z"
            )]),
        )
        .refused(&post, 422, "Validation Failed");
        gh.replies.get_mut(&post).unwrap()["landed"] = json!(true);

        let lane = LaneWorld::new(&gh, true);
        let first = lane.review(&gh, &lane.root, &[]);
        assert_eq!(first["request"]["reason"], "existing-run", "{first}");
        assert_eq!(gh.head_record()["retry"]["outcome"], "existing");
        gh.remove_copilot_request();

        if !refused_again {
            gh.answer(&post, json!({}));
        }
        let resent = lane.review(&gh, &lane.root, &[]);
        assert_eq!(key(&resent), "copilot-pending", "{resent}");
        assert_eq!(gh.requests(), 2, "{:?}", gh.log());
        assert_eq!(lane.calls(), 0);
        gh.remove_copilot_request();

        let exhausted = lane.review(&gh, &lane.root, &[]);
        assert_eq!(exhausted["request"]["cause"], "unconfirmed", "{exhausted}");
        let retry = gh.head_record()["retry"].clone();
        assert_eq!(retry["review_id"], 11, "{retry}");
        assert_eq!(retry["outcome"], "fallback", "{retry}");
        assert_eq!(retry["cause"], "unconfirmed", "{retry}");
        assert_eq!(gh.requests(), 2, "{:?}", gh.log());
        assert_eq!(lane.calls(), 1);
    }
}

const REQUESTS_OFF: &[(&str, &str)] = &[("PR_COPILOT_REQUESTS", "off")];

#[test]
fn requests_off_recognizes_a_copilot_approval_with_or_without_a_request() {
    let observed = [false, true].map(|requested| {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        if requested {
            let first = lane.review(&gh, &lane.root, &[]);
            assert_eq!(first["request"]["outcome"], "requested", "{first}");
            gh.remove_copilot_request();
        }
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[(COPILOT, "APPROVED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                11,
                "APPROVED",
                "Reviewed.",
                "2026-01-29T15:12:00Z"
            )]),
        );
        let result = lane.review(&gh, &lane.root, REQUESTS_OFF);
        assert_eq!(
            result["verdict"], "approved",
            "requested={requested}: {result}"
        );
        assert_eq!(gh.requests(), usize::from(requested));
        let repeated = lane.review(&gh, &lane.root, REQUESTS_OFF);
        (
            result["request"].clone(),
            gh.head_record()["request"].clone(),
            repeated["request"]["recorded_now"].clone(),
            lane.calls(),
        )
    });
    let request = json!({"outcome": "existing", "reason": "existing-review"});
    let report = with(request.clone(), "recorded_now", json!(true));
    assert_eq!(
        observed,
        [
            (report.clone(), request.clone(), json!(false), 0),
            (report, request, json!(false), 0),
        ]
    );
}

#[test]
fn requests_off_notifies_once_when_copilot_does_not_supply_a_standing_approval() {
    for (state, decision, in_flight) in [
        (None, "", false),
        (None, "", true),
        (Some("COMMENTED"), "", false),
        (Some("APPROVED"), "REVIEW_REQUIRED", false),
        (Some("DISMISSED"), "APPROVED", false),
    ] {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        let mut reviews = Vec::new();
        if let Some(state) = state {
            let review = copilot_review(12, "APPROVED", "Reviewed.", "2026-01-29T15:12:00Z");
            let latest = if state == "DISMISSED" {
                "APPROVED"
            } else {
                state
            };
            gh.answer(
                &format!("pr view {PR}"),
                review_view(decision, &[(COPILOT, latest)], false),
            );
            if state == "DISMISSED" {
                gh.answer(&reviews_path(), json!([review]));
                let approved = lane.review(&gh, &lane.root, REQUESTS_OFF);
                assert_eq!(
                    approved["request"]["reason"], "existing-review",
                    "{approved}"
                );
                assert_eq!(lane.calls(), 0);
            }
            reviews.push(with(review, "state", json!(state)));
        }
        gh.answer(&reviews_path(), json!(reviews));
        if in_flight {
            gh.answer(
                &check_runs(HEAD, 1),
                check_runs_page(1, vec![copilot_check(31, "in_progress")]),
            );
        }
        let line = fallback_line("off");
        for sent_now in [true, false] {
            let result = lane.review(&gh, &lane.root, REQUESTS_OFF);
            assert_eq!(result["request"]["outcome"], "fallback", "{result}");
            assert_eq!(result["request"]["cause"], "off", "{result}");
            assert_eq!(
                result["notices"],
                json!([{"notice": line, "owner": "sent", "sent_now": sent_now}]),
                "{result}"
            );
            assert_eq!(gh.head_record()["request"]["cause"], "off");
            assert_eq!(lane.calls(), 1);
            assert_eq!(lane.box_notices(&lane.root)[0]["text"], lane.text(&line));
            assert_eq!(gh.requests(), 0);
        }
    }
}

/// A caller that routes the verdict alone reads nothing else of the reply,
/// and the head can merge with no Copilot review, so the call that records
/// a fallback beside an approval sends its notice itself. The approved
/// head's request and its resend both end with no review: the call that
/// records `fallback cause=unconfirmed` answers `complete approved` and
/// sends the two-line notice into the lane's own box through the real
/// mailbox program, the notice already recorded `owed` when the program
/// runs and `sent` after; a repeat call sends nothing.
#[test]
fn a_fallback_recorded_beside_an_approval_sends_its_notice_into_the_lanes_box_once() {
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("APPROVED", &[("colleague", "APPROVED")], false),
    );
    let lane = LaneWorld::new(&gh, true);
    let first = lane.review(&gh, &lane.root, &[]);
    assert_eq!(first["request"]["outcome"], "requested", "{first}");
    let acts_path = gh.dir.path().join("replies.acts.json");
    let mut acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
    fs::write(&acts_path, acts.to_string()).unwrap();
    let cancelled = |id: u64, started: &str| {
        with(
            with(
                copilot_check(id, "completed"),
                "conclusion",
                json!("cancelled"),
            ),
            "started_at",
            json!(started),
        )
    };
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![cancelled(31, "2026-01-29T15:00:30Z")]),
    );
    let resent = lane.review(&gh, &lane.root, &[]);
    assert_eq!(gh.head_record()["request"]["resent"], true, "{resent}");
    let acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    let again = acts["events"][PR.to_string()][1]["created_at"]
        .as_str()
        .unwrap()
        .to_owned();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(
            2,
            vec![cancelled(31, "2026-01-29T15:00:30Z"), cancelled(32, &again)],
        ),
    );
    assert_eq!(lane.calls(), 0, "nothing owed before the fallback");
    let fell_back = lane.review(&gh, &lane.root, &[]);
    assert_eq!(fell_back["status"], "complete", "{fell_back}");
    assert_eq!(fell_back["verdict"], "approved", "{fell_back}");
    assert_eq!(fell_back["request"]["cause"], "unconfirmed", "{fell_back}");
    assert_eq!(fell_back["request"]["recorded_now"], true, "{fell_back}");
    let line = fallback_line("unconfirmed");
    assert_eq!(
        fell_back["notices"],
        json!([{"notice": line, "owner": "sent", "sent_now": true}]),
        "{fell_back}"
    );
    assert_eq!(lane.calls(), 1);
    // The notice's text file is the lane's own scratch, in its worktree's
    // tmp, and the state directory takes none.
    let calls = fs::read_to_string(lane.dir.join("calls")).unwrap();
    let scratch = format!("--file {}/tmp/review/KEN-4687.", lane.root.display());
    assert!(calls.contains(&scratch), "{calls}");
    let item = gh.item();
    let state = orch_runtime::state::dir_of(&item).unwrap();
    assert!(!state.join("review").exists(), "{calls}");
    assert_eq!(
        lane.head_at_send(0)["notices"],
        json!([{"key": "copilot-fallback", "text": line, "to": "KEN-4687", "owner": "owed"}]),
        "the notice is owed before its send"
    );
    let notices = lane.box_notices(&lane.root);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["text"], lane.text(&line));
    assert_eq!(notices[0]["from"], "KEN-4687");
    assert_eq!(gh.head_record()["notices"][0]["owner"], "sent");
    let repeat = lane.review(&gh, &lane.root, &[]);
    assert_eq!(
        repeat["notices"],
        json!([{"notice": line, "owner": "sent", "sent_now": false}]),
        "{repeat}"
    );
    assert_eq!(lane.calls(), 1, "a repeat call sends nothing");
    assert_eq!(lane.box_notices(&lane.root).len(), 1);
}

/// A call killed after the write that owed the notice and before the
/// program ran leaves it `owed` and the box empty; the next call sends it
/// once and marks it `sent`. A send whose program ended by a signal after
/// it answered is `unanswered`, the notice perhaps landed; the next call
/// sends it once more under the notice's delivery key, and the program reads
/// that repeat as the notice that landed, inside its minute window or past
/// it, so the box holds it once. After any, a third call sends nothing.
#[test]
fn an_owed_or_unanswered_notice_is_sent_once_more_by_the_next_call() {
    for (case, mark, first_owner, late) in [
        (
            "the call killed before its send",
            "kill-caller",
            "owed",
            false,
        ),
        (
            "the send ended with no answer",
            "kill-after",
            "unanswered:",
            false,
        ),
        (
            "the send ended with no answer, resent past the minute",
            "kill-after",
            "unanswered:",
            true,
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[("colleague", "APPROVED")], false),
        );
        let lane = LaneWorld::new(&gh, true);
        lane.mark(mark);
        let cli = lane.cli.display().to_string();
        let mut env = REQUESTS_OFF.to_vec();
        env.push(("LANE_MAIL_CLI", &cli));
        let first = gh.review_in(&lane.root, false, &env);
        let owner = gh.head_record()["notices"][0]["owner"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(owner.starts_with(first_owner), "{case}: {owner}");
        let landed = match mark {
            "kill-caller" => {
                assert!(!first.status.success(), "{case}: the call was killed");
                0
            }
            _ => {
                let result = ok_result(&first);
                assert_eq!(result["verdict"], "approved", "{case}: {result}");
                1
            }
        };
        assert_eq!(lane.box_notices(&lane.root).len(), landed, "{case}");
        if late {
            lane.mark("late");
        }
        let second = lane.review(&gh, &lane.root, REQUESTS_OFF);
        let line = fallback_line("off");
        assert_eq!(
            second["notices"],
            json!([{"notice": line, "owner": "sent", "sent_now": true}]),
            "{case}: {second}"
        );
        assert_eq!(lane.calls(), 2, "{case}");
        assert_eq!(lane.box_notices(&lane.root).len(), 1, "{case}");
        lane.review(&gh, &lane.root, REQUESTS_OFF);
        assert_eq!(lane.calls(), 2, "{case}: a third call sends nothing");
    }
}

/// Through the real `lane-mail`: a lane mailbox that is a link the program
/// refuses by its key (`mailbox-unsafe`) before any append marks the notice
/// `unsent:` with that refusal, final, the reply naming it, and no later
/// call runs the program; a send that answers nothing on two calls in a
/// row is `unanswered:` after the first and `unsent:unanswered:` after the
/// second, and a third call runs nothing.
#[test]
fn a_notice_refused_or_twice_unanswered_is_marked_final_and_sent_no_more() {
    let approved = review_view("APPROVED", &[("colleague", "APPROVED")], false);

    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved.clone());
    let lane = LaneWorld::new(&gh, true);
    let mailbox = lane.root.join("tmp/lane-mail/KEN-4687");
    let elsewhere = lane.dir.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::remove_dir_all(&mailbox).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &mailbox).unwrap();
    let refused = lane.review(&gh, &lane.root, REQUESTS_OFF);
    let owner = refused["notices"][0]["owner"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(owner.starts_with("unsent:"), "{refused}");
    assert!(owner.contains("mailbox-unsafe"), "{refused}");
    assert_eq!(refused["notices"][0]["sent_now"], true, "{refused}");
    assert_eq!(gh.head_record()["notices"][0]["owner"], owner.as_str());
    assert_eq!(lane.calls(), 1);
    let later = lane.review(&gh, &lane.root, REQUESTS_OFF);
    assert_eq!(later["notices"][0]["sent_now"], false, "{later}");
    assert_eq!(lane.calls(), 1, "a refused notice is sent no more");

    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved);
    let lane = LaneWorld::new(&gh, true);
    lane.mark("kill-self");
    let first = lane.review(&gh, &lane.root, REQUESTS_OFF);
    let owner = first["notices"][0]["owner"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(owner.starts_with("unanswered:"), "{first}");
    lane.mark("kill-self");
    let second = lane.review(&gh, &lane.root, REQUESTS_OFF);
    let owner = second["notices"][0]["owner"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(owner.starts_with("unsent:unanswered:"), "{second}");
    assert_eq!(second["notices"][0]["sent_now"], true, "{second}");
    assert_eq!(lane.calls(), 2);
    lane.review(&gh, &lane.root, REQUESTS_OFF);
    assert_eq!(lane.calls(), 2, "a second send with no answer is the last");
}

/// No overseer reads a mailbox outside any lane, and the turn-end hook
/// reads a lane mailbox directory as a lane. Where the item has no launch
/// marker, from a checkout with none and from the review world's directory
/// outside any repository, the fallback the call records owes no notice:
/// the record holds none, the reply names none, the mailbox program never
/// runs and no mailbox is made; the reply's `request` stays the caller's to
/// report.
#[test]
fn an_item_with_no_launch_marker_owes_no_notice_and_sends_nothing() {
    for case in ["a checkout with no marker", "no repository"] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[("colleague", "APPROVED")], false),
        );
        let lane = LaneWorld::new(&gh, false);
        let cwd = match case {
            "no repository" => gh.dir.path().to_path_buf(),
            _ => lane.root.clone(),
        };
        let result = lane.review(&gh, &cwd, REQUESTS_OFF);
        assert_eq!(result["verdict"], "approved", "{case}: {result}");
        assert_eq!(result["request"]["cause"], "off", "{case}: {result}");
        assert_eq!(result["request"]["recorded_now"], true, "{case}");
        assert!(result.get("notices").is_none(), "{case}: {result}");
        assert!(gh.head_record().get("notices").is_none(), "{case}");
        assert_eq!(lane.calls(), 0, "{case}");
        assert!(!cwd.join("tmp/lane-mail/KEN-4687").exists(), "{case}");
    }
}

/// The merge route's calls run from the main checkout, where a lane verb
/// would root its notice in a box the watch never drains while the lane
/// runs. A call from the main checkout that finds the item's
/// launch marker sends the notice into the lane's own box at the root the
/// marker names, as a call from the lane's worktree does; the lane's
/// `lane-mail-check` hook counts that outbound notice as the lane's report.
/// Nothing lands in the main checkout's mailbox. The marker is read where
/// the launch writes it, under git's common directory, in a checkout with
/// its own `.git` and in one whose `.git` names a separate git directory.
#[test]
fn a_call_from_the_main_checkout_sends_the_notice_into_the_lanes_box() {
    for (layout, separate) in [("its own .git", false), ("a separate git directory", true)] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[("colleague", "APPROVED")], false),
        );
        let lane = LaneWorld::laid_out(&gh, true, separate);
        let result = lane.review(&gh, &lane.main, REQUESTS_OFF);
        let line = fallback_line("off");
        assert_eq!(
            result["notices"],
            json!([{"notice": line, "owner": "sent", "sent_now": true}]),
            "{layout}: {result}"
        );
        let notices = lane.box_notices(&lane.root);
        assert_eq!(notices.len(), 1, "{layout}: {notices:?}");
        assert_eq!(notices[0]["text"], lane.text(&line), "{layout}");
        assert!(lane.box_notices(&lane.main).is_empty(), "{layout}");
        assert!(
            !lane.main.join("tmp/lane-mail/KEN-4687").exists(),
            "{layout}"
        );
    }
}

/// Copilot's error answer to its retry is a verdict one reply carries,
/// which a caller that reads only the mode or the request drops, so the
/// call itself sends the notice that starts the overseer's fallback
/// approval. The retry claimed with the request, then a second error
/// answer: that call's `copilot-error cause=error` sends the notice once,
/// its first line ending in the cause; the next call answers the period and
/// sends nothing.
#[test]
fn a_copilot_error_verdict_sends_its_notice_once() {
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("", &[(COPILOT, "COMMENTED")], false),
    )
    .answer(
        &reviews_path(),
        json!([copilot_review(
            11,
            "COMMENTED",
            COPILOT_ERROR,
            "2026-01-01T00:00:00Z"
        )]),
    );
    let lane = LaneWorld::new(&gh, true);
    let first = lane.review(&gh, &lane.root, &[]);
    assert_eq!(first["status"], "pending", "{first}");
    assert_eq!(gh.head_record()["retry"]["outcome"], "requested", "{first}");
    assert_eq!(lane.calls(), 0);
    gh.answer(
        &reviews_path(),
        json!([
            copilot_review(11, "COMMENTED", COPILOT_ERROR, "2026-01-01T00:00:00Z"),
            copilot_review(12, "COMMENTED", COPILOT_ERROR, "2026-01-01T00:05:00Z")
        ]),
    );
    let error = lane.review(&gh, &lane.root, &[]);
    assert_eq!(error["verdict"], "copilot-error", "{error}");
    assert_eq!(error["reason"], "copilot-error cause=error", "{error}");
    let line = fallback_line("error");
    assert_eq!(
        error["notices"],
        json!([{"notice": line, "owner": "sent", "sent_now": true}]),
        "{error}"
    );
    assert_eq!(lane.box_notices(&lane.root).len(), 1);
    let next = lane.review(&gh, &lane.root, &[]);
    assert_eq!(next["status"], "pending", "{next}");
    assert_eq!(lane.calls(), 1, "the verdict's notice goes out once");
}

/// The overseer answers a Copilot fallback notice with an approval, which
/// a head's own `draft` or `refresh` fallback does not draw. Each records
/// its fallback with no notice owed and the mailbox program never runs.
#[test]
fn a_draft_or_refresh_fallback_owes_no_notice() {
    for case in ["draft", "refresh"] {
        let mut gh = Github::review_world();
        let draft = case == "draft";
        gh.answer(&format!("pr view {PR}"), review_view("", &[], draft))
            .answer(
                &pull_path(),
                rest_pull(draft, "feat", "lane-app[bot]", "Bot"),
            );
        if case == "refresh" {
            gh.policy(
                "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_BRANCH = \"feat\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n",
            );
        }
        let lane = LaneWorld::new(&gh, true);
        let result = lane.review(&gh, &lane.root, &[]);
        assert_eq!(result["request"]["outcome"], "fallback", "{case}: {result}");
        assert_eq!(result["request"]["cause"], case, "{case}: {result}");
        assert!(result.get("notices").is_none(), "{case}: {result}");
        assert!(gh.head_record().get("notices").is_none(), "{case}");
        assert_eq!(lane.calls(), 0, "{case}");
    }
}

/// An off gate asks Copilot for nothing, yet Copilot's work already running
/// on the head holds its verdict `pending` within the hold, until Copilot's
/// review of the head lands or the hold passes, as under `approval`.
#[test]
fn an_off_gate_holds_its_verdict_while_copilot_reviews_the_head() {
    let mut gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let held = ok_result(&gh.review(false, &[]));
    assert_eq!(held["status"], "pending", "{held}");
    assert_eq!(held["mode"], "off", "{held}");
    assert_eq!(held["copilot"]["run"], 31, "{held}");
    let past = stamp_ago(601);
    gh.set_head("at", json!(past));
    let expired = ok_result(&gh.review(false, &[]));
    assert_eq!(expired["verdict"], "off", "{expired}");
    assert_eq!(expired["copilot"]["state"], "expired", "{expired}");
    gh.set_head("at", json!(stamp_ago(0)));
    gh.answer(
        &reviews_path(),
        json!([copilot_review(
            32,
            "COMMENTED",
            "Reviewed.",
            "2026-01-29T15:12:00Z"
        )]),
    );
    let settled = ok_result(&gh.review(false, &[]));
    assert_eq!(settled["verdict"], "off", "{settled}");
    assert_eq!(settled["copilot"]["state"], "none", "{settled}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
}

impl Github {
    /// One `copilot-wait` through the built binary over the fake `gh`, its
    /// bound one second on the real clock, so a wait that should answer at
    /// once and does not ends quickly in `expired`.
    fn copilot_wait(&self) -> Output {
        let replies = self.dir.path().join("replies.json");
        fs::write(&replies, serde_json::to_vec(&self.replies).unwrap()).unwrap();
        support::isolated()
            .args(["--state-dir", &self.dir.path().display().to_string()])
            .args(["copilot-wait", "--repo", REPO, "--pr", &PR.to_string()])
            .env("ORCH_COPILOT_HOLD_SECS", "1")
            .env("PATH", support::tool_path(&[fixtures().as_path()]))
            .env("GH_FAKE_REPLIES", &replies)
            .env("GH_FAKE_LOG", self.dir.path().join("gh.log"))
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    /// Every file under the world and its bytes, the fake's own map and log
    /// aside.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(self.dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                !matches!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some("replies.json" | "gh.log")
                )
            })
            .map(|path| {
                let bytes = if path.is_dir() {
                    Vec::new()
                } else {
                    fs::read(&path).unwrap()
                };
                (path.display().to_string(), bytes)
            })
            .collect();
        files.sort();
        files
    }

    /// One run of the wait in the test, over the fake linked into the
    /// world beside its map, on a clock that steps through each sleep and
    /// hands the row the sleep's number to rewrite GitHub's answers.
    fn copilot_wait_run(
        &mut self,
        bound: u64,
        between: impl Fn(u32, &mut Map<String, Value>) + Sync + 'static,
    ) -> orch_runtime::ops::copilot_wait::CopilotWaited {
        let link = self.dir.path().join("gh");
        if !link.exists() {
            std::os::unix::fs::symlink(fixtures().join("gh"), &link).unwrap();
        }
        let map = self.dir.path().join("gh.json");
        fs::write(&map, serde_json::to_vec(&self.replies).unwrap()).unwrap();
        let clock = Stepped {
            now: std::sync::Mutex::new((std::time::Instant::now(), 0)),
            replies: std::sync::Mutex::new(self.replies.clone()),
            map,
            between: Box::new(between),
        };
        let request = orch_runtime::ops::copilot_wait::CopilotWait {
            repo: REPO.to_owned(),
            pr: PR,
            bound: std::time::Duration::from_secs(bound),
        };
        orch_runtime::ops::copilot_wait::run(&request, &link, &clock).unwrap()
    }
}

/// The detail gh's failed read keeps: the body the fixture's `fail` prints.
const SERVER_ERROR: &str = "{\"message\":\"Server Error\"}";

/// What a row does to GitHub's answers at a sleep, given its number.
type Between = Box<dyn Fn(u32, &mut Map<String, Value>) + Sync>;

/// A clock whose sleep passes at once: each sleep adds its time, counts
/// itself, lets the row rewrite GitHub's answers and writes them back.
struct Stepped {
    now: std::sync::Mutex<(std::time::Instant, u32)>,
    replies: std::sync::Mutex<Map<String, Value>>,
    map: PathBuf,
    between: Between,
}

impl agent_runtime::clock::Clock for Stepped {
    fn now(&self) -> std::time::Instant {
        self.now.lock().unwrap().0
    }

    fn wall(&self) -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH
    }

    fn sleep(&self, d: std::time::Duration) {
        let count = {
            let mut now = self.now.lock().unwrap();
            now.0 += d;
            now.1 += 1;
            now.1
        };
        let mut replies = self.replies.lock().unwrap();
        (self.between)(count, &mut replies);
        fs::write(&self.map, serde_json::to_vec(&*replies).unwrap()).unwrap();
    }
}

/// The current-head Copilot wait is a read: with no Copilot work it answers
/// `none` at once; a running check Copilot's review of the head already
/// answered is `settled` with that review; a failed read is `unreadable`,
/// never `none`. It requests nothing and writes nothing: the world's files
/// stand as they were, the item's record among them.
#[test]
fn the_copilot_wait_reads_and_writes_nothing() {
    let reviewed = copilot_review(32, "COMMENTED", "Reviewed.", "2026-01-29T15:12:00Z");
    for (name, checks, reviews, fail, status, state) in [
        (
            "no work",
            vec![],
            json!([]),
            false,
            "complete",
            Some("none"),
        ),
        (
            "a running check its review answered",
            vec![copilot_check(31, "in_progress")],
            json!([reviewed]),
            false,
            "complete",
            Some("settled"),
        ),
        (
            "a failed check read",
            vec![],
            json!([]),
            true,
            "unreadable",
            None,
        ),
    ] {
        let mut gh = Github::review_world();
        let count = checks.len();
        gh.answer(&check_runs(HEAD, 1), check_runs_page(count, checks))
            .answer(&reviews_path(), reviews);
        if fail {
            gh.fail(&check_runs(HEAD, 1));
        }
        let before = gh.files();
        let result = ok_result(&gh.copilot_wait());
        assert_eq!(result["status"], status, "{name}: {result}");
        assert_eq!(result["head"], HEAD, "{name}: {result}");
        match state {
            Some(state) => assert_eq!(result["state"], state, "{name}: {result}"),
            None => assert_eq!(
                result["reason"], "check-runs-read-failed",
                "{name}: {result}"
            ),
        }
        if state == Some("settled") {
            assert_eq!(result["review"], 32, "{name}: {result}");
            assert_eq!(result["run"], 31, "{name}: {result}");
        }
        assert_eq!(gh.files(), before, "{name}: the wait wrote");
        assert_eq!(gh.requests(), 0, "{name}: {:?}", gh.log());
    }
}

/// The wait holds while Copilot's work on the head runs, reading it again
/// every ten seconds of its own clock: work that ends in Copilot's review
/// of the head is `settled` with that review; work still in flight at the
/// bound, counted from the wait's own start, is `expired`; a head that
/// moved drops the work seen on the one before and is read again; work it
/// saw that ends with no review answering it is `settled`, naming the
/// head's latest Copilot review or none.
#[test]
fn the_copilot_wait_holds_while_work_runs_and_ends_settled_expired_or_on_the_moved_head() {
    let running = |gh: &mut Github| {
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![copilot_check(31, "in_progress")]),
        );
    };

    let mut gh = Github::review_world();
    running(&mut gh);
    let reviews = reviews_path();
    let settled = gh.copilot_wait_run(600, move |count, replies| {
        if count == 2 {
            replies.insert(
                reviews.clone(),
                json!({"body": [copilot_review(32, "COMMENTED", "Reviewed.", "2026-01-29T15:12:00Z")]}),
            );
        }
    });
    assert_eq!(
        (
            settled.status,
            settled.state,
            settled.review,
            settled.run,
            settled.waited
        ),
        ("complete", Some("settled"), Some(32), Some(31), 20),
        "{settled:?}"
    );

    let mut gh = Github::review_world();
    running(&mut gh);
    let expired = gh.copilot_wait_run(30, |_, _| {});
    assert_eq!(
        (expired.status, expired.state, expired.run, expired.waited),
        ("complete", Some("expired"), Some(31), 30),
        "{expired:?}"
    );
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    let mut gh = Github::review_world();
    running(&mut gh);
    let view = format!("pr view {PR}");
    let moved = gh.copilot_wait_run(600, move |count, replies| {
        if count == 1 {
            let mut body = review_view("", &[], false);
            body["headRefOid"] = json!(MOVED);
            replies.insert(view.clone(), json!({ "body": body }));
            replies.insert(
                check_runs(MOVED, 1),
                json!({ "body": check_runs_page(0, vec![]) }),
            );
        }
    });
    assert_eq!(
        (
            moved.status,
            moved.state,
            moved.head.as_deref(),
            moved.run,
            moved.waited
        ),
        ("complete", Some("none"), Some(MOVED), None, 10),
        "{moved:?}"
    );

    // Work the wait saw ends with no review answering it, its check
    // cancelled: `settled`, naming the head's latest Copilot review where
    // one stands, and none where none does.
    let fine = copilot_review(81, "APPROVED", "Fine.", "2026-01-29T15:05:00Z");
    for (case, reviews, review) in [
        ("with a review", json!([fine]), Some(81)),
        ("with none", json!([]), None),
    ] {
        let mut gh = Github::review_world();
        running(&mut gh);
        let runs = check_runs(HEAD, 1);
        let path = reviews_path();
        let cancelled = with(
            with(
                copilot_check(31, "completed"),
                "conclusion",
                json!("cancelled"),
            ),
            "started_at",
            json!(STARTED),
        );
        let ended = gh.copilot_wait_run(600, move |count, replies| {
            if count == 1 {
                replies.insert(
                    runs.clone(),
                    json!({"body": check_runs_page(1, vec![cancelled.clone()])}),
                );
                replies.insert(path.clone(), json!({ "body": reviews.clone() }));
            }
        });
        assert_eq!(
            (
                ended.status,
                ended.state,
                ended.review,
                ended.run,
                ended.waited
            ),
            ("complete", Some("settled"), review, Some(31), 10),
            "{case}: {ended:?}"
        );
    }

    // A Copilot run in flight on a later check-runs page holds as one on
    // the first, past an unrelated active check and an earlier completed
    // Copilot attempt.
    let mut gh = Github::review_world();
    let mut first = vec![
        check_run_in(None, 70, json!("CI"), "in_progress", Value::Null),
        copilot_check(71, "completed"),
    ];
    // A full first page, as GitHub pages a set past the page size.
    first.extend((0..98).map(|i| {
        check_run_in(
            None,
            1000 + i,
            json!(format!("check-{i}")),
            "completed",
            json!("success"),
        )
    }));
    gh.answer(&check_runs(HEAD, 1), check_runs_page(101, first))
        .answer(
            &check_runs(HEAD, 2),
            check_runs_page(101, vec![copilot_check(72, "in_progress")]),
        );
    // Its bound is no whole number of polls: the last sleep is the rest.
    let later = gh.copilot_wait_run(25, |_, _| {});
    assert_eq!(
        (later.state, later.run, later.waited),
        (Some("expired"), Some(72), 25),
        "{later:?}"
    );

    // The timeline's history: a request or Copilot's work start is work
    // until a Copilot review submitted after it, its removal, or a completed
    // Copilot check started after it answers it; a newer request after an
    // answered one is work again.
    let requested = |id: u64, at: &str| json!({"event": "review_requested", "id": id, "created_at": at, "requested_reviewer": {"login": COPILOT_REST}});
    let started =
        |id: u64, at: &str| json!({"event": "copilot_work_started", "id": id, "created_at": at});
    let reviewed = |at: &str| json!({"event": "reviewed", "id": 81, "user": {"login": COPILOT_REST}, "commit_id": HEAD, "submitted_at": at});
    let removed = |at: &str| json!({"event": "review_request_removed", "id": 82, "created_at": at, "requested_reviewer": {"login": COPILOT_REST}});
    for (case, timeline, checks, want) in [
        (
            "work started, then reviewed",
            vec![
                requested(73, "2026-01-01T00:00:00Z"),
                started(75, "2026-01-01T00:00:35Z"),
                reviewed("2026-01-01T00:05:00Z"),
            ],
            vec![],
            (Some("none"), None),
        ),
        (
            "work started alone",
            vec![started(75, "2026-01-01T00:00:35Z")],
            vec![],
            (Some("expired"), Some(75)),
        ),
        (
            "a newer request after a review",
            vec![
                requested(73, "2026-01-01T00:00:00Z"),
                reviewed("2026-01-01T00:05:00Z"),
                requested(79, "2026-01-01T00:06:00Z"),
            ],
            vec![],
            (Some("expired"), Some(79)),
        ),
        (
            "a removed request",
            vec![
                requested(73, "2026-01-01T00:00:00Z"),
                removed("2026-01-01T00:01:00Z"),
            ],
            vec![],
            (Some("none"), None),
        ),
        (
            "a newer request after a removal",
            vec![
                requested(73, "2026-01-01T00:00:00Z"),
                removed("2026-01-01T00:01:00Z"),
                requested(74, "2026-01-01T00:02:00Z"),
            ],
            vec![],
            (Some("expired"), Some(74)),
        ),
        (
            "a completed Copilot check started after the request",
            vec![requested(73, "2026-01-01T00:00:00Z")],
            vec![copilot_check(31, "completed")],
            (Some("none"), None),
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(&timeline_path(), json!(timeline))
            .answer(&check_runs(HEAD, 1), check_runs_page(checks.len(), checks));
        let waited = gh.copilot_wait_run(30, |_, _| {});
        assert_eq!(
            (waited.status, (waited.state, waited.run)),
            ("complete", want),
            "{case}: {waited:?}"
        );
    }
}

/// Every read the copilot-wait takes that fails or answers what GitHub
/// never sends ends the wait `unreadable` with that read's cause, and no
/// state, review or run read as a result: the check runs, the timeline
/// (failed, an event of no kind, Copilot's review with no submission
/// time), the head (failed, null, failed on the read that confirms it) and
/// the reviews read that settles a running check. A failed read keeps
/// gh's detail.
#[test]
fn the_copilot_wait_answers_each_failed_read_unreadable_with_its_cause() {
    for (mode, reason, detail) in [
        ("fail", "check-runs-read-failed", Some(SERVER_ERROR)),
        ("timeline-fail", "timeline-read-failed", Some(SERVER_ERROR)),
        ("timeline-invalid", "timeline-response-invalid", None),
        (
            "timeline-review-time-null",
            "timeline-response-invalid",
            None,
        ),
        (
            "timeline-request-id-null",
            "timeline-response-invalid",
            None,
        ),
        ("invalid-head", "pull-request-response-invalid", None),
        ("head-fail", "pull-request-read-failed", Some(SERVER_ERROR)),
        (
            "head-confirm-fail",
            "pull-request-read-failed",
            Some("gh: HTTP 403: Forbidden"),
        ),
        ("reviews-fail", "reviews-read-failed", Some(SERVER_ERROR)),
    ] {
        let mut gh = Github::review_world();
        match mode {
            "fail" => {
                gh.fail(&check_runs(HEAD, 1));
            }
            "timeline-fail" => {
                gh.fail(&timeline_path());
            }
            "timeline-invalid" => {
                gh.answer(&timeline_path(), json!([{}]));
            }
            "timeline-review-time-null" => {
                gh.answer(
                    &timeline_path(),
                    json!([
                        {"event": "review_requested", "id": 73, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": COPILOT_REST}},
                        {"event": "reviewed", "id": 81, "user": {"login": COPILOT_REST}, "commit_id": HEAD, "submitted_at": null}
                    ]),
                );
            }
            "timeline-request-id-null" => {
                gh.answer(
                    &timeline_path(),
                    json!([{"event": "review_requested", "id": null, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": COPILOT_REST}}]),
                );
            }
            "invalid-head" => {
                let mut body = review_view("", &[], false);
                body["headRefOid"] = Value::Null;
                gh.answer(&format!("pr view {PR}"), body);
            }
            "head-fail" => {
                gh.fail(&format!("pr view {PR}"));
            }
            // The head's first read answers; the read that confirms it
            // after the flight fails.
            "head-confirm-fail" => {
                std::os::unix::fs::symlink(fixtures().join("gh"), gh.dir.path().join("gh-answers"))
                    .unwrap();
                support::write_executable(
                    &gh.dir.path().join("gh"),
                    "#!/bin/bash\nhere=\"$(dirname \"$0\")\"\ncase \"$1 $2\" in\n  \"pr view\")\n    n=$(( $(cat \"$here/views\" 2>/dev/null || echo 0) + 1 ))\n    echo \"$n\" > \"$here/views\"\n    if [ \"$n\" -ge 2 ]; then echo 'gh: HTTP 403: Forbidden' >&2; exit 1; fi ;;\nesac\nexec \"$here/gh-answers\" \"$@\"\n",
                );
            }
            _ => {
                gh.answer(
                    &check_runs(HEAD, 1),
                    check_runs_page(1, vec![copilot_check(31, "in_progress")]),
                )
                .fail(&reviews_path());
            }
        }
        let answer = gh.copilot_wait_run(600, |_, _| {});
        assert_eq!(
            (
                answer.status,
                answer.reason.as_deref(),
                answer.detail.as_deref()
            ),
            ("unreadable", Some(reason), detail),
            "{mode}: {answer:?}"
        );
        assert_eq!(
            (answer.state, answer.review, answer.run),
            (None, None, None),
            "{mode}: {answer:?}"
        );
    }
}

/// Copilot's work in flight holds the call `pending` with its run while the
/// hold runs from the head record's stamp and reads `expired` past it; a
/// pending timeline request is work until a later Copilot review answers it;
/// a failed check-runs read is unreadable, never no work.
#[test]
fn copilot_work_in_flight_holds_pending_within_the_bound_and_expires_past_it() {
    let mut gh = Github::review_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["copilot"]["state"], "pending");
    assert_eq!(result["copilot"]["run"], 31);
    gh.set_head("at", json!(stamp_ago(601)));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["copilot"]["state"], "expired");
    let result = ok_result(&gh.review(false, &[("ORCH_COPILOT_HOLD_SECS", "1000")]));
    assert_eq!(result["copilot"]["state"], "pending", "{result}");

    let mut gh = Github::review_world();
    gh.answer(
        &timeline_path(),
        json!([{"event": "review_requested", "id": 77, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": COPILOT_REST}}]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["copilot"]["state"], "pending", "{result}");
    assert_eq!(result["copilot"]["run"], 77);
    assert_eq!(result["request"]["reason"], "existing-run");
    gh.answer(
        &timeline_path(),
        json!([
            {"event": "review_requested", "id": 77, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": COPILOT_REST}},
            {"event": "reviewed", "submitted_at": "2026-01-01T00:05:00Z", "user": {"login": COPILOT_REST}}
        ]),
    )
    .answer(
        &reviews_path(),
        json!([copilot_review(41, "COMMENTED", "Looks fine.", "2026-01-01T00:05:00Z")]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["copilot"]["state"], "none", "{result}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    // Copilot's check in flight whose settlement's reviews read fails is
    // unreadable, never settled: under a gate that asks for nothing and an
    // off gate alike, the hold's read is the call's first reviews read.
    for (name, requests, policy) in [
        ("copilot requests off", "off", None),
        (
            "an off gate",
            "on",
            Some("[env]\nREVIEW_GATE_MODE = \"off\"\n"),
        ),
    ] {
        let mut gh = Github::review_world();
        if let Some(policy) = policy {
            gh.policy(policy);
        }
        gh.answer(
            &format!("pr view {PR}"),
            review_view("APPROVED", &[("colleague", "APPROVED")], false),
        )
        .answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![copilot_check(31, "in_progress")]),
        )
        .fail(&reviews_path());
        let result = ok_result(&gh.review(false, &[("PR_COPILOT_REQUESTS", requests)]));
        assert_eq!(result["status"], "unreadable", "{name}: {result}");
        assert_eq!(result["reason"], "reviews-read-failed", "{name}: {result}");
        assert_eq!(gh.requests(), 0, "{name}: {:?}", gh.log());
    }

    // A request GitHub removed is no work in flight: the gate asks again,
    // and the request it makes is the work the call then holds on.
    let mut gh = Github::review_world();
    gh.answer(
        &timeline_path(),
        json!([
            {"event": "review_requested", "id": 77, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": COPILOT_REST}},
            {"event": "review_request_removed", "id": 78, "created_at": "2026-01-01T00:01:00Z", "requested_reviewer": {"login": COPILOT_REST}}
        ]),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["copilot"]["state"], "pending", "{result}");
    assert_ne!(result["copilot"]["run"], 77, "{result}");
    assert_eq!(result["request"]["outcome"], "requested", "{result}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    let mut gh = Github::review_world();
    gh.fail(&check_runs(HEAD, 1));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "unreadable", "{result}");
    assert_eq!(result["reason"], "check-runs-read-failed");
    assert!(
        gh.review_record()["heads"].is_null(),
        "{}",
        gh.review_record()
    );
}

/// A blocker of kind regression-against-main standing open on the item's
/// escalated findings refuses every verdict that permits a merge, by its
/// location, whatever the reviewers say or the gate's mode: an approval, a
/// silent reviewer's `proceeded` and an `off` gate alike; once a fix clears
/// it the verdict stands.
#[test]
fn merge_is_refused_while_a_regression_blocker_stands_and_allowed_once_lifted() {
    for verdict in ["approved", "proceeded", "off"] {
        let mut gh = Github::review_world();
        match verdict {
            "approved" => {
                gh.answer(
                    &format!("pr view {PR}"),
                    review_view("APPROVED", &[("colleague", "APPROVED")], false),
                );
            }
            "off" => gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n"),
            _ => {}
        }
        let mut state = gh.state();
        state["escalated_items"] = json!([
            {"location": "src/x.rs", "description": "misreads a moved package", "kind": "regression-against-main", "outcome": "blocked"}
        ]);
        fs::write(gh.item(), serde_json::to_vec_pretty(&state).unwrap()).unwrap();
        let result = review_spent(&gh, &[]);
        assert_eq!(result["status"], "complete", "{verdict}: {result}");
        assert_eq!(result["verdict"], "blocked", "{verdict}: {result}");
        assert_eq!(result["reason"], "regression-open location=src/x.rs");
        assert_eq!(gh.review_record()["verdict"]["verdict"], "blocked");
        let mut state = gh.state();
        state["escalated_items"] = json!([]);
        state["fixed_items"] =
            json!([{"location": "src/x.rs", "description": "misreads a moved package"}]);
        fs::write(gh.item(), serde_json::to_vec_pretty(&state).unwrap()).unwrap();
        let result = ok_result(&gh.review(false, &[]));
        if verdict == "approved" {
            // The blocked call requested Copilot on the approved head, which
            // it had not reviewed: once lifted, the approval waits on that
            // review.
            assert_eq!(result["status"], "pending", "{result}");
            assert_eq!(result["copilot"]["state"], "pending", "{result}");
            continue;
        }
        assert_eq!(result["verdict"], verdict, "{result}");
        assert_eq!(result["recorded"]["replaced"], true);
    }
}

/// The gate mode is resolved from the consumer's policy and the base's
/// rules on the first call and recorded with its base: a later call to that
/// base reads the record and no rule, so a rules read that then fails changes
/// nothing. Classic protection decides where no rule requires an approval.
#[test]
fn the_gate_mode_is_recorded_once() {
    let mut gh = Github::review_world();
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["mode"], "approval", "{first}");
    assert!(
        gh.log().iter().any(|l| l.contains("/rules/branches/")),
        "{:?}",
        gh.log()
    );
    assert_eq!(gh.review_record()["mode"], "approval");
    let lines = gh.log().len();
    gh.fail(&rules(1));
    let second = ok_result(&gh.review(false, &[]));
    assert_eq!(second["mode"], "approval", "{second}");
    assert_eq!(second["status"], "pending");
    assert!(
        !gh.log_since(lines)
            .iter()
            .any(|l| l.contains("/rules/branches/")),
        "{:?}",
        gh.log()
    );

    for (name, enabled, classic, mode) in [
        ("no protection", false, Value::Null, "off"),
        (
            "classic reviews",
            true,
            json!({"required_pull_request_reviews": {"required_approving_review_count": 0}}),
            "approval",
        ),
        (
            "classic without reviews",
            true,
            json!({"required_pull_request_reviews": null}),
            "off",
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(&rules(1), json!([])).answer(
            &branch(),
            json!({"commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": enabled, "protection": {"enabled": enabled}}),
        );
        if !classic.is_null() {
            gh.answer(&classic_path(), classic);
        }
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["mode"], mode, "{name}: {result}");
    }

    // A rule requiring no general count still requires a review through
    // code-owner review, last-push approval or a team minimum; an optional
    // team minimum requires none.
    for (name, parameters, mode) in [
        (
            "code owner",
            json!({"required_approving_review_count": 0, "require_code_owner_review": true}),
            "approval",
        ),
        (
            "last push",
            json!({"required_approving_review_count": 0, "require_last_push_approval": true}),
            "approval",
        ),
        (
            "a team minimum",
            json!({"required_approving_review_count": 0, "required_reviewers": [{"minimum_approvals": 1}]}),
            "approval",
        ),
        (
            "an optional team",
            json!({"required_approving_review_count": 0, "required_reviewers": [{"minimum_approvals": 0}]}),
            "off",
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(
            &rules(1),
            json!([{"type": "pull_request", "parameters": parameters}]),
        )
        .answer(
            &branch(),
            json!({"commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": false, "protection": {"enabled": false}}),
        );
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["mode"], mode, "{name}: {result}");
    }

    // A failed rules read on the first call is no mode: unreadable, nothing
    // recorded, never off.
    let mut gh = Github::review_world();
    gh.fail(&rules(1));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "unreadable", "{result}");
    assert_eq!(result["reason"], "rules-read-failed");
    assert!(gh.state().get("pr_review").is_none());

    // A failed view is unreadable before any rules read: no mode, nothing
    // recorded.
    let mut gh = Github::review_world();
    gh.fail(&format!("pr view {PR}"));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "unreadable", "{result}");
    assert_eq!(result["reason"], "pull-request-read-failed");
    assert!(gh.state().get("pr_review").is_none());
    assert!(
        !gh.log().iter().any(|l| l.contains("/rules/branches/")),
        "{:?}",
        gh.log()
    );

    // A failed branch read, or a failed protection read, is no mode either:
    // never `off`, so no later head of the item skips the gate on it.
    for (name, failing, reason) in [
        ("the branch", branch(), "protection-read-failed"),
        (
            "the protection",
            classic_path(),
            "classic-protection-read-failed",
        ),
    ] {
        let mut gh = Github::review_world();
        gh.answer(&rules(1), json!([]))
            .answer(
                &branch(),
                json!({"commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": true, "protection": {"enabled": true}}),
            )
            .fail(&failing);
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["status"], "unreadable", "{name}: {result}");
        assert_eq!(result["reason"], reason, "{name}: {result}");
        assert!(gh.state().get("pr_review").is_none(), "{name}");
    }

    // A policy value outside `enforce` and `off` is refused, nothing
    // recorded.
    let gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"junk\"\n");
    let out = gh.review(false, &[]);
    assert!(!out.status.success());
    assert_eq!(reply(&out)["refusal"]["key"], "setting-invalid", "{out:?}");
    assert!(gh.state().get("pr_review").is_none());
}

/// A recorded mode holds only for the base it was read for: a head that
/// GitHub retargets from an unprotected base to one whose rules require
/// an approval is judged under the new base's rules, read before the
/// verdict, and waits for that approval.
#[test]
fn a_retargeted_head_reads_the_new_bases_mode() {
    const STACK: &str = "stack";
    let mut gh = Github::review_world();
    let mut view = review_view("", &[], false);
    view["baseRefName"] = json!(STACK);
    gh.answer(&format!("pr view {PR}"), view)
        .answer(
            &page(&format!("repos/{REPO}/rules/branches/{STACK}"), 1),
            json!([]),
        )
        .answer(
            &format!("repos/{REPO}/branches/{STACK}"),
            json!({"commit": {"sha": "0000000000000000000000000000000000000000", "commit": {"committer": null}}, "protected": false, "protection": {"enabled": false}}),
        );
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["mode"], "off", "{first}");
    assert_eq!(gh.review_record()["base"], STACK);

    gh.answer(&format!("pr view {PR}"), review_view("", &[], false));
    let lines = gh.log().len();
    let retargeted = ok_result(&gh.review(false, &[]));
    assert_eq!(retargeted["mode"], "approval", "{retargeted}");
    assert_eq!(retargeted["status"], "pending", "{retargeted}");
    assert!(
        gh.log_since(lines).iter().any(|l| l.contains(&rules(1))),
        "{:?}",
        gh.log_since(lines)
    );
    assert_eq!(
        (
            gh.review_record()["mode"].clone(),
            gh.review_record()["base"].clone()
        ),
        (json!("approval"), json!(BASE))
    );
}

/// The classifier's quick proof suppresses a lane request while the base
/// still requires an approval. The central workflow's overseer exception
/// keeps Copilot as the separate approver on the app's own pull requests.
#[test]
fn copilot_requests_follow_the_quick_proof_and_overseer_exception() {
    let measured = "class: class=trivial measured=true cause=quick-files";
    for (name, login, quick, parent, class, requests, unavailable) in [
        ("lane quick", "lane-app[bot]", true, HEAD, measured, 0, None),
        (
            "lane non-quick",
            "lane-app[bot]",
            false,
            HEAD,
            measured,
            1,
            None,
        ),
        (
            "overseer quick",
            "vanillagreen-overseer[bot]",
            true,
            HEAD,
            measured,
            1,
            None,
        ),
        (
            "test merge for an older head",
            "lane-app[bot]",
            true,
            MOVED,
            measured,
            1,
            Some("test-merge-range"),
        ),
        (
            "unresolved classifier endpoint",
            "lane-app[bot]",
            false,
            HEAD,
            "class: class=standard measured=false cause=unresolved-endpoint",
            1,
            Some("unresolved-endpoint"),
        ),
    ] {
        let mut gh = Github::review_world();
        gh.quick_range(login, OTHER_SHA, MOVED, parent);
        let path = gh.quick_tools(gh.dir.path(), MOVED, quick, class);
        let env = [BLOCK[0], ("PATH", path.as_str())];

        let result = ok_result(&gh.review(false, &env));
        assert_eq!(gh.requests(), requests, "{name}: {:?}", gh.log());
        assert_eq!(result["mode"], "approval", "{name}: {result}");
        assert_eq!(result["status"], "pending", "{name}: {result}");
        let detail = unavailable.map(|cause| format!("quick-proof=unavailable cause={cause}"));
        assert_eq!(
            result["detail"].as_str(),
            detail.as_deref(),
            "{name}: {result}"
        );
        if requests == 0 {
            assert_eq!(result["request"]["outcome"], "fallback", "{name}: {result}");
            assert_eq!(result["request"]["cause"], "quick", "{name}: {result}");
            gh.answer(
                &format!("pr view {PR}"),
                review_view("APPROVED", &[], false),
            );
            let approved = ok_result(&gh.review(false, &env));
            assert_eq!(approved["verdict"], "approved", "{name}: {approved}");
            assert_eq!(gh.requests(), 0, "{name}: {:?}", gh.log());
        } else {
            assert_eq!(
                result["request"]["outcome"], "requested",
                "{name}: {result}"
            );
        }
    }
}

#[test]
fn vanished_copilot_work_on_a_proved_quick_head_records_the_fallback() {
    let measured = "class: class=trivial measured=true cause=quick-files";
    for work_started in [false, true] {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        gh.quick_range("lane-app[bot]", OTHER_SHA, MOVED, HEAD);
        if work_started {
            gh.answer(
                &check_runs(HEAD, 1),
                check_runs_page(1, vec![copilot_check(31, "queued")]),
            );
        }
        let path = gh.quick_tools(&lane.main, MOVED, false, measured);
        let first = lane.review(&gh, &lane.root, &[("PATH", &path)]);
        let outcome = if work_started {
            "existing"
        } else {
            "requested"
        };
        assert_eq!(first["request"]["outcome"], outcome, "{first}");

        let ended = if work_started {
            check_runs_page(0, vec![])
        } else {
            // The fake records the POST as a timeline event. A cancelled
            // check after that event ends the request's work on this head.
            let acts: Value =
                serde_json::from_slice(&fs::read(gh.dir.path().join("replies.acts.json")).unwrap())
                    .unwrap();
            let mut cancelled = copilot_check(32, "completed");
            cancelled["conclusion"] = json!("cancelled");
            cancelled["started_at"] = acts["events"][PR.to_string()][0]["created_at"].clone();
            check_runs_page(1, vec![cancelled])
        };
        gh.answer(&check_runs(HEAD, 1), ended);
        let path = gh.quick_tools(&lane.main, MOVED, true, measured);
        let count = gh.requests();
        let fallback = lane.review(&gh, &lane.root, &[("PATH", &path)]);
        assert_eq!(fallback["request"]["outcome"], "fallback", "{fallback}");
        assert_eq!(fallback["request"]["cause"], "quick", "{fallback}");
        assert_eq!(gh.requests(), count, "{:?}", gh.log());
        let notice = format!("{} base={MOVED}", fallback_line("quick"));
        assert_eq!(
            lane.head_at_send(0)["notices"],
            json!([{"key": "copilot-fallback", "text": notice, "to": "KEN-4687", "owner": "owed"}])
        );
        let notices = lane.box_notices(&lane.root);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0]["text"], lane.text(&notice));
    }
}

#[test]
fn a_delivered_quick_notice_cannot_approve_after_a_same_head_base_advance() {
    let measured = "class: class=trivial measured=true cause=quick-files";
    for (base_moves, still_quick) in [(false, true), (true, false), (true, true)] {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        gh.quick_range("lane-app[bot]", OTHER_SHA, MOVED, HEAD);
        let path = gh.quick_tools(&lane.main, MOVED, true, measured);
        let first = lane.review(&gh, &lane.root, &[("PATH", &path)]);
        assert_eq!(first["request"]["cause"], "quick", "{first}");
        let notices = lane.box_notices(&lane.root);
        let delivered = notices[0]["text"].as_str().unwrap().lines().next().unwrap();
        let legacy = fallback_line("quick");
        assert_eq!(delivered, format!("{legacy} base={MOVED}"));

        let from = gh.log().len();
        let result = reply(&gh.approve_quick_notice(&lane.main, &path, HEAD, &legacy));
        assert_quick_approval_refusal(&gh, &result, "quick-proof-stale", None, from);

        if !base_moves {
            let approval = ok_result(&gh.approve_quick_notice(&lane.main, &path, HEAD, delivered));
            assert_eq!(approval["status"], "confirmed", "{approval}");
            assert!(
                gh.log()
                    .iter()
                    .any(|call| call.starts_with("api --method POST"))
            );
            assert_eq!(gh.requests(), 0, "{:?}", gh.log());
            continue;
        }
        gh.quick_range("lane-app[bot]", WORKFLOW_SHA, OTHER_SHA, HEAD);
        let class = if still_quick {
            measured
        } else {
            "class: class=standard measured=true cause=several-subsystems"
        };
        let path = gh.quick_tools(&lane.main, OTHER_SHA, still_quick, class);
        let from = gh.log().len();
        let result = reply(&gh.approve_quick_notice(&lane.main, &path, HEAD, delivered));
        let key = if still_quick {
            "quick-proof-stale"
        } else {
            "quick-range-ineligible"
        };
        assert_quick_approval_refusal(&gh, &result, key, None, from);
        assert!(
            gh.log_since(from)
                .contains(&format!("api repos/{REPO}/git/commits/{WORKFLOW_SHA}"))
        );

        let routed = lane.review(&gh, &lane.root, &[("PATH", &path)]);
        if still_quick {
            assert_eq!(routed["request"]["cause"], "quick", "{routed}");
            assert_eq!(gh.requests(), 0, "{:?}", gh.log());
            let notices = lane.box_notices(&lane.root);
            assert_eq!(
                notices[1]["text"],
                lane.text(&format!("{legacy} base={OTHER_SHA}"))
            );
        } else {
            assert_eq!(routed["request"]["outcome"], "requested", "{routed}");
            assert_eq!(gh.requests(), 1, "{:?}", gh.log());
        }
    }
}

fn assert_quick_approval_refusal(
    gh: &Github,
    result: &Value,
    key: &str,
    unread: Option<(&str, &str)>,
    from: usize,
) {
    let refusal = &result["refusal"];
    assert_eq!(refusal["key"], key, "{result}");
    let fields = refusal["fields"].as_array().unwrap();
    let field = |key: &str| {
        fields
            .iter()
            .find(|pair| pair[0] == key)
            .and_then(|pair| pair[1].as_str())
    };
    assert_eq!(field("head"), Some(HEAD), "{result}");
    assert_eq!(
        field("reason"),
        unread.map(|(_, reason)| reason),
        "{result}"
    );
    assert_eq!(field("base"), unread.map(|(base, _)| base), "{result}");
    assert!(field("fix").is_some_and(|fix| !fix.is_empty()), "{result}");
    let calls = gh.log_since(from);
    assert!(
        !calls
            .iter()
            .any(|call| call.starts_with("api --method POST")),
        "{calls:?}"
    );
    let state = gh.state();
    let entry = &state["head_approvals"][format!("{REPO}#{PR}")][HEAD];
    assert!(entry["attempt"].is_null(), "{entry}");
    assert!(entry["comment"].is_null(), "{entry}");
}

#[test]
fn a_current_quick_notice_can_approve_once_its_proof_is_readable() {
    let measured = "class: class=trivial measured=true cause=quick-files";
    let test_merge = format!("repos/{REPO}/git/commits/{OTHER_SHA}");
    for (endpoint, reason) in [
        (Some(pull_path()), "pull-read-failed"),
        (Some(test_merge), "test-merge-read-failed"),
        (None, "unresolved-endpoint"),
    ] {
        let mut gh = Github::review_world();
        let lane = LaneWorld::new(&gh, true);
        gh.quick_range("lane-app[bot]", OTHER_SHA, MOVED, HEAD);
        let path = gh.quick_tools(&lane.main, MOVED, true, measured);
        let first = lane.review(&gh, &lane.root, &[("PATH", &path)]);
        assert_eq!(first["request"]["cause"], "quick", "{first}");
        let notices = lane.box_notices(&lane.root);
        let delivered = notices[0]["text"].as_str().unwrap().lines().next().unwrap();

        if let Some(endpoint) = endpoint {
            gh.refused(&endpoint, 403, "Resource not accessible by integration");
        } else {
            // change-scope reports a Git diff it could not measure this way.
            gh.quick_tools(
                &lane.main,
                MOVED,
                false,
                "class: class=standard measured=false cause=unresolved-endpoint",
            );
        }
        let from = gh.log().len();
        let result = reply(&gh.approve_quick_notice(&lane.main, &path, HEAD, delivered));
        assert_quick_approval_refusal(
            &gh,
            &result,
            "quick-proof-unreadable",
            Some((MOVED, reason)),
            from,
        );

        gh.quick_range("lane-app[bot]", OTHER_SHA, MOVED, HEAD);
        let path = gh.quick_tools(&lane.main, MOVED, true, measured);
        let approval = ok_result(&gh.approve_quick_notice(&lane.main, &path, HEAD, delivered));
        assert_eq!(approval["status"], "confirmed", "{approval}");
        assert_eq!(approval["head"], HEAD, "{approval}");
        let state = gh.state();
        let entry = &state["head_approvals"][format!("{REPO}#{PR}")][HEAD];
        assert_eq!(entry["attempt"]["state"], "confirmed", "{entry}");
    }
}

#[test]
fn quick_approval_retrieves_only_the_missing_proof_blobs() {
    let manifest = "kendex.toml";
    let settings = "kendex.settings.toml";
    let override_settings = ".kendex/settings.toml";
    let inventory = ".kendex-generated.json";
    for (change, cached, unavailable) in [
        ("sources", "policy-cold", None),
        ("sources", "cold", None),
        ("veto", "base", None),
        (manifest, "base", None),
        (manifest, "base", Some("manifest-sources-unreadable")),
        (manifest, "cold", None),
        (manifest, "cold", Some("unreadable-base-inventory")),
        (manifest, "manifest", Some("base-settings-unreadable")),
        ("settings.json", "base", None),
        ("README.md", "base", None),
        ("declared", "diff", None),
        ("mixed", "head", None),
        ("workflow", "cold", None),
    ] {
        let available = unavailable.is_none();
        let sources_changed = change == "sources";
        let ineligible = sources_changed || matches!(change, "workflow" | "veto");
        let mut gh = Github::review_world();
        let root = fs::canonicalize(gh.dir.path()).unwrap();
        let source = root.join("source");
        let checkout = root.join("control=checkout");
        fs::create_dir(&source).unwrap();
        let git = |repo: &Path, args: &[&str]| {
            let out = support::program("git")
                .env("GIT_NO_LAZY_FETCH", "1")
                .current_dir(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", support::stderr(&out));
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&source, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
        ] {
            git(&source, &["config", key, value]);
        }
        fs::write(source.join(manifest), "[sources]\n").unwrap();
        fs::write(source.join(settings), "[env]\nKEY = 'before'\n").unwrap();
        let rendered = ".agents/skills/example/README.md";
        if change == "mixed" {
            fs::create_dir_all(source.join(rendered).parent().unwrap()).unwrap();
            fs::write(source.join(rendered), "Before render\n").unwrap();
            fs::write(source.join(inventory), json!([rendered]).to_string()).unwrap();
        } else {
            fs::write(source.join(inventory), "[]\n").unwrap();
        }
        fs::write(source.join("unrelated.txt"), "outside the proof\n").unwrap();
        fs::write(source.join("settings.json"), "{}\n").unwrap();
        fs::write(source.join("README.md"), "Before\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-qm", "base"]);
        let fork = git(&source, &["rev-parse", "HEAD"]);
        git(&source, &["checkout", "-qb", "candidate"]);
        match change {
            "settings.json" => fs::write(source.join(change), "{\"theme\":\"dark\"}\n").unwrap(),
            "README.md" | "declared" => fs::write(source.join("README.md"), "After\n").unwrap(),
            "mixed" => {
                fs::write(source.join(rendered), "After render\n").unwrap();
                fs::write(source.join(settings), "[env]\nKEY = 'after'\n").unwrap();
            }
            "workflow" => {
                let workflow = ".github/workflows/build.yml";
                fs::create_dir_all(source.join(workflow).parent().unwrap()).unwrap();
                fs::write(source.join(workflow), "name: build\n").unwrap();
                fs::write(source.join("README.md"), "After\n").unwrap();
                git(&source, &["add", workflow]);
            }
            _ => {
                let mut changed = "[project]\nname = 'consumer'\n[sources]\n".to_owned();
                if sources_changed {
                    changed.push_str("example = 'https://example.invalid/catalog'\n");
                }
                if sources_changed || change == "veto" {
                    fs::write(source.join("README.md"), "After\n").unwrap();
                }
                fs::write(source.join(manifest), changed).unwrap();
                fs::write(source.join(settings), "[env]\nKEY = 'after'\n").unwrap();
            }
        }
        git(&source, &["commit", "-qam", "head"]);
        let head = git(&source, &["rev-parse", "HEAD"]);
        git(&source, &["checkout", "-q", "main"]);
        fs::create_dir(source.join(".kendex")).unwrap();
        let mut policy_settings = "[env]\nKEY = 'trusted'\n".to_owned();
        if change == "declared" {
            policy_settings.push_str("HARNESS_CI_DOCS_PATHS = 'README.md'\n");
            fs::write(source.join("README.md"), "Trusted base text\n").unwrap();
            git(&source, &["add", "README.md"]);
        }
        if change == "veto" {
            policy_settings.push_str("HARNESS_CI_STANDARD_PATHS = 'README.md'\n");
        }
        fs::write(source.join(override_settings), policy_settings).unwrap();
        git(&source, &["add", override_settings]);
        git(&source, &["commit", "-qm", "advance trusted base"]);
        let base = git(&source, &["rev-parse", "HEAD"]);
        let blob = |rev: &str, path: &str| git(&source, &["rev-parse", &format!("{rev}:{path}")]);
        let mut policy = BTreeSet::from([
            blob(&fork, inventory),
            blob(&base, settings),
            blob(&base, override_settings),
        ]);
        let changed_paths = match change {
            "settings.json" | "README.md" => vec![change],
            "declared" | "workflow" => vec!["README.md"],
            "mixed" => vec![rendered, settings],
            "sources" | "veto" => vec![manifest, settings, "README.md"],
            _ => vec![manifest, settings],
        };
        let mut required = policy.clone();
        for path in changed_paths {
            required.extend([blob(&fork, path), blob(&head, path)]);
        }
        let unrelated = blob(&head, "unrelated.txt");
        let warm = match cached {
            "base" => {
                policy.insert(blob(&fork, manifest));
                policy
            }
            "policy-cold" => BTreeSet::from([blob(&fork, inventory), blob(&fork, manifest)]),
            "manifest" => BTreeSet::from([
                blob(&fork, inventory),
                blob(&fork, manifest),
                blob(&head, manifest),
                blob(&base, settings),
            ]),
            "diff" => {
                let warm = required.clone();
                required.insert(blob(&base, "README.md"));
                warm
            }
            "head" => {
                required
                    .extend([manifest, "README.md", "settings.json"].map(|path| blob(&head, path)));
                let warm = required.clone();
                required.insert(unrelated.clone());
                warm
            }
            _ => BTreeSet::new(),
        };
        let ids: BTreeSet<&str> = required.difference(&warm).map(String::as_str).collect();
        let expected_fetch = if matches!(change, "workflow" | "veto") {
            BTreeSet::new()
        } else if sources_changed {
            [
                blob(&fork, inventory),
                blob(&fork, manifest),
                blob(&head, manifest),
            ]
            .into_iter()
            .filter(|id| !warm.contains(id))
            .collect()
        } else if unavailable == Some("manifest-sources-unreadable") {
            BTreeSet::from([blob(&head, manifest)])
        } else if unavailable == Some("unreadable-base-inventory") {
            BTreeSet::from([blob(&fork, inventory)])
        } else if unavailable == Some("base-settings-unreadable") {
            BTreeSet::from([blob(&base, override_settings)])
        } else {
            ids.iter().map(|id| (*id).to_owned()).collect()
        };
        let url = format!("file://{}", source.display());
        git(
            &root,
            &[
                "clone",
                "-q",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "--no-checkout",
                "--no-single-branch",
                "--filter=blob:none",
                &url,
                checkout.to_str().unwrap(),
            ],
        );
        if !warm.is_empty() {
            let mut args = vec!["fetch", "--no-tags", "--no-write-fetch-head", "origin"];
            args.extend(warm.iter().map(String::as_str));
            git(&checkout, &args);
        }
        let trace = root.join("upload-pack.calls");
        let upload_pack = root.join("upload-pack");
        support::write_executable(
            &upload_pack,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"${{QUICK_FIXTURE_FETCH:-implicit}}\" >> '{}'\nexec git upload-pack \"$@\"\n",
                trace.display()
            ),
        );
        git(
            &checkout,
            &[
                "config",
                "remote.origin.uploadpack",
                upload_pack.to_str().unwrap(),
            ],
        );
        let present = |id: &str| {
            support::program("git")
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_NO_LAZY_FETCH", "1")
                .current_dir(&checkout)
                .args(["cat-file", "-e", id])
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(ids.iter().all(|id| !present(id)));
        if !available {
            let absent_remote = format!("file://{}/absent", root.display());
            git(&checkout, &["remote", "set-url", "origin", &absent_remote]);
        }

        let skills = checkout.join(".agents/skills");
        fs::create_dir_all(&skills).unwrap();
        let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for package in ["change-scope", "github"] {
            let out = support::program("cp")
                .arg("-R")
                .arg(catalog.join(package))
                .arg(&skills)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", support::stderr(&out));
        }
        let requests = root.join("fetch.requests");
        let auth = skills.join("github/scripts/git-https-auth");
        fs::rename(&auth, auth.with_file_name("git-https-auth-real")).unwrap();
        support::write_executable(
            &auth,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexport QUICK_FIXTURE_FETCH=explicit\nexec \"$0-real\" \"$@\"\n",
                requests.display()
            ),
        );
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        let real_git = support::program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(real_git.status.success());
        // Exercise the older Git behavior on the normal CI runner as well.
        support::write_executable(
            &tools.join("git"),
            format!(
                "#!/bin/sh\nunset GIT_NO_LAZY_FETCH\nexec '{}' \"$@\"\n",
                String::from_utf8(real_git.stdout).unwrap().trim(),
            ),
        );
        let scratch_trace = root.join("scratch.tsv");
        if change == "README.md" {
            for producer in ["change-scope", "harness-only"] {
                let script = skills.join("change-scope/scripts").join(producer);
                fs::rename(&script, script.with_file_name(format!("{producer}-real"))).unwrap();
                support::write_executable(
                    &script,
                    format!(
                        "#!/bin/sh\nexport QUICK_FIXTURE_ALLOCATOR={producer}\nexec \"$0-real\" \"$@\"\n"
                    ),
                );
            }
            let fallback = root.join("darwin-tmp");
            fs::create_dir(&fallback).unwrap();
            let real_mktemp = support::program("sh")
                .args(["-c", "command -v mktemp"])
                .output()
                .unwrap();
            assert!(real_mktemp.status.success());
            // Apple's bare mktemp can use the system temp directory even
            // with TMPDIR set. Mirror that choice in this fixture on Linux.
            support::write_executable(
                &tools.join("mktemp"),
                format!(
                    r#"#!/bin/sh
set -eu
real_mktemp='{}'
if [ -z "${{QUICK_FIXTURE_ALLOCATOR:-}}" ]; then
  exec "$real_mktemp" "$@"
fi
if [ "$#" -eq 1 ] && [ "$1" = -d ]; then
  set -- -d '{}/scratch.XXXXXXXXXX'
fi
allocated=$("$real_mktemp" "$@")
printf '%s\t%s\t%s\n' "$QUICK_FIXTURE_ALLOCATOR" "$TMPDIR" "$allocated" >> '{}'
printf '%s\n' "$allocated"
"#,
                    String::from_utf8(real_mktemp.stdout).unwrap().trim(),
                    fallback.display(),
                    scratch_trace.display(),
                ),
            );
        }
        if change == "mixed" {
            let document = json!({"version": 1, "clean": true, "checked": 1, "failed": 0,
                "rows": [{"state": "ok", "positions": [{"owns": "file", "path": rendered}]}]});
            support::write_executable(
                &tools.join("kendex"),
                format!(
                    "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'kendex 1.0'; exit; fi\n[ \"$2\" != --help ] || exit 0\n[ -f unrelated.txt ] || exit 1\nprintf '%s\\n' '{}'\n",
                    document,
                ),
            );
        }
        let mut pull = rest_pull(false, "feat", "lane-app[bot]", "Bot");
        pull["head"]["sha"] = json!(head);
        pull["merge_commit_sha"] = json!(OTHER_SHA);
        let mut view = review_view("", &[], false);
        view["headRefOid"] = json!(head);
        gh.answer(&format!("pr view {PR}"), view)
            .answer(&check_runs(&head, 1), check_runs_page(0, vec![]))
            .answer(&pull_path(), pull)
            .answer(
                &format!("repos/{REPO}/git/commits/{OTHER_SHA}"),
                json!({"sha": OTHER_SHA, "parents": [{"sha": base}, {"sha": head}]}),
            );
        let notice = format!("copilot-fallback PR #{PR} head {head} cause=quick base={base}");
        let from = gh.log().len();
        let output =
            gh.approve_quick_notice(&checkout, &support::tool_path(&[&tools]), &head, &notice);
        if available && !ineligible {
            assert_eq!(ok_result(&output)["status"], "confirmed");
        } else {
            let result = reply(&output);
            let refusal = &result["refusal"];
            assert!(
                !gh.log_since(from)
                    .iter()
                    .any(|call| call.starts_with("api --method POST"))
            );
            if ineligible {
                assert_eq!(refusal["key"], "quick-range-ineligible", "{result}");
            } else if let Some(reason) = unavailable {
                assert_eq!(refusal["key"], "quick-proof-unreadable", "{result}");
                let fields = refusal["fields"].as_array().unwrap();
                let field = |name: &str| {
                    fields
                        .iter()
                        .find(|field| field[0] == name)
                        .and_then(|field| field[1].as_str())
                        .unwrap()
                };
                assert_eq!(field("reason"), reason, "{result}");
                assert!(field("blob-fetch").starts_with("exit-"), "{result}");
                let absent: BTreeSet<String> = field("absent")
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                assert_eq!(absent, expected_fetch, "{result}");
                let fix = field("fix");
                for id in &expected_fetch {
                    assert!(
                        fix.contains(&format!(
                            "git fetch --no-tags --no-write-fetch-head origin {id}"
                        )),
                        "{fix}"
                    );
                }
            }
        }
        for id in ids {
            assert_eq!(
                present(id),
                available && expected_fetch.contains(id),
                "{change} {cached}: blob {id}"
            );
        }
        assert_eq!(present(&unrelated), change == "mixed");
        assert!(!checkout.join(".git/FETCH_HEAD").exists());
        let requests = fs::read_to_string(requests).unwrap_or_default();
        let transport = fs::read_to_string(trace).unwrap_or_default();
        let batches = match (change, cached, available) {
            ("workflow" | "veto", _, _) => 0,
            ("kendex.toml", "cold", true) => 4,
            ("kendex.toml", "base", true) | ("sources", "cold", true) => 2,
            _ => 1,
        };
        assert_eq!(
            requests.lines().count(),
            batches,
            "{change} {cached}: {requests}"
        );
        assert_eq!(transport, "explicit\n".repeat(batches), "{change} {cached}");
        let mut fetched = BTreeSet::new();
        for id in requests.lines().flat_map(|line| {
            line.split_whitespace()
                .skip_while(|arg| *arg != "origin")
                .skip(1)
        }) {
            assert!(fetched.insert(id.to_owned()), "duplicate request for {id}");
        }
        assert_eq!(fetched, expected_fetch, "{change} {cached}");
        if change == "README.md" {
            let trace = fs::read_to_string(scratch_trace).unwrap();
            let mut producers = BTreeSet::new();
            for line in trace.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                let [producer, owned, allocated] = fields.as_slice() else {
                    panic!("invalid scratch record: {line}");
                };
                let owned = Path::new(owned);
                let allocated = Path::new(allocated);
                assert!(
                    allocated != owned && allocated.starts_with(owned),
                    "{producer} allocated {allocated:?} outside {owned:?}"
                );
                assert!(
                    matches!(fs::symlink_metadata(owned), Err(error) if error.kind() == std::io::ErrorKind::NotFound),
                    "runner did not remove scratch at {owned:?}"
                );
                producers.insert(*producer);
            }
            assert_eq!(producers, BTreeSet::from(["change-scope", "harness-only"]));
        }
    }
}

#[test]
fn the_same_head_after_a_base_advance_rechecks_the_quick_fallback() {
    let mut gh = Github::review_world();
    gh.quick_range("lane-app[bot]", OTHER_SHA, MOVED, HEAD);
    let measured = "class: class=trivial measured=true cause=quick-files";
    let path = gh.quick_tools(gh.dir.path(), MOVED, true, measured);
    let first = ok_result(&gh.review(false, &[("PATH", &path)]));
    assert_eq!(first["request"]["cause"], "quick", "{first}");
    assert_eq!(
        first["request"]["reason"],
        format!("base={MOVED}"),
        "{first}"
    );
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    gh.set_head(
        "notices",
        json!([{
            "key": "copilot-fallback",
            "text": format!("{} base={MOVED}", fallback_line("quick")),
            "to": "KEN-4687",
            "owner": "owed"
        }]),
    );
    gh.quick_range("lane-app[bot]", WORKFLOW_SHA, OTHER_SHA, HEAD);
    let path = gh.quick_tools(gh.dir.path(), OTHER_SHA, false, measured);
    let second = ok_result(&gh.review(false, &[("PATH", &path)]));
    assert_eq!(second["request"]["outcome"], "requested", "{second}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert_eq!(second["notices"][0]["owner"], "owed", "{second}");
    assert_eq!(second["notices"][0]["sent_now"], false, "{second}");
}

/// A request that sends nothing records why under the head, once: the
/// consumer's declared refresh head, Copilot requests off, a draft without
/// the ready mark, or Copilot's no-files answer.
#[test]
fn a_request_falls_back_with_its_cause() {
    let refresh_policy = "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_BRANCH = \"feat\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n";
    let no_files = "Copilot wasn't able to review any files in this pull request.";
    for cause in ["refresh", "off", "draft", "no-files"] {
        let mut gh = Github::review_world();
        let mut env: Vec<(&str, &str)> = Vec::new();
        match cause {
            "refresh" => gh.policy(refresh_policy),
            "off" => env.push(("PR_COPILOT_REQUESTS", "off")),
            "draft" => {
                gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
                    .answer(
                        &pull_path(),
                        rest_pull(true, "feat", "lane-app[bot]", "Bot"),
                    );
            }
            "no-files" => {
                gh.answer(
                    &format!("pr view {PR}"),
                    review_view("", &[(COPILOT, "COMMENTED")], false),
                )
                .answer(
                    &reviews_path(),
                    json!([copilot_review(
                        9,
                        "COMMENTED",
                        no_files,
                        "2026-01-01T00:00:00Z"
                    )]),
                );
            }
            _ => unreachable!(),
        }
        let result = ok_result(&gh.review(false, &env));
        assert_eq!(result["status"], "pending", "{cause}: {result}");
        assert_eq!(
            result["request"]["outcome"], "fallback",
            "{cause}: {result}"
        );
        assert_eq!(result["request"]["cause"], cause, "{cause}: {result}");
        assert_eq!(result["request"]["recorded_now"], true, "{cause}");
        let record = gh.head_record()["request"].clone();
        assert_eq!(record["cause"], cause, "{cause}: {record}");
        let again = ok_result(&gh.review(false, &env));
        assert_eq!(again["request"]["recorded_now"], false, "{cause}: {again}");
        assert_eq!(gh.requests(), 0, "{cause}: {:?}", gh.log());
    }

    // A refresh route outside `copilot` and `overseer`, or an overseer route
    // with no branch or author declared, is refused before any request.
    for policy in [
        "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"junk\"\n",
        "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n",
    ] {
        let gh = Github::review_world();
        gh.policy(policy);
        let out = gh.review(false, &[]);
        assert!(!out.status.success(), "{policy}");
        assert_eq!(reply(&out)["refusal"]["key"], "setting-invalid", "{policy}");
        assert_eq!(gh.requests(), 0, "{policy}: {:?}", gh.log());
    }
}

/// gh's own status line decides a refused request, never a status the
/// server's message quotes: a 500 whose message reads `upstream (HTTP
/// 422)`, which gh 2.103.3 prints as `gh: upstream (HTTP 422) (HTTP 500)`,
/// may have reached GitHub, so the request stands and the next call sends
/// it once more; a 404 followed by gh's scope hint, and a bare `gh: HTTP
/// 404`, are GitHub's refusals and fall back.
#[test]
fn only_ghs_own_status_line_reads_a_request_as_refused() {
    let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
    let mut gh = Github::review_world();
    gh.refused(&post, 500, "upstream (HTTP 422)");
    let lost = ok_result(&gh.review(false, &[]));
    assert_eq!(lost["status"], "unreadable", "{lost}");
    assert_eq!(lost["reason"], "request-review-read-failed", "{lost}");
    assert_eq!(gh.head_record()["request"]["outcome"], "requested");
    gh.answer(&post, json!({}));
    let next = ok_result(&gh.review(false, &[]));
    assert_eq!(next["request"]["outcome"], "requested", "{next}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());

    for (stdout, stderr) in [
        (
            "{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)\ngh: This API operation needs the \"repo\" scope. To request it, run:  gh auth refresh -h github.com -s repo",
        ),
        ("", "gh: HTTP 404"),
    ] {
        let mut gh = Github::review_world();
        gh.replies.insert(
            post.clone(),
            json!({"text": stdout, "stderr": stderr, "exit": 1}),
        );
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(
            result["request"]["outcome"], "fallback",
            "{stderr}: {result}"
        );
        assert_eq!(result["request"]["cause"], "refused", "{stderr}: {result}");
        assert_eq!(gh.requests(), 1, "{stderr}: {:?}", gh.log());
    }
}

/// With `mark_ready`, an open draft is marked ready, the mark recorded
/// under the head before the act and the flag read after, and the request
/// then goes out on the confirmed head.
#[test]
fn a_draft_is_marked_ready_before_its_request() {
    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
        .answer(
            &pull_path(),
            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
        )
        .answer(&format!("pr ready {PR}"), json!({}));
    let result = ok_result(&gh.review(true, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["request"]["outcome"], "requested");
    let log = gh.log();
    let ready = log
        .iter()
        .position(|l| l == &format!("pr ready {PR} --repo {REPO}"));
    let request = log.iter().position(|l| l == REQUEST_LINE);
    assert!(
        ready.is_some() && request.is_some() && ready < request,
        "{log:?}"
    );
    assert_eq!(gh.head_record()["ready"], "done");

    // A push that lands with the mark moves the head: the view after the
    // act names another head, so the call is `pending` with no request and
    // the mark still `marking`, and the next call judges the head that
    // stands.
    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
        .answer(
            &pull_path(),
            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
        );
    gh.replies
        .insert(format!("pr ready {PR}"), json!({"body": {}, "head": NEXT}));
    let result = ok_result(&gh.review(true, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["reason"], format!("ready-head-moved head={NEXT}"));
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    assert_eq!(gh.head_record()["ready"], "marking", "{}", gh.head_record());
}

/// A request outside the pinned forms, a pull request number of zero or a
/// base checkout that is no directory refuses on the keyed line before
/// any read; a closed pull request refuses after the one view.
#[test]
fn an_invalid_review_request_refuses_before_any_read() {
    let gh = Github::review_world();
    for (field, body) in [
        (
            "pr",
            json!({"op": "verify-review", "repo": REPO, "pr": 0, "base_checkout": gh.base()}),
        ),
        (
            "repo",
            json!({"op": "verify-review", "repo": "owner", "pr": PR, "base_checkout": gh.base()}),
        ),
        (
            "base_checkout",
            json!({"op": "verify-review", "repo": REPO, "pr": PR, "base_checkout": gh.dir.path().join("absent")}),
        ),
    ] {
        let out = gh.op(&["--item", "KEN-4687"], body);
        assert_eq!(out.status.code(), Some(1), "{field}");
        assert_eq!(
            reply(&out)["refusal"]["key"],
            "verify-request-invalid",
            "{field}"
        );
        let line = String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            line,
            format!("orch-runtime: verify-request-invalid field={field}")
        );
    }
    assert!(gh.log().is_empty(), "{:?}", gh.log());
    assert!(gh.state().get("pr_review").is_none());

    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        with(review_view("", &[], false), "state", json!("MERGED")),
    );
    let out = gh.review(false, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(reply(&out)["refusal"]["key"], "pr-not-open");
    assert_eq!(gh.log().len(), 1, "{:?}", gh.log());
    assert!(gh.state().get("pr_review").is_none());
}

/// The review settings are read by the verbs that act on them: a value
/// outside its form leaves every other verb running and refuses
/// `verify-review` by key and value, before any read. The hold,
/// `ORCH_COPILOT_HOLD_SECS`, is whole seconds above zero with no sign and
/// no leading zero; the current-head wait refuses it outside that form
/// too, so a zero hold is never read as no hold by the gate or as a wait
/// that expires at once.
#[test]
fn a_review_setting_outside_its_form_refuses_the_verbs_that_read_it() {
    for (key, value) in [
        ("PR_COPILOT_REQUESTS", "junk"),
        ("PR_REVIEW_ON_TIMEOUT", "bogus"),
        ("PR_REVIEW_WAIT_SECS", "soon"),
        ("ORCH_COPILOT_HOLD_SECS", "-1"),
        ("ORCH_COPILOT_HOLD_SECS", "0"),
        ("ORCH_COPILOT_HOLD_SECS", "0600"),
        ("ORCH_COPILOT_HOLD_SECS", "+600"),
    ] {
        let gh = Github::review_world();
        let got = support::isolated()
            .args(["--state-dir", &gh.dir.path().display().to_string()])
            .args(["state", "get", "--item", "KEN-4687", "/tier"])
            .env("PATH", support::tool_path(&[fixtures().as_path()]))
            .env(key, value)
            .current_dir(gh.dir.path())
            .output()
            .unwrap();
        assert_eq!(ok_result(&got)["value"], "standard", "{key}");
        let out = gh.review(false, &[(key, value)]);
        assert_eq!(out.status.code(), Some(1), "{key}");
        assert_eq!(reply(&out)["refusal"]["key"], "setting-invalid", "{key}");
        let line = String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            line,
            format!("orch-runtime: setting-invalid key={key} value={value}")
        );
        assert!(gh.log().is_empty(), "{key}: {:?}", gh.log());
        if key == "ORCH_COPILOT_HOLD_SECS" {
            let out = support::isolated()
                .args(["--state-dir", &gh.dir.path().display().to_string()])
                .args(["copilot-wait", "--repo", REPO, "--pr", &PR.to_string()])
                .env(key, value)
                .env("PATH", support::tool_path(&[fixtures().as_path()]))
                .env("GH_FAKE_LOG", gh.dir.path().join("gh.log"))
                .current_dir(gh.dir.path())
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "the wait: {value}");
            assert_eq!(
                reply(&out)["refusal"]["key"],
                "setting-invalid",
                "the wait: {value}"
            );
            assert!(gh.log().is_empty(), "the wait: {value}: {:?}", gh.log());
        }
    }
}

/// A ready mark GitHub refused stands `marking` under the head, and the
/// call the workflow repeats sends it again under either gate mode: the
/// repeat marks the draft, records it `done` and requests the review. A
/// head first seen without the mark is marked by a later call that asks,
/// and its `draft` fallback gives way to the request.
#[test]
fn a_refused_ready_mark_is_sent_again_and_its_request_follows() {
    let ready = format!("pr ready {PR} --repo {REPO}");
    let marks = |gh: &Github| gh.log().iter().filter(|line| **line == ready).count();
    for (policy, status, requests) in [("enforce", "pending", 1), ("off", "complete", 1)] {
        let mut gh = Github::review_world();
        gh.policy(&format!("[env]\nREVIEW_GATE_MODE = \"{policy}\"\n"));
        gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
            .answer(
                &pull_path(),
                rest_pull(true, "feat", "lane-app[bot]", "Bot"),
            )
            .fail(&format!("pr ready {PR}"));
        let first = ok_result(&gh.review(true, &[]));
        assert_eq!(first["status"], "unreadable", "{policy}: {first}");
        assert_eq!(first["reason"], "ready-failed", "{policy}");
        assert_eq!(gh.head_record()["ready"], "marking", "{policy}");
        gh.answer(&format!("pr ready {PR}"), json!({}));
        let second = ok_result(&gh.review(true, &[]));
        assert_eq!(second["status"], status, "{policy}: {second}");
        assert_eq!(marks(&gh), 2, "{policy}: {:?}", gh.log());
        assert_eq!(gh.head_record()["ready"], "done", "{policy}");
        assert_eq!(gh.requests(), requests, "{policy}: {:?}", gh.log());
        assert_eq!(second["request"]["outcome"], "requested", "{second}");
        if policy == "off" {
            assert_eq!(second["verdict"], "off", "{second}");
        }
    }

    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
        .answer(
            &pull_path(),
            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
        )
        .answer(&format!("pr ready {PR}"), json!({}));
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["request"]["cause"], "draft", "{first}");
    let second = ok_result(&gh.review(true, &[]));
    assert_eq!(marks(&gh), 1, "{:?}", gh.log());
    assert_eq!(second["request"]["outcome"], "requested", "{second}");
    assert_eq!(second["request"]["recorded_now"], true, "{second}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
}

/// The organization's workflow skips a draft and never runs on its ready
/// mark, so under the `off` gate the call that marks a lane's draft ready
/// asks Copilot once and still answers `complete off`: nothing waits on
/// the successful POST. A refusal holds for work it discovers, and owes
/// the lane no notice. A repeated call
/// on the head, `PR_COPILOT_REQUESTS=off` and a pull request already ready
/// send nothing.
#[test]
fn under_the_off_gate_the_calls_own_ready_mark_requests_copilot_once() {
    let ready = format!("pr ready {PR} --repo {REPO}");
    let off = |reply: &Value| {
        assert_eq!(reply["status"], "complete", "{reply}");
        assert_eq!(reply["verdict"], "off", "{reply}");
    };

    // (a) The mark, then the one request, answered at once.
    let mut gh = Github::off_draft();
    let marked = ok_result(&gh.review(true, &[]));
    off(&marked);
    assert_eq!(marked["request"]["outcome"], "requested", "{marked}");
    assert_eq!(marked["request"]["recorded_now"], true, "{marked}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert_eq!(gh.head_record()["ready"], "done");
    let log = gh.log();
    let (mark, request) = (
        log.iter().position(|l| *l == ready),
        log.iter().position(|l| l == REQUEST_LINE),
    );
    assert!(mark.is_some() && mark < request, "{log:?}");

    // (b) A repeated call with the mark on the same head sends nothing,
    // even where Copilot's run ended with no review of the head.
    let acts_path = gh.dir.path().join("replies.acts.json");
    let mut acts: Value = serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
    acts["events"][PR.to_string()][0]["created_at"] = json!("2026-01-29T15:00:00Z");
    fs::write(&acts_path, acts.to_string()).unwrap();
    let ended = with(
        with(
            copilot_check(31, "completed"),
            "conclusion",
            json!("cancelled"),
        ),
        "started_at",
        json!("2026-01-29T15:00:30Z"),
    );
    gh.answer(&check_runs(HEAD, 1), check_runs_page(1, vec![ended]));
    let repeat = ok_result(&gh.review(true, &[]));
    off(&repeat);
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    // (c) With requests off, the mark is made and nothing is sent or
    // recorded.
    let gh = Github::off_draft();
    let quiet = ok_result(&gh.review(true, REQUESTS_OFF));
    off(&quiet);
    assert_eq!(gh.head_record()["ready"], "done");
    assert_eq!(quiet["request"], Value::Null, "{quiet}");
    assert_eq!(gh.head_record()["request"], Value::Null);
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    // (d) A pull request already ready takes its request from the
    // workflow: the call makes no mark and sends nothing.
    let gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
    let open = ok_result(&gh.review(true, &[]));
    off(&open);
    assert_eq!(open["request"], Value::Null, "{open}");
    assert!(!gh.log().contains(&ready), "{:?}", gh.log());
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());

    for in_flight in [false, true] {
        let mut gh = Github::off_draft();
        let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");
        gh.refused(&post, 422, "Validation Failed");
        gh.replies.get_mut(&post).unwrap()["landed"] = json!(in_flight);
        let lane = LaneWorld::new(&gh, true);
        let cli = lane.cli.display().to_string();
        let refused = ok_result(&gh.review_in(&lane.root, true, &[("LANE_MAIL_CLI", &cli)]));
        if in_flight {
            assert_eq!(refused["status"], "pending", "{refused}");
            assert_eq!(key(&refused), "copilot-pending", "{refused}");
            assert_eq!(refused["copilot"]["state"], "pending", "{refused}");
            assert_eq!(refused["request"]["reason"], "existing-run", "{refused}");
        } else {
            off(&refused);
            assert_eq!(refused["request"]["cause"], "refused", "{refused}");
        }
        assert_eq!(refused["notices"], Value::Null, "{refused}");
        assert_eq!(gh.head_record()["notices"], Value::Null);
        assert_eq!(lane.calls(), 0);
        assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    }
}

/// Under the `off` gate the request is owed by the head the gate's own
/// mark made ready, not by the call that made it: a marking call whose
/// read failed leaves it to the next call, which sends it once. A pull
/// request opened ready, whose request the workflow made, has no mark of
/// the gate's and takes no second request, even once Copilot's run ended
/// with no review.
#[test]
fn under_the_off_gate_a_request_the_marking_call_lost_goes_out_on_a_later_call() {
    let mut gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
    gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
        .answer(&format!("pr ready {PR}"), json!({}))
        .fail(&pull_path());
    let lost = ok_result(&gh.review(true, &[]));
    assert_eq!(lost["status"], "unreadable", "{lost}");
    assert_eq!(gh.head_record()["ready"], "done");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    gh.answer(
        &pull_path(),
        rest_pull(true, "feat", "lane-app[bot]", "Bot"),
    );
    let next = ok_result(&gh.review(true, &[]));
    assert_eq!(next["status"], "complete", "{next}");
    assert_eq!(next["request"]["outcome"], "requested", "{next}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    ok_result(&gh.review(false, &[]));
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    let mut gh = Github::review_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"off\"\n");
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let running = ok_result(&gh.review(true, &[]));
    assert_eq!(running["copilot"]["state"], "pending", "{running}");
    let ended = with(
        with(
            copilot_check(31, "completed"),
            "conclusion",
            json!("cancelled"),
        ),
        "started_at",
        json!("2026-01-29T15:00:30Z"),
    );
    gh.answer(&check_runs(HEAD, 1), check_runs_page(1, vec![ended]));
    let later = ok_result(&gh.review(true, &[]));
    assert_eq!(later["status"], "complete", "{later}");
    assert_eq!(later["request"], Value::Null, "{later}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
}

/// A ready mark whose answer was lost, its call killed before or after the
/// mark reached GitHub, stands `marking`: the next call reads the head's
/// draft flag, marks again only where it still reads draft, records `done`
/// either way and releases the `draft` fallback an earlier call recorded,
/// so the request goes out once. The mark that landed is settled by a call
/// that does not ask to mark. A head recorded `done` that a person returns
/// to draft is never marked over.
#[test]
fn a_ready_mark_whose_answer_was_lost_is_settled_by_the_heads_flag_and_its_request_follows() {
    let ready = format!("pr ready {PR} --repo {REPO}");
    let marks = |gh: &Github| gh.log().iter().filter(|line| **line == ready).count();
    for (landed, sent) in [(true, 1), (false, 2)] {
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
            .answer(
                &pull_path(),
                rest_pull(true, "feat", "lane-app[bot]", "Bot"),
            );
        gh.replies.insert(
            format!("pr ready {PR}"),
            json!({"signal": "TERM", "landed": landed}),
        );
        let held = ok_result(&gh.review(false, &[]));
        assert_eq!(held["request"]["cause"], "draft", "{landed}: {held}");
        let lost = ok_result(&gh.review(true, &[]));
        assert_eq!(lost["status"], "unreadable", "{landed}: {lost}");
        assert_eq!(gh.head_record()["ready"], "marking", "{landed}");
        gh.answer(&format!("pr ready {PR}"), json!({}));
        let repeat = ok_result(&gh.review(!landed, &[]));
        assert_eq!(marks(&gh), sent, "{landed}: {:?}", gh.log());
        assert_eq!(gh.head_record()["ready"], "done", "{landed}");
        assert_eq!(
            repeat["request"]["outcome"], "requested",
            "{landed}: {repeat}"
        );
        assert_eq!(
            repeat["request"]["recorded_now"], true,
            "{landed}: {repeat}"
        );
        assert_eq!(gh.requests(), 1, "{landed}: {:?}", gh.log());

        let acts = gh.dir.path().join("replies.acts.json");
        let mut landed_acts: Value = serde_json::from_slice(&fs::read(&acts).unwrap()).unwrap();
        landed_acts.as_object_mut().unwrap().remove("ready");
        fs::write(&acts, landed_acts.to_string()).unwrap();
        ok_result(&gh.review(true, &[]));
        assert_eq!(
            marks(&gh),
            sent,
            "{landed}: a re-drafted head is marked over: {:?}",
            gh.log()
        );
        assert_eq!(gh.head_record()["ready"], "done", "{landed}");
    }
}

/// A draft made ready outside the gate, by a person or a lane's own `gh pr
/// ready`, lapses its `draft` fallback once the view and `pulls/N` both
/// read it ready, and the request goes out once; while the two reads
/// disagree the fallback stands, recorded and notified once.
#[test]
fn a_draft_made_ready_outside_the_gate_lapses_its_draft_fallback_once_both_reads_agree() {
    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
        .answer(
            &pull_path(),
            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
        );
    let held = ok_result(&gh.review(false, &[]));
    assert_eq!(held["request"]["cause"], "draft", "{held}");
    assert_eq!(held["request"]["recorded_now"], true, "{held}");
    gh.answer(&format!("pr view {PR}"), review_view("", &[], false));
    let lagging = ok_result(&gh.review(false, &[]));
    assert_eq!(lagging["request"]["cause"], "draft", "{lagging}");
    assert_eq!(lagging["request"]["recorded_now"], false, "{lagging}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    gh.answer(
        &pull_path(),
        rest_pull(false, "feat", "lane-app[bot]", "Bot"),
    );
    let ready = ok_result(&gh.review(false, &[]));
    assert_eq!(ready["request"]["outcome"], "requested", "{ready}");
    assert_eq!(ready["request"]["recorded_now"], true, "{ready}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());
    assert!(
        !gh.log().iter().any(|line| line.starts_with("pr ready")),
        "{:?}",
        gh.log()
    );
}

/// A head that stood as a `draft` fallback past the review budget gets its
/// period from the request that releases it: the releasing call, whether
/// it marks the draft itself, settles a mark whose answer was lost, or
/// reads a draft made ready outside the gate, answers `pending` with the
/// request out, never a spent period's verdict.
#[test]
fn a_draft_fallback_released_past_the_budget_starts_its_period_with_the_request() {
    for route in ["marked", "lost-mark", "outside"] {
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
            .answer(
                &pull_path(),
                rest_pull(true, "feat", "lane-app[bot]", "Bot"),
            );
        let held = ok_result(&gh.review(false, &[]));
        assert_eq!(held["request"]["cause"], "draft", "{route}: {held}");
        let aged = json!(stamp_ago(1000));
        gh.set_head("at", aged.clone());
        gh.set_head("period_started", aged.clone());
        let released = match route {
            "marked" => {
                gh.answer(&format!("pr ready {PR}"), json!({}));
                ok_result(&gh.review(true, &[]))
            }
            "lost-mark" => {
                gh.replies.insert(
                    format!("pr ready {PR}"),
                    json!({"signal": "TERM", "landed": true}),
                );
                let lost = ok_result(&gh.review(true, &[]));
                assert_eq!(lost["status"], "unreadable", "{lost}");
                gh.answer(&format!("pr ready {PR}"), json!({}));
                ok_result(&gh.review(true, &[]))
            }
            _ => {
                gh.answer(&format!("pr view {PR}"), review_view("", &[], false))
                    .answer(
                        &pull_path(),
                        rest_pull(false, "feat", "lane-app[bot]", "Bot"),
                    );
                ok_result(&gh.review(false, &[]))
            }
        };
        assert_eq!(released["status"], "pending", "{route}: {released}");
        assert_eq!(released["request"]["outcome"], "requested", "{route}");
        assert_eq!(gh.requests(), 1, "{route}: {:?}", gh.log());
        let head = gh.head_record();
        assert_ne!(head["period_started"], aged, "{route}: {head}");
        assert_ne!(head["at"], aged, "{route}: {head}");
    }
}

/// A head held as a `draft` fallback past the review budget takes no spent
/// period's verdict (`proceeded` with no request ever made, or a counted
/// `timeout`) on a call that cannot release it: the head still draft, or
/// the view reading it ready while `pulls/N` still reads draft. Under
/// either timeout answer each such call is `pending` with the draft cause
/// and records no verdict; the call where both reads agree releases it, and
/// its request starts the period.
#[test]
fn a_draft_fallback_past_the_budget_takes_no_period_verdict_until_both_reads_release_it() {
    for on_timeout in ["proceed", "block"] {
        let env = [("PR_REVIEW_ON_TIMEOUT", on_timeout)];
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), review_view("", &[], true))
            .answer(
                &pull_path(),
                rest_pull(true, "feat", "lane-app[bot]", "Bot"),
            );
        let held = ok_result(&gh.review(false, &env));
        assert_eq!(held["request"]["cause"], "draft", "{on_timeout}: {held}");
        let aged = json!(stamp_ago(1000));
        gh.set_head("at", aged.clone());
        gh.set_head("period_started", aged.clone());
        let still_draft = ok_result(&gh.review(false, &env));
        gh.answer(&format!("pr view {PR}"), review_view("", &[], false));
        let lagging = ok_result(&gh.review(false, &env));
        for (call, result) in [("still-draft", &still_draft), ("lagging", &lagging)] {
            assert_eq!(result["status"], "pending", "{on_timeout} {call}: {result}");
            assert_eq!(key(result), "request-fallback", "{on_timeout} {call}");
            assert_eq!(result["request"]["cause"], "draft", "{on_timeout} {call}");
        }
        assert_eq!(gh.requests(), 0, "{on_timeout}: {:?}", gh.log());
        assert!(gh.review_record()["verdict"].is_null(), "{on_timeout}");
        assert_eq!(gh.head_record()["timeouts"], 0, "{on_timeout}");
        gh.answer(
            &pull_path(),
            rest_pull(false, "feat", "lane-app[bot]", "Bot"),
        );
        let released = ok_result(&gh.review(false, &env));
        assert_eq!(released["status"], "pending", "{on_timeout}: {released}");
        // The request it sends is Copilot's work in flight on the head,
        // which holds the new period's answer within the hold.
        assert_eq!(key(&released), "copilot-pending", "{on_timeout}");
        assert_eq!(released["request"]["outcome"], "requested", "{on_timeout}");
        assert_eq!(gh.requests(), 1, "{on_timeout}: {:?}", gh.log());
        assert_ne!(gh.head_record()["period_started"], aged, "{on_timeout}");
    }
}

/// A `copilot-error cause=draft` verdict would route to a fallback notice
/// for a draft that took no request, and a retry claimed apart from the
/// request that releases the head would be a second POST. Within the
/// budget and past it, each call on the draft is `pending` with the draft
/// cause, claims no retry and sends nothing; the call where both reads say
/// ready sends one POST, recorded as the request and as the error answer's
/// retry, and a later call sends nothing more.
#[test]
fn copilot_error_on_a_draft_held_head_waits_for_the_release_whose_one_request_is_its_retry() {
    for aged in [false, true] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], true),
        )
        .answer(
            &pull_path(),
            rest_pull(true, "feat", "lane-app[bot]", "Bot"),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                11,
                "COMMENTED",
                COPILOT_ERROR,
                "2026-01-01T00:05:00Z"
            )]),
        );
        let first = ok_result(&gh.review(false, &[]));
        if aged {
            gh.set_head("at", json!(stamp_ago(1000)));
            gh.set_head("period_started", json!(stamp_ago(1000)));
        }
        let again = ok_result(&gh.review(false, &[]));
        for (call, result) in [("first", &first), ("again", &again)] {
            assert_eq!(result["status"], "pending", "aged={aged} {call}: {result}");
            assert_eq!(key(result), "request-fallback", "aged={aged} {call}");
            assert_eq!(result["request"]["cause"], "draft", "aged={aged} {call}");
        }
        assert_eq!(gh.requests(), 0, "aged={aged}: {:?}", gh.log());
        assert!(gh.review_record()["verdict"].is_null(), "aged={aged}");
        assert!(gh.head_record()["retry"].is_null(), "aged={aged}");
        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], false),
        )
        .answer(
            &pull_path(),
            rest_pull(false, "feat", "lane-app[bot]", "Bot"),
        );
        let released = ok_result(&gh.review(false, &[]));
        assert_eq!(released["status"], "pending", "aged={aged}: {released}");
        assert_eq!(released["request"]["outcome"], "requested", "aged={aged}");
        assert_eq!(gh.requests(), 1, "aged={aged}: {:?}", gh.log());
        let head = gh.head_record();
        assert_eq!(head["retry"]["outcome"], "requested", "aged={aged}: {head}");
        assert_eq!(head["retry"]["review_id"], 11, "aged={aged}: {head}");
        let later = ok_result(&gh.review(false, &[]));
        assert_eq!(later["status"], "pending", "aged={aged}: {later}");
        assert_eq!(gh.requests(), 1, "aged={aged}: {:?}", gh.log());
    }

    // The retry's claim and its resend wait on the head's eligibility as the
    // request's do: on a head the call keeps as a draft, or one the refresh
    // policy newly names its refresh head, neither is claimed nor sent and
    // neither is spent; the call where the head is eligible again sends it,
    // and that call's own hold reads the retry it sent: `copilot-pending`.
    let enforce = "[env]\nREVIEW_GATE_MODE = \"enforce\"\n";
    let refresh = "[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_BRANCH = \"feat\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n";
    let commented = |draft: bool| review_view("", &[(COPILOT, "COMMENTED")], draft);
    for (route, cause) in [
        ("claim", "draft"),
        ("claim", "refresh"),
        ("resend", "draft"),
        ("resend", "refresh"),
    ] {
        let case = format!("{route} on {cause}");
        let mut gh = Github::review_world();
        let error_at = if route == "claim" {
            "2026-01-29T15:20:00Z"
        } else {
            "2026-01-01T00:05:00Z"
        };
        let error = json!([copilot_review(11, "COMMENTED", COPILOT_ERROR, error_at)]);
        if route == "resend" {
            gh.answer(&format!("pr view {PR}"), commented(false))
                .answer(&reviews_path(), error.clone());
        }
        let first = ok_result(&gh.review(false, &[]));
        assert_eq!(first["request"]["outcome"], "requested", "{case}: {first}");
        assert_eq!(gh.requests(), 1, "{case}: {:?}", gh.log());
        // GitHub's record of the first POST: its request event before the
        // error answer, and the check it drew completed after it.
        let acts_path = gh.dir.path().join("replies.acts.json");
        let mut acts: Value =
            serde_json::from_str(&fs::read_to_string(&acts_path).unwrap()).unwrap();
        acts["events"][PR.to_string()][0]["created_at"] = json!(if route == "claim" {
            "2026-01-29T15:00:00Z"
        } else {
            "2025-12-31T00:00:00Z"
        });
        fs::write(&acts_path, acts.to_string()).unwrap();
        gh.answer(
            &check_runs(HEAD, 1),
            check_runs_page(1, vec![copilot_check(31, "completed")]),
        )
        .answer(&format!("pr view {PR}"), commented(false))
        .answer(&reviews_path(), error.clone());
        let standing = gh.head_record()["retry"].clone();
        match cause {
            "draft" => {
                gh.answer(&format!("pr view {PR}"), commented(true)).answer(
                    &pull_path(),
                    rest_pull(true, "feat", "lane-app[bot]", "Bot"),
                );
            }
            _ => gh.policy(refresh),
        }
        let held = ok_result(&gh.review(false, &[]));
        assert_eq!(gh.requests(), 1, "{case}: sent: {held}");
        assert_eq!(gh.head_record()["retry"], standing, "{case}: spent: {held}");
        gh.answer(&format!("pr view {PR}"), commented(false))
            .answer(
                &pull_path(),
                rest_pull(false, "feat", "lane-app[bot]", "Bot"),
            );
        gh.policy(enforce);
        let sent = ok_result(&gh.review(false, &[]));
        assert_eq!(gh.requests(), 2, "{case}: {:?}", gh.log());
        assert_eq!(sent["status"], "pending", "{case}: {sent}");
        assert_eq!(key(&sent), "copilot-pending", "{case}: {sent}");
        let retry = gh.head_record()["retry"].clone();
        assert_eq!(retry["review_id"], 11, "{case}: {retry}");
        assert_eq!(retry["outcome"], "requested", "{case}: {retry}");
        if route == "resend" {
            assert_eq!(retry["resent"], true, "{case}: {retry}");
        }
        ok_result(&gh.review(false, &[]));
        assert_eq!(gh.requests(), 2, "{case}: {:?}", gh.log());
    }
}

/// A POST that ended with no exit status, as a call killed or timed out
/// leaves it, may or may not have reached GitHub: the request stands
/// `requested`, and the next call reads GitHub's record of it. With no sign
/// of it (no Copilot work, no request event since the head's record, no
/// review on the head) the request is sent once more under its `resent`
/// mark; a request GitHub recorded is never sent again, and a second miss
/// falls back `unconfirmed`, written on that call so the fallback notice
/// goes out. The error retry reads the same way, and its second miss is
/// the `copilot-error` verdict.
#[test]
fn a_request_whose_answer_was_lost_is_sent_once_more_then_falls_back_unconfirmed() {
    let post = format!("POST repos/{REPO}/pulls/{PR}/requested_reviewers");

    // The resend lands, and GitHub's record of it stands from then on.
    let mut gh = Github::review_world();
    gh.killed(&post);
    let first = ok_result(&gh.review(false, &[]));
    assert_eq!(first["status"], "unreadable", "{first}");
    assert_eq!(first["reason"], "request-review-read-failed");
    assert_eq!(gh.head_record()["request"]["outcome"], "requested");
    gh.answer(&post, json!({}));
    let second = ok_result(&gh.review(false, &[]));
    assert_eq!(second["status"], "pending", "{second}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    assert_eq!(gh.head_record()["request"]["resent"], true);
    let third = ok_result(&gh.review(false, &[]));
    assert_eq!(third["request"]["outcome"], "requested", "{third}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());

    // The resend is lost too: the request falls back once.
    let mut gh = Github::review_world();
    gh.killed(&post);
    for _ in 0..2 {
        let lost = ok_result(&gh.review(false, &[]));
        assert_eq!(lost["status"], "unreadable", "{lost}");
    }
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    let third = ok_result(&gh.review(false, &[]));
    assert_eq!(third["request"]["outcome"], "fallback", "{third}");
    assert_eq!(third["request"]["cause"], "unconfirmed");
    assert_eq!(third["request"]["recorded_now"], true);
    let fourth = ok_result(&gh.review(false, &[]));
    assert_eq!(fourth["request"]["recorded_now"], false, "{fourth}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());

    // A POST whose transport failed, or that GitHub answered with a 5xx,
    // has no answer from GitHub on the request and is no refusal: the
    // request stands, and the next call finds it landed or sends it once
    // more.
    for (landed, sent, server_error) in [(true, 1, false), (false, 2, false), (false, 2, true)] {
        let mut gh = Github::review_world();
        if server_error {
            gh.refused(&post, 502, "Bad Gateway");
        } else {
            gh.unreachable(&post, landed);
        }
        let lost = ok_result(&gh.review(false, &[]));
        assert_eq!(lost["status"], "unreadable", "{landed}: {lost}");
        assert_eq!(lost["reason"], "request-review-read-failed", "{landed}");
        assert_eq!(
            gh.head_record()["request"]["outcome"],
            "requested",
            "{landed}"
        );
        gh.answer(&post, json!({}));
        let next = ok_result(&gh.review(false, &[]));
        assert_eq!(next["status"], "pending", "{landed}: {next}");
        assert_eq!(next["request"]["outcome"], "requested", "{landed}: {next}");
        assert_eq!(gh.requests(), sent, "{landed}: {:?}", gh.log());
        assert_eq!(
            gh.head_record()["request"]["resent"] == json!(true),
            !landed,
            "{landed}: {}",
            gh.head_record()
        );
    }

    // A request event from before the head's record, made on the head
    // before it, is no sign of this head's request, though the head's
    // commit is dated earlier still.
    let mut gh = Github::review_world();
    gh.answer(
        &timeline_path(),
        json!([
            {"event": "committed", "sha": HEAD, "committer": {"date": "2026-01-01T00:00:00Z"}},
            {"event": "review_requested", "id": 72, "created_at": "2026-01-01T00:05:00Z", "requested_reviewer": {"login": "Copilot"}},
            {"event": "reviewed", "submitted_at": "2026-01-01T00:06:00Z", "user": {"login": COPILOT_REST}}
        ]),
    )
    .killed(&post);
    let lost = ok_result(&gh.review(false, &[]));
    assert_eq!(lost["status"], "unreadable", "{lost}");
    gh.answer(&post, json!({}));
    let resent = ok_result(&gh.review(false, &[]));
    assert_eq!(resent["status"], "pending", "{resent}");
    assert_eq!(gh.requests(), 2, "{:?}", gh.log());
    assert_eq!(gh.head_record()["request"]["resent"], true);

    // The error retry: Copilot answered the first request with its error,
    // so a request event older than the error is no sign of the retry.
    for lands in [true, false] {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(11, "COMMENTED", COPILOT_ERROR, "2026-01-01T00:05:00Z")]),
        )
        .answer(
            &timeline_path(),
            json!([
                {"event": "review_requested", "id": 70, "created_at": "2026-01-01T00:00:00Z", "requested_reviewer": {"login": "Copilot"}},
                {"event": "reviewed", "submitted_at": "2026-01-01T00:05:00Z", "user": {"login": COPILOT_REST}}
            ]),
        )
        .killed(&post);
        let first = ok_result(&gh.review(false, &[]));
        assert_eq!(first["status"], "unreadable", "{lands}: {first}");
        assert_eq!(gh.head_record()["retry"]["outcome"], "requested");
        if lands {
            gh.answer(&post, json!({}));
        }
        let second = ok_result(&gh.review(false, &[]));
        assert_eq!(gh.requests(), 2, "{lands}: {:?}", gh.log());
        assert_eq!(gh.head_record()["retry"]["resent"], true, "{lands}");
        let third = ok_result(&gh.review(false, &[]));
        assert_eq!(gh.requests(), 2, "{lands}: {:?}", gh.log());
        if lands {
            assert_eq!(second["status"], "pending", "{second}");
            assert_eq!(third["status"], "pending", "{third}");
        } else {
            assert_eq!(third["verdict"], "copilot-error", "{third}");
            assert_eq!(third["reason"], "copilot-error cause=unconfirmed");
            assert_eq!(gh.head_record()["retry"]["outcome"], "fallback");
        }
    }
}

/// An error answer's retry is decided with the request: a request the
/// policy held back holds the retry back, answering `copilot-error` with
/// its cause once; and Copilot's work already in flight stands for the
/// retry. Neither is requested again.
#[test]
fn an_error_retry_in_flight_or_held_back_is_not_requested_again() {
    let error_world = || {
        let mut gh = Github::review_world();
        gh.answer(
            &format!("pr view {PR}"),
            review_view("", &[(COPILOT, "COMMENTED")], false),
        )
        .answer(
            &reviews_path(),
            json!([copilot_review(
                11,
                "COMMENTED",
                COPILOT_ERROR,
                "2026-01-01T00:05:00Z"
            )]),
        );
        gh
    };

    let mut gh = error_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "queued")]),
    );
    for _ in 0..2 {
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["status"], "pending", "{result}");
        assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    }
    assert_eq!(gh.head_record()["retry"]["outcome"], "existing");
    assert_eq!(gh.head_record()["retry"]["review_id"], 11);

    let gh = error_world();
    gh.policy("[env]\nREVIEW_GATE_MODE = \"enforce\"\nREVIEW_GATE_REFRESH_REVIEW = \"overseer\"\nREVIEW_GATE_REFRESH_BRANCH = \"feat\"\nREVIEW_GATE_REFRESH_AUTHOR = \"lane-app[bot]\"\n");
    let held = ok_result(&gh.review(false, &[]));
    assert_eq!(held["verdict"], "copilot-error", "{held}");
    assert_eq!(held["reason"], "copilot-error cause=refresh");
    let again = ok_result(&gh.review(false, &[]));
    assert_eq!(again["status"], "pending", "{again}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
}

/// Copilot's work in flight within its hold keeps every verdict that
/// permits a merge `pending`: an approval while Copilot's check runs is
/// recorded only once the hold is spent, and a review period shorter than
/// the hold proceeds only once the hold is spent too.
#[test]
fn copilot_work_in_flight_holds_a_verdict_that_permits_a_merge() {
    let mut gh = Github::review_world();
    gh.answer(
        &format!("pr view {PR}"),
        review_view("APPROVED", &[("colleague", "APPROVED")], false),
    )
    .answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let held = ok_result(&gh.review(false, &[]));
    assert_eq!(held["status"], "pending", "{held}");
    assert_eq!(held["copilot"]["state"], "pending");
    assert!(
        gh.review_record()["verdict"].is_null(),
        "{}",
        gh.review_record()
    );
    gh.set_head("at", json!(stamp_ago(601)));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["verdict"], "approved", "{result}");

    let mut gh = Github::review_world();
    gh.answer(
        &check_runs(HEAD, 1),
        check_runs_page(1, vec![copilot_check(31, "in_progress")]),
    );
    let short = &[("PR_REVIEW_WAIT_SECS", "300")];
    let first = ok_result(&gh.review(false, short));
    assert_eq!(first["status"], "pending", "{first}");
    gh.set_head("at", json!(stamp_ago(301)));
    gh.set_head("period_started", json!(stamp_ago(301)));
    let held = ok_result(&gh.review(false, short));
    assert_eq!(held["status"], "pending", "{held}");
    assert_eq!(held["copilot"]["state"], "pending");
    gh.set_head("at", json!(stamp_ago(601)));
    let result = ok_result(&gh.review(false, short));
    assert_eq!(result["verdict"], "proceeded", "{result}");
}

/// The review-thread walk counts every page and refuses what it cannot
/// verify: an unresolved thread on a later page holds the head at
/// `comments`; a partial reply (an `errors` array beside data), a null
/// thread set, a next page with no cursor or one that does not advance,
/// and a failed query are each `unreadable` with no verdict and nothing
/// recorded, never an approval on the pages that could be read. A cursor
/// that repeats is refused on the page that repeats it, not after the page
/// bound.
#[test]
fn a_thread_on_a_later_page_holds_the_head_and_an_unverifiable_page_never_approves() {
    let approved = || review_view("APPROVED", &[("colleague", "APPROVED")], false);
    let paged = |unresolved: usize, cursor: Value| {
        let mut page = threads_page(unresolved);
        page["data"]["repository"]["pullRequest"]["reviewThreads"]["pageInfo"] =
            json!({"hasNextPage": true, "endCursor": cursor});
        page
    };
    let second = format!("{THREADS}page2");
    let thread_reads = |gh: &Github| gh.log().iter().filter(|l| l.contains("number=7")).count();

    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved())
        .answer(THREADS, paged(0, json!("page2")))
        .answer(&second, threads_page(1));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "comments", "{result}");
    assert_eq!(result["unresolved_count"], 1, "{result}");
    assert_eq!(gh.review_record()["verdict"]["verdict"], "comments");
    assert_eq!(thread_reads(&gh), 2, "{:?}", gh.log());

    struct Row {
        name: &'static str,
        first: Value,
        second: Option<Value>,
        reads: usize,
    }
    let rows = [
        Row {
            name: "a partial reply carrying errors, printed with gh's nonzero exit",
            first: {
                let mut page = threads_page(0);
                page["errors"] = json!([{"message": "an unread page"}]);
                page
            },
            second: None,
            reads: 1,
        },
        Row {
            name: "a null thread set",
            first: json!({"data": {"repository": {"pullRequest": {"reviewThreads": null}}}}),
            second: None,
            reads: 1,
        },
        Row {
            name: "a next page with an empty cursor",
            first: paged(0, json!("")),
            second: None,
            reads: 1,
        },
        Row {
            name: "a next page with a null cursor",
            first: paged(0, Value::Null),
            second: None,
            reads: 1,
        },
        Row {
            name: "a cursor that does not advance",
            first: paged(0, json!("page2")),
            second: Some(paged(1, json!("page2"))),
            reads: 2,
        },
    ];
    for row in rows {
        let mut gh = Github::review_world();
        gh.answer(&format!("pr view {PR}"), approved())
            .answer(THREADS, row.first);
        if let Some(page) = row.second {
            gh.answer(&second, page);
        }
        let result = ok_result(&gh.review(false, &[]));
        assert_eq!(result["status"], "unreadable", "{}: {result}", row.name);
        assert!(result["verdict"].is_null(), "{}: {result}", row.name);
        assert!(gh.review_record()["verdict"].is_null(), "{}", row.name);
        assert_eq!(thread_reads(&gh), row.reads, "{}: {:?}", row.name, gh.log());
    }

    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved())
        .fail(THREADS);
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "unreadable", "{result}");
    assert!(
        result["verdict"].is_null() && gh.review_record()["verdict"].is_null(),
        "{result}"
    );
}

/// The request is made on the head the view read: a `pulls/N` read that
/// names another head is `pending` with `head-moved`, no request sent and
/// nothing claimed, so the next call judges the head that stands rather
/// than asking Copilot for a review of one it has not read.
#[test]
fn a_head_that_moved_between_the_view_and_the_pull_read_is_pending_with_no_request() {
    let mut gh = Github::review_world();
    gh.answer(
        &pull_path(),
        json!({"number": PR, "state": "open", "title": "the reviewed change", "body": null, "draft": false, "merged_at": null, "merge_commit_sha": null, "author_association": "NONE", "head": {"sha": NEXT, "ref": "feat", "repo": null}, "base": {"ref": BASE, "sha": "0123456789abcdef0123456789abcdef01234567"}, "user": {"login": "lane-app[bot]", "type": "Bot"}}),
    );
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert!(
        result["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("head-moved head=")),
        "{result}"
    );
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    assert!(
        gh.head_record()["request"].is_null(),
        "{}",
        gh.head_record()
    );

    // The `pulls/N` read failing is unreadable: no request goes out on a
    // head one read alone named.
    let mut gh = Github::review_world();
    gh.fail(&pull_path());
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "unreadable", "{result}");
    assert_eq!(result["reason"], "pull-read-failed");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
    assert!(
        gh.head_record()["request"].is_null(),
        "{}",
        gh.head_record()
    );
}

/// The reviews and the timeline are read to their last page: the head's
/// arrival on a later timeline page still binds the reviews, so an
/// approval re-pointed to the head carries no verdict, and an approval on
/// a later reviews page is still the head's.
#[test]
fn the_reviews_and_the_timeline_are_read_past_their_first_page() {
    let filler_events: Vec<Value> = (0..100)
        .map(|i| json!({"event": "labeled", "id": 1000 + i, "created_at": "2025-12-31T00:00:00Z"}))
        .collect();
    let filler_reviews: Vec<Value> = (0..100)
        .map(|i| json!({"id": 100 + i, "user": {"login": "colleague", "type": "User"}, "body": "Noted.", "state": "COMMENTED", "commit_id": HEAD, "submitted_at": "2025-12-31T00:00:00Z"}))
        .collect();
    let committed =
        json!({"event": "committed", "sha": HEAD, "committer": {"date": "2026-01-02T00:00:00Z"}});
    let timeline = |n: usize| page(&format!("repos/{REPO}/issues/{PR}/timeline"), n);
    let reviews = |n: usize| page(&format!("repos/{REPO}/pulls/{PR}/reviews"), n);
    let approved = || review_view("APPROVED", &[(COPILOT, "APPROVED")], false);

    // An approval submitted before the head's arrival on the timeline's
    // second page is re-pointed: no verdict, the request goes out.
    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved())
        .answer(
            &reviews(1),
            json!([copilot_review(
                5,
                "APPROVED",
                "Looks good.",
                "2026-01-01T00:00:00Z"
            )]),
        )
        .answer(&timeline(1), json!(filler_events))
        .answer(&timeline(2), json!([committed]));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "pending", "{result}");
    assert_eq!(result["review_decision"], "REVIEW_REQUIRED", "{result}");
    assert_eq!(gh.requests(), 1, "{:?}", gh.log());

    // An approval on the reviews' second page, after the head arrived, is
    // the head's.
    let mut gh = Github::review_world();
    gh.answer(&format!("pr view {PR}"), approved())
        .answer(&reviews(1), json!(filler_reviews))
        .answer(
            &reviews(2),
            json!([copilot_review(
                5,
                "APPROVED",
                "Looks good.",
                "2026-01-03T00:00:00Z"
            )]),
        )
        .answer(&timeline(1), json!([committed]));
    let result = ok_result(&gh.review(false, &[]));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["verdict"], "approved", "{result}");
    assert_eq!(gh.requests(), 0, "{:?}", gh.log());
}
