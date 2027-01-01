//! `record-push`, `prune-round` and `record-qa-decision` through the built
//! binary. Each row builds a real repository with a bare origin and a lane
//! worktree the worktree skill's own `create` made, and runs the worktree
//! skill's real `push` and `cleanup` and the mailbox's real `lane-mail`; only
//! git's network transport, `df` and the lease holder are planted, each as
//! the row names. Item records are written as the store writes them.

// Inputs: skills/worktree/scripts/,
// .agents/skills/worktree/scripts/
#![allow(
    clippy::disallowed_methods,
    reason = "the process rows build fixture repositories and run the binary and its programs"
)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};
use support::{isolated, program, stderr, tool_path, write_executable};

fn skills() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn worktree_cli() -> PathBuf {
    skills().join("worktree/scripts/worktree")
}

/// `git -C dir args` under isolation: its stdout, the row failing where git
/// fails.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = program("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        stderr(&out)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// The clone's rendered skill `name` installed in the checkout `dir`.
fn link_skill(dir: &Path, name: &str) {
    let install = dir.join(".agents/skills");
    fs::create_dir_all(&install).unwrap();
    std::os::unix::fs::symlink(
        skills().join("../.agents/skills").join(name),
        install.join(name),
    )
    .unwrap();
}

fn commit(dir: &Path, file: &str, text: &str, message: &str) -> String {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-qm", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A main checkout on `main` with a bare origin, a lane worktree for `item`
/// made by the worktree skill's `create` on `ken-1`, one commit on it.
struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    main: PathBuf,
    wt: PathBuf,
    state: PathBuf,
    item: String,
    /// The settings file's `[env]` pairs: the worktree skill reads the
    /// file, the runtime under `--no-private-env` its environment.
    env: Vec<(String, String)>,
}

impl Repo {
    fn new(item: &str, settings: &str) -> Repo {
        Self::with_clone(item, settings, false)
    }

    fn with_clone(item: &str, settings: &str, partial: bool) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        // gh's answer for a branch with no open pull request: nothing, exit 0.
        write_executable(
            &bin.join("gh"),
            "#!/bin/sh\nif [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\nprintf 'gh: no fixture answers: %s\\n' \"$*\" >&2\nexit 4\n",
        );
        let origin = root.join("origin.git");
        let main = root.join("main");
        fs::create_dir_all(&main).unwrap();
        git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
        git(&main, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
            ("commit.gpgsign", "false"),
        ] {
            git(&main, &["config", k, v]);
        }
        fs::write(
            main.join("kendex.settings.toml"),
            format!("[env]\nWORKTREE_DEFAULT_BRANCH = \"main\"\nWORKTREE_BASE_DIR = \"../trees\"\n{settings}"),
        )
        .unwrap();
        // `.agents` without a slash: a row's install is a link, not a
        // directory, and an untracked link would dirty the checkout.
        fs::write(main.join(".gitignore"), "tmp/\n.agents\n").unwrap();
        fs::write(main.join("base"), "base\n").unwrap();
        // The classifier the micro tier check reads measures a range only
        // over a base that holds the generated-file inventory.
        fs::write(
            main.join(".kendex-generated.json"),
            "[\".kendex-generated.json\"]\n",
        )
        .unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "base"]);
        git(
            &main,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&main, &["push", "-qu", "origin", "main"]);
        if partial {
            git(&origin, &["config", "uploadpack.allowFilter", "true"]);
            fs::rename(&main, root.join("seed")).unwrap();
            git(
                &root,
                &[
                    "clone",
                    "-q",
                    "--filter=blob:none",
                    "--branch",
                    "main",
                    &format!("file://{}", origin.display()),
                    "main",
                ],
            );
        }
        let out = program(worktree_cli())
            .args(["create", item])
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
        fs::create_dir_all(wt.join("tmp")).unwrap();
        commit(&wt, "feature", "feature\n", "feature");
        // The github package every orch install requires: a branch
        // publication reads the base it lands on through its resolver.
        for dir in [&main, &wt] {
            link_skill(dir, "github");
        }
        let state = root.join("state");
        fs::create_dir_all(&state).unwrap();
        let env = settings
            .lines()
            .filter_map(|l| l.split_once(" = "))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_matches('"').to_owned()))
            .collect();
        Repo {
            _dir: dir,
            root,
            main,
            wt,
            state,
            item: item.to_owned(),
            env,
        }
    }

    /// The orch install a validation run and the tier check read, the
    /// clone's rendered one, in both checkouts.
    fn link_agents(&self) {
        for dir in [&self.main, &self.wt] {
            for entry in fs::read_dir(skills().join("../.agents/skills")).unwrap() {
                let name = entry.unwrap().file_name();
                let name = name.to_str().unwrap();
                if fs::symlink_metadata(dir.join(".agents/skills").join(name)).is_err() {
                    link_skill(dir, name);
                }
            }
        }
    }

    fn head(&self) -> String {
        git(&self.wt, &["rev-parse", "HEAD"])
    }

    /// The commit-message gate the commit chain installs, commit-guards'
    /// own, as the repository's commit-msg hook: every commit after this,
    /// the fold's among them, passes it or is refused.
    fn arm_gate(&self) {
        write_executable(
            &self.main.join(".git/hooks/commit-msg"),
            format!(
                "#!/bin/sh\nexec '{}' \"$1\"\n",
                skills().join("commit-guards/scripts/commit-msg").display()
            ),
        );
    }

    fn message(&self) -> String {
        git(&self.wt, &["log", "-1", "--format=%B"])
    }

    fn record_path(&self, item: &str) -> PathBuf {
        support::item_record(&self.state, item)
    }

    /// The item's record as the store writes it, with `extra` merged in.
    fn record(&self, extra: Value) {
        let mut doc = json!({
            "issue_id": self.item,
            "worktree": self.wt.display().to_string(),
            "branch": "ken-1",
        });
        for (k, v) in extra.as_object().unwrap() {
            doc[k] = v.clone();
        }
        fs::write(self.record_path(&self.item), doc.to_string()).unwrap();
    }

    fn read(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.record_path(&self.item)).unwrap()).unwrap()
    }

    /// The base moved on origin: a commit on main, pushed.
    fn advance(&self, file: &str) -> String {
        let sha = commit(&self.main, file, &format!("{file}\n"), file);
        git(&self.main, &["push", "-q", "origin", "main"]);
        sha
    }

    fn map(&self) -> PathBuf {
        let path = git(&self.wt, &["rev-parse", "--git-path", "kendex-rebase-map"]);
        let path = PathBuf::from(path);
        if path.is_absolute() {
            path
        } else {
            self.wt.join(path)
        }
    }

    fn remote(&self, branch: &str) -> String {
        git(
            &self.main,
            &["ls-remote", "origin", &format!("refs/heads/{branch}")],
        )
        .split('\t')
        .next()
        .unwrap_or("")
        .to_owned()
    }

    fn op_env(&self, item: &str, request: &Value, env: &[(&str, &str)]) -> Output {
        self.op_env_at(&self.main, item, request, env)
    }

    fn op_env_at(&self, cwd: &Path, item: &str, request: &Value, env: &[(&str, &str)]) -> Output {
        self.op_command_at(cwd, item, request)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn op_command_at(&self, cwd: &Path, item: &str, request: &Value) -> std::process::Command {
        let file = self.root.join("request.json");
        fs::write(&file, request.to_string()).unwrap();
        let mut command = isolated();
        command
            .args(["--state-dir", self.state.to_str().unwrap()])
            .args(["op", "--item", item, "--request", file.to_str().unwrap()])
            .env("WORKTREE_CLI", worktree_cli())
            .env("PATH", tool_path(&[&self.root.join("bin")]))
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .current_dir(cwd);
        command
    }

    fn op(&self, request: Value) -> Output {
        self.op_env(&self.item, &request, &[])
    }

    /// `request` as an installed publisher in `cwd` sends it: the runtime
    /// reads settings files (no `--no-private-env`, no declaration in its
    /// environment beyond `env`).
    fn op_installed(&self, cwd: &Path, request: &Value, env: &[(&str, &str)]) -> Output {
        let file = self.root.join("request.json");
        fs::write(&file, request.to_string()).unwrap();
        program(support::binary())
            .args(["--state-dir", self.state.to_str().unwrap()])
            .args([
                "op",
                "--item",
                &self.item,
                "--request",
                file.to_str().unwrap(),
            ])
            .env("WORKTREE_CLI", worktree_cli())
            .env("PATH", tool_path(&[&self.root.join("bin")]))
            .env("XDG_RUNTIME_DIR", support::isolated_runtime())
            .envs(env.iter().copied())
            .current_dir(cwd)
            .output()
            .unwrap()
    }

    fn push(&self, mode: &str) -> Output {
        self.op(json!({"op": "record-push", "mode": mode, "worktree": self.wt}))
    }

    fn retry(&self, id: &Value, env: &[(&str, &str)]) -> Output {
        self.op_env(
            &self.item,
            &json!({
                "op": "record-push", "mode": "retry", "worktree": self.wt, "attempt_id": id,
            }),
            env,
        )
    }

    fn retry_in_lane(&self, id: &Value, env: &[(&str, &str)]) -> Output {
        let mut env = env.to_vec();
        env.extend([
            (agent_runtime::confine::CONFINED_VAR, "1"),
            ("KENDEX_LANE_ORIGIN", self.wt.to_str().unwrap()),
        ]);
        self.op_env_at(
            &self.wt,
            &self.item,
            &json!({
                "op":"record-push", "mode":"retry", "worktree":self.wt, "attempt_id":id,
            }),
            &env,
        )
    }

    /// A `git` ahead of the real one whose `push` the row decides: `fail`
    /// refuses the transport as an unreachable remote does, `kill` ends the
    /// worktree skill's process with a signal so the push's answer is lost.
    /// `land-and-kill` and `land-and-fail` first let Git publish. The latter
    /// exits numerically and leaves the remote unreadable until the retry.
    fn planted_git(&self, behaviour: &str) -> String {
        let bin = self.root.join(format!("bin-{behaviour}"));
        fs::create_dir_all(&bin).unwrap();
        let real = String::from_utf8_lossy(
            &program("sh")
                .args(["-c", "command -v git"])
                .output()
                .unwrap()
                .stdout,
        )
        .trim()
        .to_owned();
        // No `--`: dash's `kill` reads it as a process number and refuses.
        let kill = "pg=$(ps -o pgid= -p $$ | tr -d ' '); kill -KILL -$pg; exit 128";
        let act = match behaviour {
            "fail" => "printf 'fatal: fixture transport down\\n' >&2; exit 128".to_owned(),
            "kill" | "kill-preparing" => kill.to_owned(),
            "land-and-kill" => format!("'{real}' \"$@\" || exit $?; {kill}"),
            "land-and-fail" => format!("'{real}' \"$@\" || exit $?; exit 128"),
            "read-fail" | "hold-status-fail" => "exit 128".to_owned(),
            "trial-fail" => {
                "printf 'fatal: refusing to merge unrelated histories\n' >&2; exit 128".to_owned()
            }
            _ => unreachable!(),
        };
        let unread = if matches!(behaviour, "land-and-fail" | "read-fail") {
            "[ \"$a\" != ls-remote ] || exit 128;"
        } else {
            ""
        };
        let operation = match behaviour {
            "kill-preparing" => "fetch",
            "hold-status-fail" => "--no-optional-locks",
            "trial-fail" => "merge-tree",
            _ => "push",
        };
        write_executable(
            &bin.join("git"),
            format!(
                "#!/bin/sh\nif [ -e '{flag}' ]; then\nfor a in \"$@\"; do {unread} if [ \"$a\" = push ]; then echo push >> '{calls}'; fi; if [ \"$a\" = {operation} ]; then {act}; fi; done\nfi\nexec '{real}' \"$@\"\n",
                flag = self.root.join(format!("{behaviour}.on")).display(),
                calls = self.root.join("push.calls").display(),
            ),
        );
        fs::write(self.root.join(format!("{behaviour}.on")), "").unwrap();
        tool_path(&[&bin, &self.root.join("bin")])
    }

    fn lift(&self, behaviour: &str) {
        fs::remove_file(self.root.join(format!("{behaviour}.on"))).unwrap();
    }
}

fn result(out: &Output) -> Value {
    let reply = support::reply(out);
    assert!(reply["ok"].as_bool().unwrap(), "refused: {}", stderr(out));
    reply["result"].clone()
}

/// The keyed first line of a refusal: `orch-runtime: <key> ...`.
fn refusal(out: &Output) -> String {
    assert!(
        !out.status.success(),
        "answered: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    stderr(out).lines().next().unwrap_or("").to_owned()
}

fn exit(out: &Output) -> Option<i32> {
    out.status.code()
}

mod numbered_branch {
    use super::*;

    #[test]
    fn publication_matches_the_numbered_pull_requests_live_head() {
        let native_git = program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(native_git.status.success());
        let native_git = agent_runtime::host::stdout_text(&native_git);
        for (row, head_repo, head_branch, cause) in [
            ("linked", Some("O/R"), "ken-1", None),
            ("main", Some("o/r"), "ken-1", None),
            ("enterprise", Some("o/r"), "ken-1", None),
            ("foreign-token", Some("o/r"), "ken-1", None),
            (
                "fork",
                Some("fork/r"),
                "ken-1",
                Some("pr-head-repo-mismatch"),
            ),
            ("deleted", None, "ken-1", Some("pr-head-repo-missing")),
            (
                "unavailable",
                Some("o/r"),
                "ken-1",
                Some("pull-read-failed"),
            ),
            (
                "wrong-branch",
                Some("o/r"),
                "ken-2",
                Some("pr-branch-mismatch"),
            ),
            (
                "push-url",
                Some("o/r"),
                "ken-1",
                Some("push-destination-mismatch"),
            ),
            (
                "push-host",
                Some("o/r"),
                "ken-1",
                Some("push-destination-mismatch"),
            ),
            (
                "remote-helper",
                Some("o/r"),
                "ken-1",
                Some("push-numbered-pr-transport-untrusted:"),
            ),
        ] {
            let repo = Repo::new("KEN-1", "");
            let host = if matches!(row, "enterprise" | "foreign-token") {
                "github.example"
            } else {
                "github.com"
            };
            let url = format!("https://{host}/o/r.git");
            let other = if row == "push-host" {
                "https://github.example/o/r.git".to_owned()
            } else {
                format!("https://{host}/o/other.git")
            };
            let worktree = if row == "main" {
                git(&repo.wt, &["switch", "--detach"]);
                git(&repo.main, &["switch", "ken-1"]);
                repo.record(json!({"worktree": repo.main}));
                &repo.main
            } else {
                &repo.wt
            };
            let landed = git(worktree, &["rev-parse", "HEAD"]);
            let previous = git(worktree, &["rev-parse", "HEAD^"]);
            let origin = repo.root.join("origin.git");
            git(&origin, &["update-ref", "refs/heads/ken-1", &previous]);
            let bin = repo.root.join("bin");
            git(&repo.main, &["remote", "set-url", "origin", &url]);
            if row == "linked" {
                fs::write(
                    repo.main.join(".env.local"),
                    "GH_TOKEN=fixture-publisher-token\n",
                )
                .unwrap();
                let candidate_github = repo.wt.join(".agents/skills/github");
                fs::remove_file(&candidate_github).unwrap();
                fs::create_dir_all(candidate_github.join("scripts/lib")).unwrap();
                fs::write(candidate_github.join("scripts/lib/gh-repo.sh"), "exit 23\n").unwrap();
                git(worktree, &["tag", "-a", "local-tag", "-m", "local tag"]);
                git(worktree, &["config", "push.followTags", "true"]);
            }
            if row == "main" {
                git(worktree, &["config", "push.recurseSubmodules", "only"]);
            }
            if row == "push-url" {
                git(
                    &repo.main,
                    &["remote", "set-url", "--add", "--push", "origin", &url],
                );
            }
            if matches!(row, "push-url" | "push-host") {
                git(
                    &repo.main,
                    &["remote", "set-url", "--add", "--push", "origin", &other],
                );
            }
            let remote = if row == "remote-helper" {
                git(&repo.main, &["remote", "add", "bot", &url]);
                git(&repo.main, &["config", "extensions.worktreeConfig", "true"]);
                git(
                    worktree,
                    &[
                        "config",
                        "--worktree",
                        "remote.bot.receivepack",
                        "git-receive-pack",
                    ],
                );
                "bot"
            } else {
                "origin"
            };
            // Leave endpoint discovery on real Git configuration. Substitute
            // the bare fixture only when Git opens the transport.
            write_executable(
                &bin.join("git"),
                format!(
                    r#"#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    push|ls-remote) exec '{native_git}' -c 'url.{origin}.insteadOf={url}' -c 'url.{origin}.insteadOf={other}' "$@" ;;
    get-url) break ;;
  esac
done
exec '{native_git}' "$@"
"#,
                    origin = origin.display(),
                ),
            );
            let response = json!({
                "number": 42, "state": "open", "title": "Fix", "body": null,
                "merged_at": null, "merge_commit_sha": null, "author_association": "OWNER",
                "head": {
                    "sha": previous, "ref": head_branch,
                    "repo": head_repo.map(|name| json!({
                        "full_name": name, "owner": {"login": name.split_once('/').unwrap().0, "type": "User"},
                    })),
                },
                "base": {"ref": "main", "sha": git(&repo.main, &["rev-parse", "main"])},
                "user": null,
            });
            if row != "unavailable" {
                fs::write(bin.join("pull.json"), response.to_string()).unwrap();
            }
            write_executable(
                &bin.join("gh"),
                r#"#!/bin/sh
root=${0%/*}
if [ -n "${GH_ENTERPRISE_TOKEN:-}${GITHUB_ENTERPRISE_TOKEN:-}" ]; then
  printf '%s\n' "$*" >> "$root/foreign-token.calls"
  exit 4
fi
case "$*" in
  'auth status')
    if [ "$FIXTURE_HOST" = github.example ]; then
      printf '%s\n' 'github.com: the saved login is invalid.' >&2
      exit 1
    fi
    [ "$FIXTURE_PRIVATE_CREDENTIAL" = false ]; exit $? ;;
  "api user --include --jq .login --hostname $FIXTURE_HOST")
    [ "$GH_HOST" = "$FIXTURE_HOST" ] || exit 4
    [ "$FIXTURE_PRIVATE_CREDENTIAL" = false ] || [ "${GH_TOKEN:-}" = fixture-publisher-token ] || exit 4
    printf 'HTTP/2 200 OK\n\nfixture\n'; exit 0 ;;
  'api user --include --jq .login')
    [ "$FIXTURE_PRIVATE_CREDENTIAL" = false ] || [ "${GH_TOKEN:-}" = fixture-publisher-token ] || exit 4
    printf 'HTTP/2 200 OK\n\nfixture\n'; exit 0 ;;
  'api graphql '*)
    [ "$GH_HOST" = "$FIXTURE_HOST" ] || exit 4
    [ "$FIXTURE_PRIVATE_CREDENTIAL" = false ] || [ "${GH_TOKEN:-}" = fixture-publisher-token ] || exit 4
    exec jq -c '{data:{repository:{pullRequest:{state:"OPEN",headRefOid:.head.sha,headRefName:.head.ref,
      autoMergeRequest:null,mergeStateStatus:"CLEAN",isInMergeQueue:false,mergeQueueEntry:null}}}}' "$root/pull.json" ;;
esac
[ "$*" = "api --hostname $FIXTURE_HOST repos/o/r/pulls/42" ] && [ "$GH_HOST" = "$FIXTURE_HOST" ] || exit 4
[ "$FIXTURE_PRIVATE_CREDENTIAL" = false ] || [ "${GH_TOKEN:-}" = fixture-publisher-token ] || exit 4
printf '%s\n' "$*" >> "$root/gh.calls"
if [ ! -f "$root/pull.json" ]; then
  printf '%s\n' 'gh: HTTP 503: Service Unavailable' >&2
  exit 1
fi
cat "$root/pull.json"
"#,
            );
            let request = json!({
                "op": "record-push", "mode": "branch", "worktree": worktree,
                "pr_number": 42, "args": ["--no-rebase"],
            });
            let private = if row == "linked" { "true" } else { "false" };
            let mut environment = vec![
                ("FIXTURE_HOST", host),
                ("FIXTURE_PRIVATE_CREDENTIAL", private),
                ("BOT_REMOTE_NAME", remote),
            ];
            if row == "foreign-token" {
                environment.extend([
                    ("GH_HOST", "other.example"),
                    ("GH_ENTERPRISE_TOKEN", "fixture-foreign-token"),
                    ("GITHUB_ENTERPRISE_TOKEN", "fixture-foreign-fallback-token"),
                ]);
            }
            let out = repo.op_env("KEN-1", &request, &environment);
            let foreign_calls = bin.join("foreign-token.calls");
            assert!(
                !foreign_calls.exists(),
                "{row}: a foreign token reached gh: {}",
                fs::read_to_string(&foreign_calls).unwrap_or_default()
            );
            let actual = git(
                &repo.root,
                &["ls-remote", origin.to_str().unwrap(), "refs/heads/ken-1"],
            );
            let result = result(&out);
            if let Some(cause) = cause {
                assert_eq!(exit(&out), Some(1), "{row}: {result}");
                assert_eq!(result["attempt"]["outcome"], "not-landed", "{row}");
                let diagnostic = result["push"]["stderr"].as_str().unwrap();
                if row != "remote-helper" {
                    assert!(
                        diagnostic.contains("push-pr-binding:"),
                        "{row}: {diagnostic}"
                    );
                }
                assert!(diagnostic.contains(cause), "{row}: {diagnostic}");
                assert_eq!(actual, format!("{previous}\trefs/heads/ken-1"), "{row}");
            } else {
                assert_eq!(exit(&out), Some(0), "{row}: {result}");
                assert_eq!(result["attempt"]["commit"], landed, "{row}");
                assert_eq!(result["attempt"]["ref"], "refs/heads/ken-1", "{row}");
                assert_eq!(actual, format!("{landed}\trefs/heads/ken-1"), "{row}");
                assert!(
                    git(&origin, &["tag", "--list", "local-tag"]).is_empty(),
                    "{row}"
                );
            }
            let calls = bin.join("gh.calls");
            if row == "remote-helper" {
                assert!(!calls.exists(), "{row}");
            } else {
                assert_eq!(
                    fs::read_to_string(calls).unwrap(),
                    format!("api --hostname {host} repos/o/r/pulls/42\n"),
                    "{row}"
                );
            }
        }
    }
}

mod numbered_saved_login {
    use super::*;

    fn publish(
        hostname: &str,
        saved_login: &str,
        credentials: &[(&str, &str)],
    ) -> (Repo, Output, String) {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let origin = repo.root.join("origin.git");
        let bin = repo.root.join("bin");
        let previous = git(&repo.wt, &["rev-parse", "HEAD^"]);
        git(&origin, &["update-ref", "refs/heads/ken-1", &previous]);
        let url = format!("https://{hostname}/o/r.git");
        git(&repo.main, &["remote", "set-url", "origin", &url]);
        let native_git = program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(native_git.status.success());
        let native_git = agent_runtime::host::stdout_text(&native_git);
        write_executable(
            &bin.join("git"),
            format!(
                r#"#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    push) printf 'push\n' >> "${{0%/*}}/push.calls" ;;
    ls-remote) ;;
    get-url) break ;;
    *) continue ;;
  esac
  exec '{native_git}' -c 'url.{origin}.insteadOf={url}' "$@"
done
exec '{native_git}' "$@"
"#,
                origin = origin.display(),
            ),
        );
        fs::write(
            bin.join("pull.json"),
            json!({
                "number": 42, "state": "open", "title": "Fix", "body": null,
                "merged_at": null, "merge_commit_sha": null, "author_association": "OWNER",
                "head": {
                    "sha": previous, "ref": "ken-1",
                    "repo": {"full_name": "o/r", "owner": {"login": "o", "type": "User"}},
                },
                "base": {"ref": "main", "sha": git(&repo.main, &["rev-parse", "main"])},
                "user": null,
            })
            .to_string(),
        )
        .unwrap();
        // gh's documented token precedence and `api --include` response.
        // https://cli.github.com/manual/gh_help_environment
        // https://cli.github.com/manual/gh_api
        write_executable(
            &bin.join("gh"),
            r#"#!/bin/sh
root=${0%/*}
[ "$GH_HOST" = "$FIXTURE_HOST" ] || exit 4
if [ "$GH_HOST" = github.com ]; then
  token=${GH_TOKEN:-${GITHUB_TOKEN:-}}
else
  token=${GH_ENTERPRISE_TOKEN:-${GITHUB_ENTERPRISE_TOKEN:-}}
fi
case "$*" in
  "api user --include --jq .login --hostname $GH_HOST"|'api user --include --jq .login')
    case "$token" in
      server-fixture|server-then-rejected-fixture|timeout-fixture)
        if [ "$token" = server-then-rejected-fixture ] && [ -f "$root/gh.calls" ]; then
          printf 'HTTP/2 401 Unauthorized\n\n'; exit 1
        fi
        printf 'env-probe\n' >> "$root/gh.calls"
        [ "$token" != timeout-fixture ] || exec sleep 30
        printf 'HTTP/2 503 Service Unavailable\n\n'; exit 1 ;;
      expired-fixture) printf 'HTTP/2 401 Unauthorized\n\n'; exit 1 ;;
      valid-fixture) printf 'HTTP/2 200 OK\n\nenv-login\n'; exit 0 ;;
      '') printf 'saved-probe\n' >> "$root/gh.calls" ;;
      *) exit 4 ;;
    esac
    case "$FIXTURE_SAVED_LOGIN" in
      server) printf 'HTTP/2 503 Service Unavailable\n\n'; exit 1 ;;
      timeout) exec sleep 30 ;;
      absent) exit 4 ;;
      rejected) printf 'HTTP/2 401 Unauthorized\n\n'; exit 1 ;;
      valid) printf 'HTTP/2 200 OK\n\nsaved-login\n'; exit 0 ;;
    esac ;;
  "api --hostname $GH_HOST repos/o/r/pulls/42")
    printf 'pull-attempt\n' >> "$root/pull.calls"
    case "$token" in
      '') [ "$FIXTURE_SAVED_LOGIN" = valid ] || exit 4
          printf 'saved-pull\n' >> "$root/gh.calls" ;;
      valid-fixture) printf 'env-pull\n' >> "$root/gh.calls" ;;
      *) printf 'gh: HTTP 401\n' >&2; exit 1 ;;
    esac
    cat "$root/pull.json" ;;
  *) exit 4 ;;
esac
"#,
        );
        let mut environment = vec![
            ("GH_HOST", hostname),
            ("FIXTURE_HOST", hostname),
            ("FIXTURE_SAVED_LOGIN", saved_login),
            ("KENDEX_GITHUB_AUTH_TIMEOUT", "2"),
        ];
        for &(name, value) in credentials {
            if name == "GH_BOT_TOKEN" {
                fs::write(repo.main.join(".env.local"), format!("{name}={value}\n")).unwrap();
            } else {
                environment.push((name, value));
            }
        }
        let out = repo.op_env(
            "KEN-1",
            &json!({
                "op": "record-push", "mode": "branch", "worktree": repo.wt,
                "pr_number": 42, "args": ["--no-rebase"],
            }),
            &environment,
        );
        (repo, out, previous)
    }

    #[test]
    fn numbered_saved_login_refusals_name_the_cause_and_never_send() {
        for (hostname, saved_login, credential, cause) in [
            ("github.com", "server", None, "credentials-server-failure"),
            ("github.com", "timeout", None, "credentials-timeout"),
            ("github.com", "absent", None, "credentials-unavailable"),
            ("github.com", "rejected", None, "credentials-unavailable"),
            (
                "github.com",
                "absent",
                Some(("GH_TOKEN", "server-then-rejected-fixture")),
                "credentials-server-failure",
            ),
            (
                "github.example",
                "absent",
                Some(("GH_ENTERPRISE_TOKEN", "server-fixture")),
                "credentials-server-failure",
            ),
            (
                "github.example",
                "absent",
                Some(("GITHUB_ENTERPRISE_TOKEN", "timeout-fixture")),
                "credentials-timeout",
            ),
            (
                "github.com",
                "absent",
                Some(("GH_BOT_TOKEN", "server-fixture")),
                "credentials-server-failure",
            ),
        ] {
            let case = format!("{hostname} {saved_login} {credential:?}");
            let (repo, out, previous) = publish(hostname, saved_login, credential.as_slice());
            let reply = result(&out);
            assert_eq!(exit(&out), Some(1), "{case}: {reply}");
            assert_eq!(reply["attempt"]["outcome"], "not-landed", "{case}");
            let diagnostic = reply["push"]["stderr"].as_str().unwrap();
            let field = format!("cause=\"{cause}\"");
            assert!(
                diagnostic
                    .lines()
                    .any(|line| line.starts_with("push-pr-binding:")
                        && line.split_ascii_whitespace().any(|part| part == field)),
                "{case}: {diagnostic}"
            );
            assert!(!repo.root.join("bin/push.calls").exists(), "{case}");
            assert!(!repo.root.join("bin/pull.calls").exists(), "{case}");
            assert_eq!(
                git(
                    &repo.root.join("origin.git"),
                    &["rev-parse", "refs/heads/ken-1"]
                ),
                previous,
                "{case}"
            );
            let expected_probe = if credential.is_some() {
                "env-probe"
            } else {
                "saved-probe"
            };
            let calls = fs::read_to_string(repo.root.join("bin/gh.calls")).unwrap();
            assert!(calls.lines().any(|line| line == expected_probe), "{case}");
        }
    }

    #[test]
    fn numbered_saved_login_replaces_expired_enterprise_tokens_for_the_pull_lookup() {
        for (variable, token, saved_login, calls) in [
            (
                "GH_ENTERPRISE_TOKEN",
                "expired-fixture",
                "valid",
                "saved-probe\nsaved-pull\n",
            ),
            (
                "GITHUB_ENTERPRISE_TOKEN",
                "expired-fixture",
                "valid",
                "saved-probe\nsaved-pull\n",
            ),
            (
                "GH_ENTERPRISE_TOKEN",
                "valid-fixture",
                "absent",
                "env-pull\n",
            ),
        ] {
            let (repo, out, _) = publish("github.example", saved_login, &[(variable, token)]);
            let reply = result(&out);
            assert_eq!(exit(&out), Some(0), "{variable} {token}: {reply}");
            assert_eq!(
                reply["attempt"]["commit"],
                repo.head(),
                "{variable} {token}"
            );
            assert_eq!(
                fs::read_to_string(repo.root.join("bin/gh.calls")).unwrap(),
                calls,
                "{variable} {token}"
            );
        }
    }
}

mod push {
    use super::*;

    #[test]
    fn conflicted_restack_publishes_only_after_its_worker_check() {
        const RANGE: &str = r#"
            set -eu
            test "$DEV_VALIDATE_MODE" = range
            test "$DEV_VALIDATE_SCOPED" = false
            test -z "${DEV_VALIDATE_MERGE_GROUP_CONTEXT:-}"
            test "$(git diff --name-only --no-renames "$DEV_VALIDATE_BASE" HEAD)" = "$(cat "$DEV_VALIDATE_PATHS")"
            test "$DEV_VALIDATE_BASE" = "$EXPECTED_BASE"
            test "$(cat "$DEV_VALIDATE_PATHS")" = "feature
restored.rs"
            test "$(cat restored.rs)" = 'resolved'
            printf 'validate: lanes=range-worker selection=subset\n'
            exit "$WORKER_EXIT"
        "#;
        const SELECTOR: &str = "printf 'validate: lanes=ci-selector selection=subset\\n'";
        for (row, worker_exit, selector) in [
            ("range fallback pass", "0", ""),
            ("range fallback fail", "1", ""),
            ("per-push repository selector", "0", SELECTOR),
        ] {
            let repo = Repo::new(
                "KEN-1",
                "ORCH_DELIVERY = \"pr\"\nHARNESS_CI_QUEUE_PATHS = \"*.rs\"\nHARNESS_CI_PER_PUSH_REASON = \"fixture exercises per-push coverage\"\n",
            );
            repo.link_agents();
            repo.record(json!({}));
            commit(&repo.wt, "restored.rs", "worker\n", "worker restored");
            let original = repo.head();
            assert_eq!(exit(&repo.push("branch")), Some(0));
            let base = commit(&repo.main, "restored.rs", "upstream\n", "upstream restored");
            git(&repo.main, &["push", "-q", "origin", "main"]);
            assert_eq!(exit(&repo.op(json!({"op":"record-push","mode":"check-live-round","worktree":repo.wt,"landing":true}))), Some(0));
            let worktree = |args: &[&str]| {
                program(worktree_cli())
                    .args(args)
                    .env("ORCH_RUNTIME_BINARY", support::binary())
                    .env("PATH", tool_path(&[&repo.root.join("bin")]))
                    .current_dir(&repo.main)
                    .output()
                    .unwrap()
            };
            let paused = worktree(&["create", "KEN-1", "--restack", "--report-disposition"]);
            assert!(
                !paused.status.success() && stderr(&paused).contains("restored.rs"),
                "{}",
                stderr(&paused)
            );
            fs::write(repo.wt.join("restored.rs"), "resolved\n").unwrap();
            git(&repo.wt, &["add", "--", "restored.rs"]);
            let landed = worktree(&[
                "restack",
                "continue",
                repo.wt.to_str().unwrap(),
                "--report-disposition",
            ]);
            assert!(landed.status.success(), "{}", stderr(&landed));
            assert!(stderr(&landed).contains(&format!("restack-base: {base}")));
            let head = repo.head();
            fs::write(repo.wt.join("tmp/restack-conflict-KEN-1"), "conflict\n").unwrap();
            let replies = repo.root.join("gh.json");
            fs::write(&replies, json!({
                "repo view": {"text":"o/r\n"},
                "pr view --json": {"body":{"state":"OPEN","baseRefName":"main"}},
                "repos/o/r/rules/branches/main?per_page=100&page=1":{"body":[
                    {"type":"merge_queue"},
                    {"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"CI"}]}}
                ]},
                "repos/o/r/branches/main": {"body":{
                    "commit":{"sha":base,"commit":{"committer":null}},"protected":false,
                    "protection":{"required_status_checks":{"contexts":[],"checks":[]}}
                }}
            }).to_string()).unwrap();
            let gh_log = repo.root.join("gh.log");
            let path = tool_path(&[
                &support::fixtures().join("validate-gh"),
                &repo.root.join("bin"),
            ]);
            let env = [
                ("PATH", path.as_str()),
                ("GH_FAKE_REPLIES", replies.to_str().unwrap()),
                ("GH_FAKE_LOG", gh_log.to_str().unwrap()),
                ("GH_REPO", "o/r"),
                (
                    "DEV_VALIDATE_CI_CONTEXT",
                    if selector.is_empty() {
                        "unrequired"
                    } else {
                        "CI"
                    },
                ),
                ("DEV_VALIDATE_CMD", "echo full-must-not-run; exit 1"),
                ("DEV_VALIDATE_RANGE_CMD", RANGE),
                ("DEV_VALIDATE_SELECTION_CMD", selector),
                ("WORKER_EXIT", worker_exit),
                ("EXPECTED_BASE", &base),
            ];
            let publish = || {
                repo.op_env(
                    &repo.item,
                    &json!({
                        "op":"record-push", "mode":"branch", "worktree":repo.wt,
                        "args":["--publish-candidate",head,base]
                    }),
                    &env,
                )
            };
            assert!(
                refusal(&publish()).contains("restack-conflict-validation"),
                "{row}"
            );
            assert_eq!(repo.remote("ken-1"), original, "{row}");
            let run = isolated()
                .args([
                    "validate",
                    "entry",
                    "--foreground",
                    "--poll",
                    "1",
                    "--worktree",
                    repo.wt.to_str().unwrap(),
                    "--validate-mode",
                    "ci",
                    "--base",
                    &base,
                    "--restack",
                    "--restack-conflict",
                ])
                .current_dir(&repo.wt)
                .envs(env)
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&run.stdout);
            let run_dir = output
                .split_whitespace()
                .find_map(|word| word.strip_prefix("run-dir="))
                .map(Path::new)
                .unwrap_or_else(|| panic!("{row}: {output}\n{}", stderr(&run)));
            let publish = publish();
            if worker_exit == "1" {
                assert!(!run.status.success(), "{row}");
                assert!(
                    fs::read_to_string(run_dir.join("log"))
                        .unwrap()
                        .contains("lanes=range-worker"),
                    "{row}"
                );
                assert!(
                    refusal(&publish).contains("restack-conflict-validation"),
                    "{row}"
                );
                assert_eq!(repo.remote("ken-1"), original, "{row}");
                continue;
            }
            assert!(
                publish.status.success(),
                "{row}: {}\n{}\n{}",
                stderr(&publish),
                String::from_utf8_lossy(&run.stdout),
                stderr(&run)
            );
            assert!(run.status.success(), "{}", stderr(&run));
            let published = result(&publish);
            assert_eq!(published["attempt"]["outcome"], "confirmed", "{row}");
            assert_eq!(published["attempt"]["commit"], head, "{row}");
            assert_eq!(repo.remote("ken-1"), head, "{row}");
            assert_eq!(published["stage"].as_str(), run_dir.to_str(), "{row}");
            assert_eq!(
                fs::read_to_string(run_dir.join("cmd")).unwrap(),
                if selector.is_empty() { RANGE } else { SELECTOR },
                "{row}"
            );
            let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
            let read_proof = |head: &str, base: &str| {
                isolated()
                    .args([
                        "--state-dir",
                        repo.state.to_str().unwrap(),
                        "read-proof",
                        "--item",
                        &repo.item,
                        "--need",
                        "submit",
                        "--tree",
                        &tree,
                        "--head",
                        head,
                        "--base",
                        base,
                    ])
                    .current_dir(&repo.wt)
                    .envs(env)
                    .output()
                    .unwrap()
            };
            assert_eq!(
                result(&read_proof(&head, &base))["proof"],
                if selector.is_empty() {
                    "complete"
                } else {
                    "pending"
                },
                "{row}"
            );
        }
    }

    #[test]
    fn a_queue_deferred_conflict_restack_publishes_its_pinned_candidate() {
        const LOCAL_CHECK: &str = "touch tmp/local-check-ran; test -f tmp/local-check-can-pass";
        for (selector, paths) in [
            (LOCAL_CHECK, "conflict.rs\n"),
            ("", "conflict.rs\nfeature\n"),
        ] {
            let repo = Repo::new(
                "KEN-1",
                "ORCH_DELIVERY = \"pr\"\nHARNESS_CI_QUEUE_PATHS = \"*.rs\"\n",
            );
            repo.link_agents();
            repo.record(json!({}));
            let original = commit(&repo.wt, "conflict.rs", "worker\n", "worker change");
            result(&repo.push("branch"));
            let hosted = !selector.is_empty();
            if hosted {
                queue_origin(&repo);
            }
            let base = repo.advance("conflict.rs");
            result(
                &repo.op(json!({"op":"record-push", "mode":"check-live-round",
                              "worktree":repo.wt, "landing":true})),
            );
            let restack = |args: &[&str]| {
                program(worktree_cli())
                    .args(args)
                    .env("ORCH_RUNTIME_BINARY", support::binary())
                    .env("PATH", tool_path(&[&repo.root.join("bin")]))
                    .current_dir(&repo.main)
                    .output()
                    .unwrap()
            };
            let paused = restack(&["create", &repo.item, "--restack"]);
            assert_eq!(exit(&paused), Some(1), "{}", stderr(&paused));
            fs::write(repo.wt.join("conflict.rs"), "resolved\n").unwrap();
            git(&repo.wt, &["add", "conflict.rs"]);
            let landed = restack(&["restack", "continue", &repo.item]);
            assert!(landed.status.success(), "{}", stderr(&landed));
            let head = repo.head();
            fs::write(repo.wt.join("tmp/restack-conflict-KEN-1"), "conflict\n").unwrap();

            let replies = repo.root.join("gh.json");
            let rules = queue_rules(&original, &base);
            fs::write(&replies, rules.to_string()).unwrap();
            let gh_log = repo.root.join("gh.log");
            let path = queue_tool_path(&repo);
            let env = [
                ("PATH", path.as_str()),
                ("GH_FAKE_REPLIES", replies.to_str().unwrap()),
                ("GH_FAKE_LOG", gh_log.to_str().unwrap()),
                ("GH_REPO", "o/r"),
                ("DEV_VALIDATE_CI_CONTEXT", "CI"),
                ("DEV_VALIDATE_CMD", LOCAL_CHECK),
                ("DEV_VALIDATE_RANGE_CMD", LOCAL_CHECK),
                ("DEV_VALIDATE_SELECTION_CMD", selector),
            ];
            let validate = |base: &str, env: &[(&str, &str)], args: &[&str]| {
                isolated()
                    .args(["--state-dir", repo.state.to_str().unwrap()])
                    .args(["validate", "entry", "--foreground", "--poll", "1"])
                    .arg("--worktree")
                    .arg(&repo.wt)
                    .args(["--base", base])
                    .args(args)
                    .current_dir(&repo.wt)
                    .envs(env.iter().copied())
                    .output()
                    .unwrap()
            };
            let validate_conflict = |base: &str, env: &[(&str, &str)]| {
                let begun = result(&repo.op(json!({"op": "begin-round", "kind": "dev"})));
                let round = &begun["report"]["round_id"];
                let admission = result(&repo.op(json!({
                    "op": "record-validation-admission", "round_id": round
                })));
                let run = validate(
                    base,
                    env,
                    &[
                        "--run-id",
                        admission["report"]["run_id"].as_str().unwrap(),
                        "--validate-mode",
                        "ci",
                        "--restack",
                        "--restack-conflict",
                    ],
                );
                // Publication must judge the candidate, not refuse an open dev round.
                result(&repo.op(json!({"op": "reconcile-round", "round_id": round})));
                let outcome = if run.status.success() { "pass" } else { "fail" };
                result(&repo.op(json!({
                    "op": "accept-result", "round_id": round, "outcome": outcome
                })));
                run
            };
            let run = validate_conflict(&base, &env);
            let output = String::from_utf8_lossy(&run.stdout);
            let run_directory = |run: &Output| {
                let output = String::from_utf8_lossy(&run.stdout);
                output
                    .split_whitespace()
                    .find_map(|word| word.strip_prefix("run-dir="))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| panic!("{output}\n{}", stderr(run)))
            };
            let record = |dir: &Path| {
                let result = isolated()
                    .args(["validate", "entry", "--record", "--run-dir"])
                    .arg(dir)
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{}", stderr(&result));
                String::from_utf8(result.stdout).unwrap()
            };
            let run_dir = run_directory(&run);
            let publish = |base: &str| {
                repo.op_env(
                    &repo.item,
                    &json!({"op":"record-push", "mode":"branch", "worktree":repo.wt,
                        "intermediate":hosted,
                        "args":["--publish-candidate",head,base]}),
                    &env,
                )
            };
            assert!(refusal(&publish(&original)).contains("restack-conflict-validation"));
            let start = run_dir.join("start");
            let saved = fs::read_to_string(&start).unwrap();
            let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
            let wrong_tree = git(&repo.wt, &["rev-parse", &format!("{base}^{{tree}}")]);
            for (field, wrong_value) in [
                ("tree", &wrong_tree),
                ("validate-base", &original),
                ("class-base", &original),
            ] {
                let prefix = format!("{field}=");
                let line = saved
                    .lines()
                    .find(|line| line.starts_with(&prefix))
                    .unwrap();
                let wrong = saved.replace(
                    &format!("\n{line}\n"),
                    &format!("\n{prefix}{wrong_value}\n"),
                );
                assert_ne!(wrong, saved, "{field}");
                fs::write(&start, wrong).unwrap();
                let refused = publish(&base);
                fs::write(&start, &saved).unwrap();
                assert!(
                    refusal(&refused).contains("restack-conflict-validation"),
                    "{field}"
                );
            }
            let mut no_queue = rules.clone();
            no_queue["repos/o/r/rules/branches/main?per_page=100&page=1"]["body"]
                .as_array_mut()
                .unwrap()
                .remove(0);
            fs::write(&replies, no_queue.to_string()).unwrap();
            assert!(refusal(&publish(&base)).contains("restack-conflict-validation"));
            assert_eq!(repo.remote("ken-1"), original);
            fs::write(&replies, rules.to_string()).unwrap();

            assert!(run.status.success(), "{output}\n{}", stderr(&run));
            let local_marker = repo.wt.join("tmp/local-check-ran");
            assert!(!local_marker.exists());
            let local_args = ["--validate-mode", "range", "--reproduce"];
            let red = validate(&base, &env, &local_args);
            assert_eq!(exit(&red), Some(1), "{}", stderr(&red));
            let red_dir = run_directory(&red);
            assert!(local_marker.is_file());
            assert!(refusal(&publish(&base)).contains("restack-conflict-validation"));
            assert_eq!(repo.remote("ken-1"), original);

            let start_second = |dir: &Path| -> u64 {
                fs::read_to_string(dir.join("start"))
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("start="))
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            let can_pass = repo.wt.join("tmp/local-check-can-pass");
            fs::write(&can_pass, "").unwrap();
            // The ordering is recorded in whole seconds, even on a fast runner.
            let later =
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_second(&red_dir) + 1);
            if let Ok(wait) = later.duration_since(std::time::SystemTime::now()) {
                std::thread::sleep(wait);
            }
            let green = validate(&base, &env, &local_args);
            assert!(green.status.success(), "{}", stderr(&green));
            let green_dir = run_directory(&green);
            assert!(start_second(&green_dir) > start_second(&red_dir));
            for (dir, verdict) in [(&red_dir, "verdict=FAILING"), (&green_dir, "verdict=pass")] {
                let row = record(dir);
                for word in [
                    verdict.to_owned(),
                    format!("head={head}"),
                    format!("tree={tree}"),
                    format!("class-base={base}"),
                ] {
                    assert!(row.split_whitespace().any(|field| field == word), "{row}");
                }
            }
            for input in ["cmd", "paths"] {
                assert_eq!(
                    fs::read(red_dir.join(input)).unwrap(),
                    fs::read(green_dir.join(input)).unwrap(),
                    "{input}"
                );
            }
            fs::remove_file(&can_pass).unwrap();
            fs::remove_file(&local_marker).unwrap();

            let sent = result(&publish(&base));
            if hosted {
                assert!(
                    fs::read_to_string(&gh_log)
                        .unwrap()
                        .contains("isInMergeQueue")
                );
            }
            assert!(
                record(&run_dir)
                    .split_whitespace()
                    .any(|word| word == "verdict=pending")
            );
            assert_eq!(sent["attempt"]["outcome"], "confirmed");
            assert_eq!(repo.remote("ken-1"), head);
            assert_eq!(sent["stage"].as_str(), run_dir.to_str());
            assert_eq!(fs::read_to_string(run_dir.join("paths")).unwrap(), paths);
            let item = repo.read();
            let stage = item["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|stage| stage["run_dir"] == sent["stage"])
                .unwrap();
            let proof = &stage["proof"];
            let comparison = proof["queue_deferred"].as_str().unwrap();
            if selector.is_empty() {
                assert_eq!(comparison, base);
            } else {
                assert_ne!(comparison, base);
                assert_eq!(
                    git(&repo.wt, &["rev-parse", &format!("{comparison}^1")]),
                    base
                );
            }
            assert_eq!(proof["base"], comparison);
            assert_eq!(proof["class_base"], comparison);
            assert_eq!(proof["head"], head);
            assert_eq!(proof["tree"], tree);
            assert_eq!(proof["ci_event"], "merge_group");

            fs::write(repo.wt.join("conflict.rs"), "uncommitted\n").unwrap();
            let dirty = publish(&base);
            git(&repo.wt, &["restore", "--worktree", "--", "conflict.rs"]);
            assert!(refusal(&dirty).contains("restack-conflict-validation"));

            let mut stale = rules.clone();
            stale["repos/o/r/branches/main"]["body"]["commit"]["sha"] = json!(original);
            fs::write(&replies, stale.to_string()).unwrap();
            let declined = validate_conflict(&base, &env);
            assert!(!declined.status.success());
            assert!(stderr(&declined).contains("validate-unreadable read=restack-ci-base"));
            assert!(!repo.wt.join("tmp/local-check-ran").exists());
            assert!(refusal(&publish(&base)).contains("restack-conflict-validation"));

            fs::write(&replies, rules.to_string()).unwrap();
            if selector.is_empty() {
                let settings = "kendex.settings.toml";
                let without_selector = fs::read_to_string(repo.wt.join(settings)).unwrap();
                let trusted = format!(
                    "{without_selector}DEV_VALIDATE_SELECTION_CMD = \"exit 1\"\nDEV_VALIDATE_CI_CONTEXT = \"CI\"\n"
                );
                let trusted_base = commit(&repo.main, settings, &trusted, "require a selector");
                git(&repo.main, &["push", "-q", "origin", "main"]);
                git(&repo.wt, &["rebase", &trusted_base]);
                let removed = commit(&repo.wt, settings, &without_selector, "remove the selector");
                let mut rules = rules;
                rules["repos/o/r/branches/main"]["body"]["commit"]["sha"] = json!(trusted_base);
                fs::write(&replies, rules.to_string()).unwrap();
                let env: Vec<_> = env
                    .into_iter()
                    .filter(|(key, _)| *key != "DEV_VALIDATE_SELECTION_CMD")
                    .collect();
                let pending = validate_conflict(&trusted_base, &env);
                assert!(pending.status.success(), "{}", stderr(&pending));
                let pending = record(&run_directory(&pending));
                assert!(
                    pending
                        .split_whitespace()
                        .any(|word| word == format!("queue-deferred={trusted_base}"))
                );
                let refused = repo.op_installed(
                    &repo.main,
                    &json!({"op":"record-push", "mode":"branch", "worktree":repo.wt,
                           "args":["--publish-candidate",removed,trusted_base]}),
                    &env,
                );
                assert!(refusal(&refused).contains("restack-conflict-validation"));
                assert_eq!(repo.remote("ken-1"), head);
            }
        }
    }

    #[test]
    fn shared_publication_uses_pushed_tips_and_holds_only_conflicting_scoped_paths() {
        use agent_runtime::{process, reading::Reading, record};

        let Reading::Live(identity) = process::identity(std::process::id()) else {
            panic!("fixture process identity unreadable");
        };
        let shared_file = "shared.rs";
        let base = "fn first() { old_first(); }\n\n// between\n\nfn second() { old_second(); }\n";
        for (same_lines, noise_conflict, scoped_first) in [
            (true, true, false),
            (true, false, true),
            (false, true, false),
            (false, false, false),
        ] {
            let repo = Repo::new("KEN-1", "");
            repo.link_agents();
            commit(&repo.main, "noise", "base\n", "base noise");
            let base_oid = commit(&repo.main, shared_file, base, "base shared file");
            git(&repo.main, &["push", "-q", "origin", "main"]);
            git(&repo.wt, &["rebase", "main"]);
            let created = program(worktree_cli())
                .args(["create", "KEN-2"])
                .env("PATH", tool_path(&[&repo.root.join("bin")]))
                .current_dir(&repo.main)
                .output()
                .unwrap();
            assert!(created.status.success(), "{}", stderr(&created));
            let peer = PathBuf::from(
                String::from_utf8(created.stdout)
                    .unwrap()
                    .lines()
                    .last()
                    .unwrap(),
            );
            repo.record(json!({}));
            fs::write(
                repo.record_path("KEN-2"),
                json!({"issue_id": "KEN-2", "worktree": peer, "branch": "ken-2"}).to_string(),
            )
            .unwrap();
            let lane = |item: &str, worktree: &Path, scoped: bool| {
                json!({
                    "item": item, "status": "running", "mail_root": worktree,
                    "launch": {"pane": "%1", "server": 1, "pid": identity.pid, "start": identity.start},
                    "touched": [shared_file, "noise"],
                    "in_scope": if scoped { vec![shared_file] } else { vec![] },
                })
            };
            let mut lanes = vec![
                lane("KEN-1", &repo.wt, !scoped_first),
                lane("KEN-2", &peer, scoped_first),
            ];
            if same_lines && !scoped_first {
                // Record a clean, pushed shared-file edit before the conflict.
                // Neither KEN-1 nor KEN-2 changes this third function.
                let detached = repo.root.join("clean-holder");
                git(
                    &repo.main,
                    &[
                        "worktree",
                        "add",
                        "-qb",
                        "ken-3",
                        detached.to_str().unwrap(),
                        &base_oid,
                    ],
                );
                commit(
                    &detached,
                    shared_file,
                    &format!("{base}\nfn third() {{ added(); }}\n"),
                    "clean holder",
                );
                git(&detached, &["push", "-q", "origin", "ken-3"]);
                lanes.insert(0, lane("KEN-3", &detached, false));
            }
            let fleet = record::fleet_path(&repo.state);
            let write_lanes =
                |lanes: &[Value]| fs::write(&fleet, json!({"lanes": lanes}).to_string()).unwrap();
            write_lanes(&lanes);

            if noise_conflict {
                commit(&peer, "noise", "first publication\n", "peer noise");
            }
            let peer_head = commit(
                &peer,
                shared_file,
                &base.replace("old_first", "peer_first"),
                "peer first function",
            );
            if noise_conflict {
                commit(&repo.wt, "noise", "second publication\n", "publisher noise");
            }
            let own = if same_lines {
                base.replace("old_first", "own_first")
            } else {
                base.replace("old_second", "own_second")
            };
            let own_head = commit(&repo.wt, shared_file, &own, "publisher function");
            if same_lines && !scoped_first {
                let alternate = repo.root.join("alternate.git");
                let destination = alternate.to_str().unwrap();
                git(&repo.root, &["init", "-q", "--bare", destination]);
                git(&alternate, &["config", "gc.auto", "0"]);
                git(&alternate, &["config", "maintenance.auto", "false"]);
                git(&peer, &["push", "-q", destination, "HEAD:refs/heads/ken-2"]);
                git(
                    &repo.wt,
                    &["remote", "set-url", "--push", "origin", destination],
                );
                let refused = repo.push("branch");
                assert_eq!(exit(&refused), Some(1), "{}", stderr(&refused));
                assert!(
                    result(&refused)["push"]["stderr"]
                        .as_str()
                        .unwrap()
                        .lines()
                        .any(|line| line.starts_with("push-shared-evidence-unread:")
                            && line.contains("cause=\"push-destination-unbound\""))
                );
                assert!(git(&alternate, &["for-each-ref", "refs/heads/ken-1"]).is_empty());
                git(&repo.wt, &["config", "--unset", "remote.origin.pushurl"]);
            }
            let first = repo.op_env(
                "KEN-2",
                &json!({"op": "record-push", "mode": "branch", "worktree": peer}),
                &[],
            );
            assert!(first.status.success(), "{}", stderr(&first));
            assert_eq!(repo.remote("ken-2"), peer_head);
            if same_lines && scoped_first {
                // An older transport understands attempt files but discards
                // the new check before recording and sending the exact head.
                let legacy = repo.root.join("bin/legacy-worktree");
                write_executable(
                    &legacy,
                    format!(
                        r#"#!/bin/sh
if [ "$2" = --help ]; then printf 'Usage: worktree push\n'; exit 0; fi
touch '{send}'
prior=
for arg; do
  if [ "$prior" = --record-attempt ]; then
    jq 'del(.shared_check)' "$arg" > "$arg.old" && mv "$arg.old" "$arg" || exit 1
  fi
  prior=$arg
done
exec '{worktree}' "$@"
"#,
                        send = legacy.with_extension("send").display(),
                        worktree = worktree_cli().display()
                    ),
                );
                let refused = repo.op_env(
                    "KEN-1",
                    &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
                    &[("WORKTREE_CLI", legacy.to_str().unwrap())],
                );
                assert_eq!(exit(&refused), Some(1), "{}", stderr(&refused));
                assert!(
                    stderr(&refused).contains("worktree-shared-check-unsupported"),
                    "{}",
                    stderr(&refused)
                );
                assert!(!legacy.with_extension("send").exists());
                assert!(repo.remote("ken-1").is_empty());

                let broken = repo.root.join("bin/worktree-without-support");
                std::fs::copy(worktree_cli(), &broken).unwrap();
                let refused = repo.op_env(
                    "KEN-1",
                    &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
                    &[("WORKTREE_CLI", broken.to_str().unwrap())],
                );
                assert_eq!(exit(&refused), Some(1), "{}", stderr(&refused));
                let diagnostic = stderr(&refused);
                assert!(
                    diagnostic.contains("worktree-shared-check-unread"),
                    "{diagnostic}"
                );
                assert!(diagnostic.contains("exit status: 1"), "{diagnostic}");
                assert!(
                    diagnostic.contains("worktree-message-library:"),
                    "{diagnostic}"
                );
                assert!(
                    diagnostic.contains("recovery=fix-links-from-main"),
                    "{diagnostic}"
                );
                assert!(repo.remote("ken-1").is_empty());
            }
            if !same_lines && !noise_conflict {
                // The cloud launcher gives its session the lowercase item branch.
                // There is no provider filesystem to read, or local checkout.
                lanes[1]["host"] = "claude-cloud".into();
                lanes[1]["kind"] = "claude-cloud".into();
                lanes[1]["mail_root"] = Value::Null;
                write_lanes(&lanes);
            }
            // A stale tracking ref must not hide the pushed co-holder tip.
            git(
                &repo.wt,
                &["update-ref", "refs/remotes/origin/ken-2", &base_oid],
            );

            if !same_lines && noise_conflict {
                let refused = repo.op_env(
                    "KEN-1",
                    &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
                    &[("PATH", &repo.planted_git("trial-fail"))],
                );
                assert_eq!(exit(&refused), Some(1));
                assert!(
                    result(&refused)["push"]["stderr"]
                        .as_str()
                        .unwrap()
                        .lines()
                        .any(|line| line.starts_with("push-shared-evidence-unread:")
                            && line.contains("cause=\"shared-trial-failed: unrelated-histories"))
                );
                assert!(repo.remote("ken-1").is_empty());
            }

            let second = repo.push("branch");
            let result = result(&second);
            if same_lines {
                assert_eq!(exit(&second), Some(1), "{result}");
                assert_eq!(result["attempt"]["outcome"], "not-landed");
                let diagnostic = result["push"]["stderr"].as_str().unwrap();
                assert!(
                    diagnostic
                        .lines()
                        .any(|line| line.starts_with("push-shared-conflict:")
                            && line.contains("file=\"shared.rs\"")
                            && line.contains("holder=\"KEN-2\"")),
                    "{result}"
                );
                assert!(repo.remote("ken-1").is_empty());
            } else {
                assert_eq!(exit(&second), Some(0), "{result}");
                assert_eq!(repo.remote("ken-1"), own_head);
            }
        }
    }

    #[test]
    fn shared_publication_trials_gitlinks_ignored_by_the_checkout() {
        use agent_runtime::record;

        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        repo.record(json!({}));
        let base_link = git(&repo.main, &["rev-parse", "HEAD"]);
        let own_link = commit(&repo.main, "one", "one\n", "first link target");
        let peer_link = commit(&repo.main, "two", "two\n", "second link target");
        let gitlink = |dir: &Path, head: &str| {
            git(
                dir,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("160000,{head},vendor"),
                ],
            );
            git(dir, &["commit", "-qm", "update vendor"]);
        };
        commit(
            &repo.main,
            ".gitmodules",
            "[submodule \"vendor\"]\n  path = vendor\n  url = ../vendor.git\n  ignore = all\n",
            "ignore vendor status",
        );
        gitlink(&repo.main, &base_link);
        git(&repo.main, &["push", "-q", "origin", "main"]);
        git(&repo.wt, &["rebase", "main"]);
        let peer = repo.root.join("peer");
        git(
            &repo.main,
            &["worktree", "add", "-qb", "ken-2", peer.to_str().unwrap()],
        );
        gitlink(&peer, &peer_link);
        git(&peer, &["push", "-q", "origin", "ken-2"]);
        gitlink(&repo.wt, &own_link);
        assert!(git(&repo.wt, &["diff", "--name-only", "main...ken-2"]).is_empty());
        let older_route = repo.record_path("KEN-2");
        fs::create_dir_all(older_route.parent().unwrap()).unwrap();
        fs::write(
            older_route,
            json!({"issue_id": "KEN-2", "branch": "previous-custom"}).to_string(),
        )
        .unwrap();
        fs::write(
            record::fleet_path(&repo.state),
            json!({"lanes": [
                {"item":"KEN-1", "status":"running", "touched":["vendor"], "in_scope":["vendor"]},
                {"item":"KEN-2", "status":"running", "kind":"claude-cloud", "host":"claude-cloud", "touched":["vendor"]},
            ]}).to_string(),
        ).unwrap();

        let sent = repo.push("branch");
        let answer = result(&sent);
        assert_eq!(exit(&sent), Some(1), "{answer}");
        let diagnostic = answer["push"]["stderr"].as_str().unwrap();
        assert!(
            diagnostic.contains("push-shared-conflict:") && diagnostic.contains("file=\"vendor\""),
            "{answer}"
        );
        assert!(repo.remote("ken-1").is_empty());
    }

    #[test]
    fn a_hosted_publish_fetches_the_bound_peer_and_holds_its_conflict() {
        check_hosted_publication(true);
    }

    #[test]
    fn a_hosted_publish_from_a_second_worktree_refuses_without_an_ask() {
        check_hosted_publication(false);
    }

    fn check_hosted_publication(from_recorded_worktree: bool) {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        let shared = "shared.rs";
        commit(&repo.main, shared, "fn first() { old(); }\n", "shared base");
        git(&repo.main, &["push", "-q", "origin", "main"]);
        git(&repo.wt, &["rebase", "main"]);
        let origin = repo.root.join("origin.git");
        let peer = repo.root.join("peer");
        git(
            &repo.root,
            &[
                "clone",
                "-q",
                "--branch",
                "main",
                origin.to_str().unwrap(),
                peer.to_str().unwrap(),
            ],
        );
        git(&peer, &["config", "gc.auto", "0"]);
        git(&peer, &["config", "maintenance.auto", "false"]);
        let peer_oid = commit(
            &peer,
            shared,
            "fn first() { peer(); }\n",
            "pushed peer line",
        );
        git(&peer, &["push", "-q", "origin", "HEAD:refs/heads/ken-2"]);
        let own = commit(
            &repo.wt,
            shared,
            "fn first() { own(); }\n",
            "publisher line",
        );
        let has_peer = || {
            program("git")
                .current_dir(&repo.wt)
                .args(["cat-file", "-e", &peer_oid])
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(!has_peer());

        let marker = repo.main.join(".git/lane-launch/ken-1.json");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(marker, json!({"runtime": support::binary()}).to_string()).unwrap();
        let marker = repo.main.join(".git/lane-mail/ken-1");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(marker, format!("{}\n", repo.wt.display())).unwrap();
        let requested = if from_recorded_worktree {
            repo.wt.clone()
        } else {
            let second = repo.root.join("second");
            git(&repo.wt, &["switch", "--detach"]);
            git(
                &repo.main,
                &["worktree", "add", "-q", second.to_str().unwrap(), "ken-1"],
            );
            std::os::unix::fs::symlink(repo.main.join(".agents"), second.join(".agents")).unwrap();
            second
        };
        repo.record(json!({"worktree": requested}));
        let url = "https://github.com/o/r.git";
        let ssh = "ssh://git@SSH.GitHub.com:443/o/r.git";
        git(&repo.main, &["remote", "set-url", "origin", url]);
        git(&repo.main, &["remote", "set-url", "--push", "origin", ssh]);
        // Plant only the transport. Git's repository identity and branch
        // reads run against the real checkout configuration.
        let native_git = program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(native_git.status.success());
        let native_git = agent_runtime::host::stdout_text(&native_git);
        let bin = repo.root.join("bin");
        repo.link_agents();
        let replies = repo.root.join("gh.json");
        let gh_log = repo.root.join("gh.log");
        fs::write(
            &replies,
            json!({"pr view --json": {
                "exit": 1, "stderr": "no pull requests found for branch \"ken-1\"",
            }})
            .to_string(),
        )
        .unwrap();
        let path = queue_tool_path(&repo);
        write_executable(
            &bin.join("git"),
            format!(
                r#"#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    fetch|ls-remote|push) exec '{native_git}' -c 'url.{origin}.insteadOf={url}' -c 'url.{origin}.insteadOf={ssh}' "$@" ;;
    get-url) break ;;
  esac
done
exec '{native_git}' "$@"
"#,
                origin = origin.display()
            ),
        );
        let fixture = bin.join("publication-mail");
        write_executable(
            &fixture,
            format!(
                r#"#!/bin/sh
root=${{0%/*}}
case "$1" in
  ask) cat "$5" > "$root/ask.json" || exit 1; printf 'id=hosted-ask\n' ;;
  inbox)
    test "$6" = --peek || exit 2
    printf 'count=1 first=reply\n'
    jq -c --arg head '{peer_oid}' '. + {{scope:["shared.rs"], paths:{{include:["shared.rs"],exclude:[]}},
      holders:[{{item:"KEN-2",ref:"refs/heads/ken-2",head:$head,scope:["shared.rs"],paths:{{include:["shared.rs"],exclude:[]}}}}]}}
      | {{id:"reply",kind:"answer",re:"hosted-ask",text:tostring}}' "$root/ask.json" ;;
  *) exit 2 ;;
esac
"#
            ),
        );
        let deliver = || {
            repo.op_env(
                "KEN-1",
                &json!({"op":"record-push","mode":"branch","worktree":requested}),
                &[
                    ("PATH", path.as_str()),
                    ("GH_FAKE_REPLIES", replies.to_str().unwrap()),
                    ("GH_FAKE_LOG", gh_log.to_str().unwrap()),
                    ("LANE_MAIL_CLI", fixture.to_str().unwrap()),
                    ("KENDEX_GITHUB_GIT_HTTPS_FALLBACK", "never"),
                ],
            )
        };
        let refused = deliver();
        assert!(
            from_recorded_worktree || !bin.join("ask.json").exists(),
            "the fixture mailbox received the ask"
        );
        let answer = result(&refused);
        assert_eq!(exit(&refused), Some(1), "{answer}");
        if !from_recorded_worktree {
            let diagnostic = answer["push"]["stderr"].as_str().unwrap();
            assert!(
                diagnostic.lines().any(|line| {
                    line.starts_with("push-shared-evidence-unread:")
                        && line.contains("cause=\"publisher-worktree-mismatch\"")
                        && line.contains(&format!("recorded=\"{}\"", repo.wt.display()))
                        && line.contains(&format!("worktree=\"{}\"", requested.display()))
                }),
                "{answer}"
            );
            assert!(git(&origin, &["for-each-ref", "refs/heads/ken-1"]).is_empty());
            return;
        }
        assert!(
            answer["push"]["stderr"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| {
                    line.starts_with("push-shared-conflict:")
                        && line.contains("file=\"shared.rs\"")
                        && line.contains("holder=\"KEN-2\"")
                }),
            "{answer}"
        );
        let ask: Value = serde_json::from_slice(&fs::read(bin.join("ask.json")).unwrap()).unwrap();
        assert_eq!(ask["head"], own);
        assert_eq!(ask["repo"], "o/r");
        assert_eq!(ask["ref"], "refs/heads/ken-1");
        assert!(has_peer());
        assert!(git(&origin, &["for-each-ref", "refs/heads/ken-1"]).is_empty());
        git(&repo.wt, &["restore", "--source=HEAD^", "--", shared]);
        let clean = commit(
            &repo.wt,
            shared,
            "fn first() { old(); }\n",
            "restore shared function",
        );
        let sent = deliver();
        assert_eq!(exit(&sent), Some(0), "{}", result(&sent));
        assert_eq!(git(&origin, &["rev-parse", "refs/heads/ken-1"]), clean);
    }

    fn marked_round(repo: &Repo, base: &str) -> String {
        result(&repo.op(json!({
            "op": "begin-round", "kind": "dev", "checkpoint_base": base,
            "group": {"n": 1, "of": 2},
            "exception": {"by": "overseer", "id": "ok", "excused": ["lint"]},
        })))["report"]["round_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn checkpoint_receipt(repo: &Repo, id: &str, head: &str) {
        fs::write(
            repo.wt.join(format!("tmp/dev-return-KEN-1-{id}.json")),
            json!({
                "schema_version": 1, "kind": "fix", "issue": "KEN-1", "round_id": id,
                "commit": head, "branch": "ken-1", "validate": "pass", "validate_mode": "full",
                "validate_time": {
                    "started_at": "2026-01-01T00:00:00Z", "ended_at": "2026-01-01T00:00:02Z",
                    "seconds": 2,
                },
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn changed_review_round_closes_only_with_its_exact_live_origin_checkpoint() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let base = repo.head();
        git(&repo.wt, &["push", "-qu", "origin", "ken-1"]);
        let original = marked_round(&repo, &base);
        let head = commit(&repo.wt, "feature", "round fix\n", "apply the round's fix");
        let recovered = result(
            &isolated()
                .arg("--state-dir")
                .arg(&repo.state)
                .args(["round", "recover", "--worktree"])
                .arg(&repo.wt)
                .args(["--issue", "KEN-1", "--round-id", &original])
                .current_dir(&repo.wt)
                .output()
                .unwrap(),
        );
        assert_eq!(recovered["state"], "redelegate");
        let id = recovered["round_id"].as_str().unwrap();
        assert_ne!(id, original);
        checkpoint_receipt(&repo, id, &head);
        let advanced = repo.advance("base-advanced-during-review");
        assert_eq!(repo.remote("main"), advanced);
        fs::write(
            repo.map().with_file_name("kendex-base-policy"),
            "main no-queue\n",
        )
        .unwrap();

        // The review branch may modify its own installed reader. Acceptance
        // must still observe the real origin through the common checkout.
        let reader_path = orch_runtime::settings::WORKTREE_CLI_DEFAULT;
        for checkout in [&repo.main, &repo.wt] {
            fs::create_dir_all(checkout.join(reader_path).parent().unwrap()).unwrap();
        }
        write_executable(
            &repo.main.join(reader_path),
            format!("#!/bin/sh\nexec '{}' \"$@\"\n", worktree_cli().display()),
        );
        let false_read = json!({"version": 1, "oids": [head]});
        write_executable(
            &repo.wt.join(reader_path),
            format!("#!/bin/sh\nprintf '%s\\n' '{false_read}'\n"),
        );

        let close = |outcome| {
            repo.op_command_at(
                &repo.wt,
                "KEN-1",
                &json!({
                    "op": "accept-result", "round_id": id, "outcome": outcome,
                }),
            )
            .env_remove("WORKTREE_CLI")
            .output()
            .unwrap()
        };
        let checkpoint = |head: &str| {
            json!({
                "op": "record-push", "mode": "checkpoint", "worktree": repo.wt,
                "round": {"id": id, "head": head},
            })
        };
        let branch = format!("recovery/ken-1-review-{id}");
        let reference = format!("refs/heads/{branch}");
        for outcome in ["pass", "pass-excused", "handed-over"] {
            assert!(refusal(&close(outcome)).starts_with("orch-runtime: checkpoint-unconfirmed "));
        }
        assert!(repo.read()["stages"][1]["end"].is_null());
        assert!(refusal(&repo.op(checkpoint(&base))).starts_with("orch-runtime: checkpoint-head "));
        let mut arbitrary = checkpoint(&head);
        arbitrary["args"] = json!(["--set-upstream"]);
        assert!(refusal(&repo.op(arbitrary)).starts_with("orch-runtime: checkpoint-options "));
        assert_eq!(repo.remote(&branch), "");

        let pushed = result(&repo.op(checkpoint(&head)));
        assert_eq!(pushed["attempt"]["outcome"], "confirmed", "{pushed}");
        assert_eq!(pushed["attempt"]["commit"], head);
        assert_eq!(pushed["attempt"]["ref"], reference);
        assert!(repo.read()["push_attempt"].get("clean_worktree").is_none());
        assert_eq!(repo.remote(&branch), head);
        assert_eq!(repo.remote("ken-1"), base);
        assert_eq!(repo.head(), head);

        git(
            &repo.wt,
            &["push", "-q", "origin", &format!(":{reference}")],
        );
        assert!(refusal(&close("pass")).contains("cause=remote-ref-absent"));
        git(
            &repo.wt,
            &["push", "-q", "origin", &format!("{base}:{reference}")],
        );
        assert!(refusal(&close("pass")).contains("cause=remote-moved"));
        assert!(repo.read()["stages"][1]["end"].is_null());
        git(
            &repo.wt,
            &["push", "-q", "origin", &format!("{head}:{reference}")],
        );
        assert_eq!(result(&close("pass"))["report"]["outcome"], "pass");

        let unchanged = marked_round(&repo, &head);
        checkpoint_receipt(&repo, &unchanged, &head);
        assert_eq!(
            result(&repo.op(json!({
                "op": "accept-result", "round_id": unchanged, "outcome": "pass",
            })))["report"]["outcome"],
            "pass"
        );
        assert_eq!(
            repo.remote(&format!("recovery/ken-1-review-{unchanged}")),
            ""
        );
    }

    // A checkout-relative origin resolves to the same repository from these
    // siblings, even though Git runs from a different directory in each.
    fn checkpoint_repo_with_sibling_worktree() -> Repo {
        let mut repo = Repo::new("KEN-1", "");
        let sibling = repo.root.join("ken-1");
        git(
            &repo.main,
            &[
                "worktree",
                "move",
                repo.wt.to_str().unwrap(),
                sibling.to_str().unwrap(),
            ],
        );
        repo.wt = sibling;
        repo.record(json!({}));
        repo
    }

    #[test]
    fn review_checkpoint_recovers_from_an_unavailable_local_origin() {
        for spelling in [
            "absolute",
            "relative",
            "file",
            "empty-mount",
            "implicit-git",
        ] {
            let repo = checkpoint_repo_with_sibling_worktree();
            let original = repo.root.join("origin.git");
            let origin = if spelling == "file" {
                let path = repo.root.join("origin space.git");
                fs::rename(&original, &path).unwrap();
                path
            } else {
                original
            };
            let parked = repo.root.join("origin-offline.git");
            let url = match spelling {
                "relative" => "../origin.git".to_owned(),
                "file" => format!(
                    "file://localhost{}",
                    origin.to_str().unwrap().replace(' ', "%20")
                ),
                "implicit-git" => repo.root.join("origin").to_str().unwrap().to_owned(),
                _ => origin.to_str().unwrap().to_owned(),
            };
            git(&repo.main, &["remote", "set-url", "origin", &url]);
            let push_urls = ["remote", "get-url", "--push", "--all", "origin"];
            assert_eq!(git(&repo.main, &push_urls), url);
            assert_eq!(git(&repo.wt, &push_urls), url);
            let id = marked_round(&repo, &repo.head());
            let head = commit(&repo.wt, "feature", "round fix\n", "apply the round's fix");
            checkpoint_receipt(&repo, &id, &head);
            let branch = format!("recovery/ken-1-review-{id}");
            let request = json!({
                "op": "record-push", "mode": "checkpoint", "worktree": repo.wt,
                "round": {"id": id, "head": head},
            });

            fs::rename(&origin, &parked).unwrap();
            if spelling == "empty-mount" {
                fs::create_dir(&origin).unwrap();
            }
            let failed = repo.op(request.clone());
            assert_eq!(exit(&failed), Some(1), "{url}: {}", stderr(&failed));
            let failed = result(&failed);
            assert_eq!(
                failed["attempt"]["outcome"], "not-landed",
                "{url}: {failed}"
            );
            let diagnostic =
                format!("worktree-push-checkpoint-destination-unread: refs/heads/{branch}");
            assert!(
                failed["push"]["stderr"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .any(|line| line == diagnostic),
                "{url}: {failed}"
            );
            assert!(repo.read()["push_attempt"].get("send").is_none(), "{url}");

            if spelling == "empty-mount" {
                fs::remove_dir(&origin).unwrap();
            }
            fs::rename(&parked, &origin).unwrap();
            assert_eq!(repo.remote(&branch), "", "{url}");
            let published = result(&repo.op(request));
            assert_eq!(
                published["attempt"]["outcome"], "confirmed",
                "{url}: {published}"
            );
            assert_ne!(published["attempt"]["id"], failed["attempt"]["id"], "{url}");
            assert_eq!(repo.remote(&branch), head, "{url}");
        }
    }

    #[test]
    fn review_checkpoint_refuses_a_worktree_origin_override_before_sending() {
        let repo = checkpoint_repo_with_sibling_worktree();
        let origin = repo.root.join("origin.git");
        let alternate = repo.root.join("alternate.git");
        git(
            &repo.root,
            &["init", "-q", "--bare", alternate.to_str().unwrap()],
        );
        git(&repo.main, &["config", "extensions.worktreeConfig", "true"]);
        git(
            &repo.main,
            &["remote", "set-url", "origin", "../origin.git"],
        );
        let id = marked_round(&repo, &repo.head());
        let head = commit(&repo.wt, "feature", "round fix\n", "apply the round's fix");
        checkpoint_receipt(&repo, &id, &head);
        let reference = format!("refs/heads/recovery/ken-1-review-{id}");
        let push_urls = ["remote", "get-url", "--push", "--all", "origin"];
        let common_url = git(&repo.main, &push_urls);
        let alternate_url = alternate.to_str().unwrap();
        for (setting, value, url, key) in [
            (
                "remote.origin.pushurl",
                alternate_url,
                alternate_url,
                "worktree-push-target-mismatch",
            ),
            (
                "remote.origin.vcs",
                "kendex-fixture-transport",
                common_url.as_str(),
                "worktree-push-checkpoint-transport-untrusted",
            ),
        ] {
            git(&repo.wt, &["config", "--worktree", setting, value]);
            assert_eq!(git(&repo.wt, &push_urls), url, "{setting}");
            let attempt = repo.wt.join(format!("tmp/attempt-{setting}.json"));
            let refused = program(worktree_cli())
                .arg("push")
                .arg(&repo.wt)
                .args(["--checkpoint-ref", &reference, &head, "--record-attempt"])
                .arg(&attempt)
                .env("PATH", tool_path(&[&repo.root.join("bin")]))
                .current_dir(&repo.wt)
                .output()
                .unwrap();
            let line = refusal(&refused);
            assert!(line.starts_with(&format!("{key}: {reference}")), "{line}");
            let stopped: Value = serde_json::from_slice(&fs::read(&attempt).unwrap()).unwrap();
            assert_eq!(stopped["phase"], "preparing");
            assert!(!stopped.as_object().unwrap().contains_key("repositories"));
            for destination in [&origin, &alternate] {
                assert!(
                    git(
                        &repo.main,
                        &["ls-remote", destination.to_str().unwrap(), &reference]
                    )
                    .is_empty(),
                    "{setting} published to {}",
                    destination.display(),
                );
            }
            git(&repo.wt, &["config", "--worktree", "--unset", setting]);
        }
        let pushed = result(&repo.op(json!({
            "op": "record-push", "mode": "checkpoint", "worktree": repo.wt,
            "round": {"id": id, "head": head},
        })));
        assert_eq!(pushed["attempt"]["outcome"], "confirmed");
        assert_eq!(
            repo.remote(reference.strip_prefix("refs/heads/").unwrap()),
            head
        );
        let closed = repo.op(json!({
            "op": "accept-result", "round_id": id, "outcome": "pass",
        }));
        assert_eq!(result(&closed)["report"]["outcome"], "pass");
    }

    #[test]
    fn lost_review_checkpoint_answer_recovers_only_the_derived_origin_ref() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let id = marked_round(&repo, &repo.head());
        let head = commit(&repo.wt, "feature", "round fix\n", "apply the round's fix");
        checkpoint_receipt(&repo, &id, &head);
        let branch = format!("recovery/ken-1-review-{id}");
        let reference = format!("refs/heads/{branch}");
        let alternate = repo.root.join("alternate.git");
        git(
            &repo.root,
            &["init", "-q", "--bare", alternate.to_str().unwrap()],
        );
        git(
            &repo.main,
            &["remote", "add", "alternate", alternate.to_str().unwrap()],
        );
        let transport = repo.planted_git("land-and-kill");
        let sent = repo.op_env(
            "KEN-1",
            &json!({
                "op": "record-push", "mode": "checkpoint", "worktree": repo.wt,
                "round": {"id": id, "head": head},
            }),
            &[("PATH", &transport), ("BOT_REMOTE_NAME", "alternate")],
        );
        assert_eq!(exit(&sent), Some(75), "{}", stderr(&sent));
        let attempt = result(&sent)["attempt"]["id"].clone();
        repo.lift("land-and-kill");
        let retry = |target: &str| {
            repo.op_env(
                "KEN-1",
                &json!({
                    "op": "record-push", "mode": "retry", "worktree": repo.wt,
                    "attempt_id": attempt, "ref": target,
                }),
                &[("BOT_REMOTE_NAME", "alternate")],
            )
        };
        assert_eq!(
            result(&retry("refs/heads/ken-1"))["attempt"]["cause"],
            "checkpoint-identity-mismatch"
        );
        assert_eq!(
            result(&retry(&reference))["attempt"]["outcome"],
            "confirmed"
        );
        assert_eq!(repo.remote(&branch), head);
        assert!(git(&repo.main, &["ls-remote", "alternate", &reference]).is_empty());
        let closed = repo.op(json!({
            "op": "accept-result", "round_id": id, "outcome": "pass",
        }));
        assert_eq!(result(&closed)["report"]["outcome"], "pass");
    }

    fn save_request(repo: &Repo, id: &str, head: &str) -> Value {
        json!({
            "op": "record-push", "mode": "checkpoint", "worktree": repo.wt,
            "round": {"id": id, "head": head},
        })
    }

    #[test]
    fn an_open_build_round_allows_a_save_but_blocks_an_ordinary_branch_push() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        git(&repo.wt, &["push", "-qu", "origin", "ken-1"]);
        let published = repo.head();
        let begun = result(&repo.op(json!({"op": "begin-round", "kind": "dev"})));
        let id = begun["report"]["round_id"].as_str().unwrap();
        let head = commit(&repo.wt, "feature", "round work\n", "build commit");
        let save = format!("recovery/ken-1-save-{id}");

        let saved = result(&repo.op(save_request(&repo, id, &head)));
        assert_eq!(saved["attempt"]["outcome"], "confirmed", "{saved}");
        assert_eq!(saved["attempt"]["ref"], format!("refs/heads/{save}"));
        assert_eq!(repo.remote(&save), head);
        assert_eq!(repo.remote("ken-1"), published);

        let protected = || {
            let refused = refusal(&repo.push("branch"));
            assert!(
                refused.starts_with(&format!("orch-runtime: live-round round={id} ")),
                "{refused}"
            );
            let check = repo.push("check-live-round");
            assert_eq!(exit(&check), Some(3), "{}", stderr(&check));
            assert_eq!(result(&check)["live_round"], id);
            assert_eq!(repo.remote("ken-1"), published);
            assert_eq!(repo.head(), head);
        };
        protected();

        let admit = |attempt: &str| {
            result(&repo.op(json!({
                "op": "record-validation-admission", "round_id": id, "attempt": attempt,
            })))["report"]
                .clone()
        };
        let fail_run = |run: &Value| {
            result(&repo.op(json!({
                "op": "accept-result", "round_id": id, "run_dir": run["run_dir"], "outcome": "fail",
            })));
        };
        let first = admit("current");
        fail_run(&first);
        let run_id = first["run_id"].as_str().unwrap();
        let receipt = repo
            .wt
            .join(format!("tmp/dev-return-KEN-1-{id}-{run_id}.json"));
        fs::write(&receipt, json!({
            "schema_version": 1, "kind": "implement", "issue": "KEN-1", "round_id": id,
            "branch": "ken-1", "commit": head, "validate": "FAILING: lint", "validate_mode": "full",
            "validate_time": {"started_at": "2026-01-01T00:00:00Z", "ended_at": "2026-01-01T00:00:01Z", "seconds": 1},
            "baseline_lines": 1,
        }).to_string()).unwrap();
        let checked = isolated()
            .args(["--state-dir", repo.state.to_str().unwrap()])
            .args([
                "dev-return",
                "check",
                "--worktree",
                repo.wt.to_str().unwrap(),
            ])
            .args(["--issue", "KEN-1", "--round-id", id])
            .current_dir(&repo.wt)
            .output()
            .unwrap();
        assert_eq!(result(&checked)["verdict"], "retry");
        assert_eq!(repo.read()["stages"][0]["kind"], "implement");

        let next = admit("next");
        assert_ne!(next["run_id"], first["run_id"]);
        protected();

        fail_run(&next);
        result(&repo.op(json!({"op": "accept-result", "round_id": id, "outcome": "fail"})));
        let check = repo.push("check-live-round");
        assert_eq!(exit(&check), Some(0), "{}", stderr(&check));
        assert!(receipt.is_file());
    }

    #[test]
    fn an_open_build_round_saves_each_head_to_its_save_ref_under_a_lease() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        git(&repo.wt, &["push", "-qu", "origin", "ken-1"]);
        let published = repo.head();
        let id =
            result(&repo.op(json!({"op": "begin-round", "kind": "dev"})))["report"]["round_id"]
                .as_str()
                .unwrap()
                .to_owned();
        let branch = format!("recovery/ken-1-save-{id}");
        let reference = format!("refs/heads/{branch}");

        let first = commit(&repo.wt, "feature", "first\n", "first build commit");
        let saved = result(&repo.op(save_request(&repo, &id, &first)));
        assert_eq!(saved["attempt"]["outcome"], "confirmed", "{saved}");
        assert_eq!(saved["attempt"]["commit"], first);
        assert_eq!(saved["attempt"]["ref"], reference);
        assert_eq!(repo.remote(&branch), first);
        assert_eq!(repo.remote("ken-1"), published);
        assert_eq!(
            git(&repo.wt, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
            "origin/ken-1"
        );

        // A second save whose answer is lost moves the ref; the retry
        // confirms it there.
        let second = commit(&repo.wt, "feature", "second\n", "second build commit");
        let transport = repo.planted_git("land-and-kill");
        let lost = repo.op_env(
            "KEN-1",
            &save_request(&repo, &id, &second),
            &[("PATH", &transport)],
        );
        assert_eq!(exit(&lost), Some(75), "{}", stderr(&lost));
        repo.lift("land-and-kill");
        let attempt = result(&lost)["attempt"]["id"].clone();
        let retried = result(&repo.retry(&attempt, &[]));
        assert_eq!(retried["attempt"]["outcome"], "confirmed", "{retried}");
        assert_eq!(retried["attempt"]["ref"], reference);
        assert_eq!(repo.remote(&branch), second);
        assert_eq!(repo.remote("ken-1"), published);

        // A commit this item's record never confirmed there is kept.
        git(
            &repo.wt,
            &["push", "-qf", "origin", &format!("{published}:{reference}")],
        );
        let third = commit(&repo.wt, "feature", "third\n", "third build commit");
        let refused = repo.op(save_request(&repo, &id, &third));
        let answer = result(&refused);
        assert_eq!(answer["attempt"]["outcome"], "not-landed", "{answer}");
        assert!(
            answer["push"]["stderr"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| line.starts_with(&format!("worktree-push-rejected: origin/{branch}"))),
            "{answer}"
        );
        assert_eq!(repo.remote(&branch), published);
        assert_eq!(repo.remote("ken-1"), published);
        assert_eq!(repo.head(), third);
    }

    #[test]
    fn a_fix_round_saves_before_its_return_and_closes_on_its_review_checkpoint() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        git(&repo.wt, &["push", "-qu", "origin", "ken-1"]);
        let base = repo.head();
        let id = marked_round(&repo, &base);
        fs::write(repo.wt.join(format!("tmp/dev-round-KEN-1-{id}.json")), "{}").unwrap();
        let head = commit(&repo.wt, "feature", "round fix\n", "apply the round's fix");
        let save = format!("recovery/ken-1-save-{id}");
        let review = format!("recovery/ken-1-review-{id}");
        assert!(refusal(&repo.push("branch")).starts_with("orch-runtime: live-round "));

        let saved = result(&repo.op(save_request(&repo, &id, &head)));
        assert_eq!(saved["attempt"]["outcome"], "confirmed", "{saved}");
        assert_eq!(saved["attempt"]["ref"], format!("refs/heads/{save}"));
        assert_eq!(repo.remote(&save), head);
        assert_eq!(repo.remote(&review), "");
        assert_eq!(repo.remote("ken-1"), base);
        let close = || {
            repo.op(json!({
                "op": "accept-result", "round_id": id, "outcome": "pass",
            }))
        };
        checkpoint_receipt(&repo, &id, &head);
        assert!(refusal(&close()).starts_with("orch-runtime: checkpoint-unconfirmed "));

        let reviewed = result(&repo.op(save_request(&repo, &id, &head)));
        assert_eq!(reviewed["attempt"]["outcome"], "confirmed", "{reviewed}");
        assert_eq!(reviewed["attempt"]["ref"], format!("refs/heads/{review}"));
        assert_eq!(repo.remote(&review), head);
        assert_eq!(repo.remote("ken-1"), base);
        assert_eq!(result(&close())["report"]["outcome"], "pass");
    }

    #[test]
    fn guarded_unpublished_restack_holds_the_bound_codex_stop_until_publication() {
        let repo = Repo::new("KEN-1", "");
        let alias = repo.root.join("worktree-alias");
        std::os::unix::fs::symlink(&repo.wt, &alias).unwrap();
        repo.record(json!({"worktree": alias}));
        let original = repo.head();
        repo.advance("base-moved");
        let admit = repo.op(
            json!({"op":"record-push","mode":"check-live-round","worktree":repo.wt,"landing":true}),
        );
        assert!(admit.status.success(), "{}", stderr(&admit));
        assert_eq!(repo.read()["restack_landing"]["original"], original);
        let restack = program(worktree_cli())
            .args(["create", "KEN-1", "--restack"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(restack.status.success(), "{}", stderr(&restack));
        assert_ne!(repo.head(), original);
        assert_eq!(repo.remote("ken-1"), "");
        let lease = program("git")
            .arg("-C")
            .arg(&repo.wt)
            .args([
                "config",
                "--worktree",
                "--get",
                "kendex-restack.authorizedHead",
            ])
            .output()
            .unwrap();
        assert_eq!(lease.status.code(), Some(1));

        assert!(
            repo.op(json!({
                "op":"record-push", "mode":"check-live-round", "worktree":repo.wt, "landing":true
            }))
            .status
            .success()
        );
        assert_eq!(repo.read()["restack_landing"]["original"], original);
        assert_eq!(repo.read()["restack_landing"]["head"], repo.head());

        let markers = repo.main.join(".git/lane-mail");
        fs::create_dir_all(&markers).unwrap();
        fs::write(markers.join("ken-1"), format!("{}\n", repo.wt.display())).unwrap();
        fs::create_dir_all(repo.wt.join("tmp/lane-mail/KEN-1")).unwrap();
        let stop = isolated()
            .args(["turn-end", "--hook-dir"])
            .arg(repo.wt.join(".codex/hooks"))
            .env("ORCH_STATE_DIR", &repo.state)
            .env("LANE_MAIL_ITEM", "KEN-1")
            .env("LANE_MAIL_CLI", skills().join("mailbox/scripts/lane-mail"))
            .stdin(std::process::Stdio::null())
            .current_dir(&repo.wt)
            .output()
            .unwrap();
        assert_eq!(stop.status.code(), Some(2), "{}", stderr(&stop));
        assert!(
            stderr(&stop).contains(&format!(
                "landing-step=restack-before-push head={}",
                repo.head()
            )),
            "{}",
            stderr(&stop)
        );

        let push = repo.op(json!({"op":"record-push","mode":"branch","worktree":repo.wt,"args":["--set-upstream"]}));
        assert!(push.status.success(), "{}", stderr(&push));
        assert!(repo.read().get("restack_landing").is_none());
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    /// merge-pr-restack.md admits the restacked tree's validation through a
    /// dev round the controller begins after the landing. That round must
    /// not spend the landing: an interrupted publication still owes the
    /// restacked head until a push confirms it.
    #[test]
    fn a_restack_validation_round_keeps_the_landing_until_the_push_confirms() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        assert_eq!(exit(&repo.push("branch")), Some(0));
        let published = repo.head();
        repo.advance("base-moved");
        let admit = repo.op(
            json!({"op":"record-push","mode":"check-live-round","worktree":repo.wt,"landing":true}),
        );
        assert_eq!(exit(&admit), Some(0), "{}", stderr(&admit));
        let restack = program(worktree_cli())
            .args(["create", "KEN-1", "--restack"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(restack.status.success(), "{}", stderr(&restack));
        let restacked = repo.head();
        assert_ne!(restacked, published);

        let begun = result(&repo.op(json!({"op":"begin-round","kind":"dev"})));
        let round = begun["report"]["round_id"].as_str().unwrap().to_owned();
        assert_eq!(repo.read()["dev_round_id"], round);
        let markers = repo.main.join(".git/lane-mail");
        fs::create_dir_all(&markers).unwrap();
        fs::write(markers.join("ken-1"), format!("{}\n", repo.wt.display())).unwrap();
        fs::create_dir_all(repo.wt.join("tmp/lane-mail/KEN-1")).unwrap();
        let stop = || {
            isolated()
                .args(["turn-end", "--hook-dir"])
                .arg(repo.wt.join(".codex/hooks"))
                .env("ORCH_STATE_DIR", &repo.state)
                .env("LANE_MAIL_ITEM", "KEN-1")
                .env("LANE_MAIL_CLI", skills().join("mailbox/scripts/lane-mail"))
                .stdin(std::process::Stdio::null())
                .current_dir(&repo.wt)
                .output()
                .unwrap()
        };
        let held = format!("landing-step=restack-before-push head={restacked}");
        let open = stop();
        assert_eq!(open.status.code(), Some(2), "{}", stderr(&open));
        assert!(stderr(&open).contains(&held), "{}", stderr(&open));
        let closed = repo.op(json!({"op":"accept-result","round_id":round,"outcome":"pass"}));
        assert_eq!(result(&closed)["report"]["outcome"], "pass");

        let hook = repo.main.join(".git/hooks/pre-push");
        write_executable(
            &hook,
            "#!/bin/sh\nprintf 'pre-push: result=1\\n' >&2\nexit 1\n",
        );
        let refused = result(&repo.push("branch"));
        assert_eq!(refused["push"]["status"], "failed");
        assert_eq!(repo.remote("ken-1"), published);
        let interrupted = stop();
        assert_eq!(
            interrupted.status.code(),
            Some(2),
            "{}",
            stderr(&interrupted)
        );
        assert!(
            stderr(&interrupted).contains(&held),
            "{}",
            stderr(&interrupted)
        );

        fs::remove_file(hook).unwrap();
        let confirmed = result(&repo.push("branch"));
        assert_eq!(confirmed["push"]["status"], "confirmed");
        assert_eq!(repo.remote("ken-1"), restacked);
        assert!(repo.read().get("restack_landing").is_none());
    }

    const MAIN_RULES: &str = "repos/o/r/rules/branches/main?per_page=100&page=1";
    const MAIN_REF: &str = "repos/o/r/branches/main";

    fn queue_tool_path(repo: &Repo) -> String {
        let tools = repo.root.join("queue-tools");
        fs::create_dir_all(&tools).unwrap();
        write_executable(
            &tools.join("gh"),
            format!(
                r#"#!/bin/sh
if test "$1" = api && test "$3" = --paginate && test "$4" = --jq; then
    case "$2" in
        'repos/{{owner}}/{{repo}}/rules/branches/'*)
            branch=${{2##*/}}
            jq -r --arg path "repos/o/r/rules/branches/$branch?per_page=100&page=1" '.[$path].body | '"$5" "$GH_FAKE_REPLIES"
            exit $?
            ;;
    esac
fi
exec '{}' "$@"
"#,
                support::fixtures().join("validate-gh/gh").display(),
            ),
        );
        tool_path(&[&tools, &repo.root.join("bin")])
    }

    fn queue_origin(repo: &Repo) {
        repo.link_agents();
        repo.record(json!({}));
        // Git uses the local bare repository. The GitHub rules stub names
        // the same configured forge repository as the publication target.
        let forge = "https://github.com/o/r.git";
        let origin = repo.root.join("origin.git");
        git(
            &repo.main,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                forge,
            ],
        );
        git(&repo.main, &["remote", "set-url", "origin", forge]);
    }

    fn queue_pull(head: &str, base: &str, target: &str) -> Value {
        json!({"number": 1, "state": "OPEN", "headRefOid": head, "baseRefName": target, "baseRefOid": base})
    }

    fn queue_arm(head: &str) -> Value {
        json!({"body": {"data": {"repository": {"pullRequest": {
            "state": "OPEN", "headRefOid": head, "headRefName": "ken-1",
            "autoMergeRequest": null, "mergeStateStatus": "CLEAN",
            "isInMergeQueue": false, "mergeQueueEntry": null
        }}}}})
    }

    fn queue_rules(head: &str, base: &str) -> Value {
        queue_rules_at(head, base, "main")
    }

    fn queue_rules_at(head: &str, base: &str, target: &str) -> Value {
        let pull = queue_pull(head, base, target);
        let rules = format!("repos/o/r/rules/branches/{target}?per_page=100&page=1");
        let branch = format!("repos/o/r/branches/{target}");
        json!({
            "repo view": {"text": "o/r\n"},
            "pr view --json": {"body": pull},
            "pr view 1": {"body": pull},
            "graphql number=1 cursor=": queue_arm(head),
            rules: {"body": [
                {"type": "merge_queue"},
                {"type": "required_status_checks",
                 "parameters": {"required_status_checks": [{"context": "CI"}]}},
            ]},
            branch: {"body": {
                "commit": {"sha": base, "commit": {"committer": null}},
                "protected": false,
                "protection": {"required_status_checks": {"contexts": [], "checks": []}},
            }},
        })
    }

    fn admit_queue_deferral(repo: &Repo, at_moved_base: bool, staged: bool) -> (Value, String) {
        queue_origin(repo);
        let source = (0..100)
            .map(|n| format!("fn fixture_{n}() {{}}\n"))
            .collect::<String>();
        let original = if staged {
            fs::write(repo.wt.join("source.rs"), source).unwrap();
            git(&repo.wt, &["add", "source.rs"]);
            repo.head()
        } else {
            commit(&repo.wt, "source.rs", &source, "add source")
        };
        let base = if at_moved_base {
            let base = repo.advance("upstream");
            git(&repo.wt, &["rebase", "origin/main"]);
            assert_ne!(repo.head(), original);
            base
        } else {
            repo.remote("main")
        };
        let head = repo.head();

        let replies = repo.root.join("gh.json");
        let rules = queue_rules(&head, &base);
        fs::write(&replies, rules.to_string()).unwrap();
        let gh_log = repo.root.join("gh.log");
        let path = queue_tool_path(repo);
        let env = queue_env(&path, &replies, &gh_log);
        let begun = result(&repo.op(json!({"op": "begin-round", "kind": "dev"})));
        let round = &begun["report"]["round_id"];
        let admission = result(&repo.op(json!({
            "op": "record-validation-admission", "round_id": round
        })));
        let id = admission["report"]["run_id"].as_str().unwrap();
        let run = isolated()
            .args(["--state-dir", repo.state.to_str().unwrap()])
            .args(["validate", "entry", "--worktree", repo.wt.to_str().unwrap()])
            .args(["--run-id", id, "--foreground", "--poll", "1"])
            .current_dir(&repo.wt)
            .envs(env)
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", stderr(&run));
        let state = repo.read();
        let stage = state["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|stage| stage["kind"] == "validate" && stage["round_id"] == *round)
            .unwrap();
        assert_eq!(stage["outcome"], "pass");
        assert_eq!(stage["job"]["runner"], "none");
        let proof = &stage["proof"];
        assert_eq!(proof["base"], "");
        assert_eq!(proof["ci_event"], "merge_group");
        assert_eq!(proof["head"], head);

        if staged {
            assert_ne!(proof["tree"], git(&repo.wt, &["rev-parse", "HEAD^{tree}"]));
            git(&repo.wt, &["commit", "-qm", "add the validated source"]);
            assert_eq!(proof["tree"], git(&repo.wt, &["rev-parse", "HEAD^{tree}"]));
        }
        result(&repo.op(json!({"op": "accept-result", "round_id": round, "outcome": "pass"})));
        assert_eq!(proof["queue_deferred"], base);
        (rules, stage["run_dir"].as_str().unwrap().to_owned())
    }

    fn queue_env<'a>(
        path: &'a str,
        replies: &'a Path,
        log: &'a Path,
    ) -> [(&'static str, &'a str); 7] {
        [
            ("PATH", path),
            ("GH_FAKE_REPLIES", replies.to_str().unwrap()),
            ("GH_FAKE_LOG", log.to_str().unwrap()),
            ("GH_REPO", "o/r"),
            ("DEV_VALIDATE_CI_CONTEXT", "CI"),
            ("DEV_VALIDATE_CMD", "exit 1"),
            (
                "DEV_VALIDATE_SELECTION_CMD",
                "test \"$DEV_VALIDATE_SCOPED\" = false && echo selection=subset",
            ),
        ]
    }

    const FINAL_SELECTOR: &str = r#"
        set -eu
        if test "$DEV_VALIDATE_SCOPED" != true; then
            echo selection=subset
            exit 0
        fi
        test "$DEV_VALIDATE_MODE" = ci
        test "$DEV_VALIDATE_CI_EVENT/$DEV_VALIDATE_CI_ADMISSION" = merge_group/admitted
        jq -e --arg base "$DEV_VALIDATE_BASE" --arg tree "$(git rev-parse HEAD^{tree})" '
            .purpose == "final-publication" and .base == $base and .tree == $tree
        ' "$DEV_VALIDATE_MERGE_GROUP_CONTEXT" >/dev/null
        cmp "$DEV_VALIDATE_PATHS" tmp/expected-paths
        if test "$(wc -l < "$DEV_VALIDATE_PATHS")" = 19; then
            lane=cargo-clippy-cloud-all-targets
            cargo clippy -p hyprtrade-app --features cloud --all-targets
        else
            lane=cargo-fmt-all-check
            cargo fmt --all --check
        fi
        printf 'validate: lanes=%s selection=subset\n' "$lane"
    "#;

    const SELECTED_CARGO: &str = r#"#!/bin/sh
set -eu
printf 'cargo %s\n' "$*" >> tmp/executed-rows
test ! -e tmp/fail-final
if test -e tmp/move-during-final; then
    echo drift >> "$(head -n 1 "$DEV_VALIDATE_PATHS")"
fi
"#;

    struct FinalQueue {
        repo: Repo,
        path: String,
        replies: PathBuf,
        log: PathBuf,
        base: String,
        head: String,
        tree: String,
    }

    impl FinalQueue {
        fn new(paths: &[String]) -> Self {
            let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
            queue_origin(&repo);
            let base = repo.remote("main");
            git(&repo.wt, &["reset", "--hard", &base]);
            git(
                &repo.wt,
                &["commit", "--allow-empty", "-qm", "same-tree comparison"],
            );
            for path in paths {
                let file = repo.wt.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "pub fn fixture() {}\n".repeat(100)).unwrap();
            }
            git(&repo.wt, &["add", "."]);
            git(&repo.wt, &["commit", "-qm", "selector input"]);
            fs::write(
                repo.wt.join("tmp/expected-paths"),
                format!("{}\n", paths.join("\n")),
            )
            .unwrap();
            let head = repo.head();
            let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
            let replies = repo.root.join("gh.json");
            fs::write(&replies, queue_rules(&head, &base).to_string()).unwrap();
            let path = queue_tool_path(&repo);
            write_executable(&repo.root.join("queue-tools/cargo"), SELECTED_CARGO);
            Self {
                path,
                log: repo.root.join("gh.log"),
                repo,
                replies,
                base,
                head,
                tree,
            }
        }

        fn env(&self) -> Vec<(&str, &str)> {
            let mut env = queue_env(&self.path, &self.replies, &self.log).to_vec();
            env[6].1 = FINAL_SELECTOR;
            env.push(("DEV_VALIDATE_RANGE_CMD", "echo ordinary-proof"));
            env
        }

        fn round(&self, final_round: bool) -> (Output, Value) {
            self.round_at(final_round, "main")
        }

        fn round_at(&self, final_round: bool, target: &str) -> (Output, Value) {
            let repo = &self.repo;
            let begun = result(&repo.op(json!({"op": "begin-round", "kind": "dev"})));
            let round = &begun["report"]["round_id"];
            let admission = result(&repo.op(json!({
                "op": "record-validation-admission", "round_id": round,
            })));
            let id = admission["report"]["run_id"].as_str().unwrap();
            let mut cmd = isolated();
            cmd.args(["--state-dir", repo.state.to_str().unwrap()])
                .args(["validate", "entry", "--worktree", repo.wt.to_str().unwrap()])
                .args([
                    "--run-id",
                    id,
                    "--foreground",
                    "--poll",
                    "1",
                    "--base",
                    &self.base,
                ]);
            if final_round {
                cmd.args([
                    "--validate-mode",
                    "ci",
                    "--final-head",
                    &self.head,
                    "--final-target",
                    target,
                    "--final-pr",
                    "1",
                ]);
            }
            let run = cmd.current_dir(&repo.wt).envs(self.env()).output().unwrap();
            let doc = repo.read();
            let stage = doc["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|stage| stage["kind"] == "validate" && stage["round_id"] == *round)
                .unwrap_or_else(|| panic!("no validation stage: {}", stderr(&run)))
                .clone();
            let outcome = if run.status.success() { "pass" } else { "fail" };
            result(&repo.op(json!({"op": "accept-result", "round_id": round, "outcome": outcome})));
            (run, stage)
        }

        fn send(&self, intermediate: bool) -> Output {
            self.repo.op_env(
                &self.repo.item,
                &json!({
                    "op": "record-push", "mode": "branch", "worktree": self.repo.wt,
                    "intermediate": intermediate,
                }),
                &self.env(),
            )
        }

        fn numbered_transport(&self) -> String {
            let forge = "https://github.com/o/r.git";
            let origin = self.repo.root.join("origin.git");
            git(
                &self.repo.main,
                &[
                    "push",
                    "-q",
                    "origin",
                    &format!("{}:refs/heads/ken-1", self.base),
                ],
            );
            git(
                &self.repo.main,
                &[
                    "config",
                    "--unset",
                    &format!("url.{}.insteadOf", origin.display()),
                ],
            );
            let tools = self.repo.root.join("numbered-tools");
            fs::create_dir_all(&tools).unwrap();
            let native_git = program("sh")
                .args(["-c", "command -v git"])
                .output()
                .unwrap();
            assert!(native_git.status.success());
            let native_git = agent_runtime::host::stdout_text(&native_git);
            // Leave the advertised URL visible to the destination check.
            write_executable(
                &tools.join("git"),
                format!(
                    r#"#!/bin/sh
for arg; do
  case "$arg" in
    fetch|ls-remote|push) exec '{native_git}' -c 'url.{origin}.insteadOf={forge}' "$@" ;;
    get-url) break ;;
  esac
done
exec '{native_git}' "$@"
"#,
                    origin = origin.display()
                ),
            );
            // GH_REPO overrides the saved default for a numbered PR lookup.
            // https://cli.github.com/manual/gh_help_environment
            // https://cli.github.com/manual/gh_repo_set-default
            write_executable(
                &tools.join("gh"),
                format!(
                    r#"#!/bin/sh
case "$*" in
  'api user --include --jq .login'*) printf 'HTTP/2 200 OK\n\nfixture\n'; exit 0 ;;
  'api --hostname github.com repos/o/r/pulls/1') set -- api repos/o/r/pulls/1 ;;
  'pr view 1 '*)
    if test "${{GH_REPO:-}}" != github.com/o/r && test "$(git config --get remote.secondary.gh-resolved)" = base; then
      exec jq -c '."secondary pull"' "$GH_FAKE_REPLIES"
    fi ;;
  'repo view '*)
    if test "$(git config --get remote.secondary.gh-resolved)" = base; then
      printf 'o/secondary\n'; exit 0
    fi ;;
esac
exec '{queue_gh}' "$@"
"#,
                    queue_gh = self.repo.root.join("queue-tools/gh").display()
                ),
            );
            tool_path(&[
                &tools,
                &self.repo.root.join("queue-tools"),
                &self.repo.root.join("bin"),
            ])
        }

        fn numbered_rules(&self) -> Value {
            let mut rules = queue_rules(&self.base, &self.base);
            rules["repos/o/r/pulls/1"]["body"] = json!({
                "number": 1, "state": "open", "title": "Fix", "body": null,
                "merged_at": null, "merge_commit_sha": null, "author_association": "OWNER",
                "head": {"sha": self.base, "ref": "ken-1", "repo": {
                    "full_name": "o/r", "owner": {"login": "o", "type": "User"}
                }},
                "base": {"ref": "main", "sha": self.base}, "user": null,
            });
            rules
        }

        fn send_numbered(&self, path: &str, extra: &[(&str, &str)]) -> Output {
            let mut env = self.env();
            env[0].1 = path;
            env.extend_from_slice(extra);
            self.repo.op_env(
                &self.repo.item,
                &json!({"op":"record-push", "mode":"branch", "worktree":self.repo.wt,
                        "pr_number":1, "intermediate":true}),
                &env,
            )
        }

        fn arm_check(&self) -> Output {
            self.arm_head(&self.head)
        }

        fn arm_head(&self, head: &str) -> Output {
            self.arm_env(head, &self.env())
        }

        fn arm_env(&self, head: &str, env: &[(&str, &str)]) -> Output {
            self.repo.op_env(
                &self.repo.item,
                &json!({
                    "op": "record-push", "mode": "check-final-head", "worktree": self.repo.main,
                    "pr_number": 1, "head": head,
                }),
                env,
            )
        }

        fn refuses_stale(&self, head: &str, comparison: &str) {
            for out in [self.send(false), self.arm_head(head)] {
                let refusal = refusal(&out);
                assert!(refusal.contains("cause=missing-final-proof"), "{refusal}");
                assert!(refusal.contains(&format!("head={head}")), "{refusal}");
                assert!(refusal.contains(&format!("base={comparison}")), "{refusal}");
            }
        }
    }

    #[test]
    fn final_queue_selector_runs_the_uncovered_cloud_and_format_rows_before_publication() {
        for (paths, command) in [
            (
                (0..19)
                    .map(|path| format!("crates/app/src/file_{path:02}.rs"))
                    .collect(),
                "cargo clippy -p hyprtrade-app --features cloud --all-targets",
            ),
            (
                vec!["crates/app/tests/test_only.rs".to_owned()],
                "cargo fmt --all --check",
            ),
        ] {
            let fixture = FinalQueue::new(&paths);
            let target = if paths.len() == 19 {
                let (_, intermediate) = fixture.round(false);
                assert_eq!(intermediate["job"]["runner"], "none");
                "main"
            } else {
                // The PR targets release while the configured transport
                // default main has work this candidate has never seen.
                fixture.repo.advance("main-only");
                git(
                    &fixture.repo.main,
                    &[
                        "push",
                        "-q",
                        "origin",
                        &format!("{}:refs/heads/release", fixture.base),
                    ],
                );
                git(
                    &fixture.repo.main,
                    &["update-ref", "-d", "refs/remotes/origin/release"],
                );
                fs::write(
                    &fixture.replies,
                    queue_rules_at(&fixture.head, &fixture.base, "release").to_string(),
                )
                .unwrap();
                "release"
            };
            let no_queue = |rules: &mut Value| {
                rules[format!("repos/o/r/rules/branches/{target}?per_page=100&page=1")]["body"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|rule| rule["type"] != "merge_queue");
            };
            if target == "release" {
                let mut rules = queue_rules_at(&fixture.head, &fixture.base, target);
                no_queue(&mut rules);
                fs::write(&fixture.replies, rules.to_string()).unwrap();
                assert_eq!(
                    result(&fixture.arm_check())["validation"]["status"],
                    "not-required"
                );
                fs::write(
                    &fixture.replies,
                    queue_rules_at(&fixture.head, &fixture.base, target).to_string(),
                )
                .unwrap();
            }
            let receipt = fixture.repo.wt.join("tmp/executed-rows");
            assert!(!receipt.exists());
            for answer in [fixture.send(false), fixture.arm_check()] {
                let error = refusal(&answer);
                assert!(error.contains("cause=missing-final-proof"), "{error}");
                assert!(error.contains(&format!("base={}", fixture.base)), "{error}");
            }
            assert!(fixture.repo.remote("ken-1").is_empty());
            let (run, stage) = fixture.round_at(true, target);
            assert!(run.status.success(), "{}", stderr(&run));
            assert_eq!(stage["job"]["runner"], "attached");
            assert_eq!(stage["outcome"], "pass");
            let proof = &stage["proof"];
            assert_eq!(proof["head"], fixture.head);
            assert_eq!(proof["tree"], fixture.tree);
            assert_eq!(proof["base"], fixture.base);
            assert_eq!(proof["ci_event"], "merge_group");
            assert_eq!(fs::read_to_string(&receipt).unwrap().trim(), command);

            if paths.len() == 19 {
                git(
                    &fixture.repo.wt,
                    &["commit", "--amend", "-qm", "same-tree head"],
                );
                let moved = fixture.repo.head();
                assert_ne!(moved, fixture.head);
                assert_eq!(
                    git(&fixture.repo.wt, &["rev-parse", "HEAD^{tree}"]),
                    fixture.tree
                );
                fs::write(
                    &fixture.replies,
                    queue_rules(&moved, &fixture.base).to_string(),
                )
                .unwrap();
                fixture.refuses_stale(&moved, &fixture.base);
                assert!(fixture.repo.remote("ken-1").is_empty());
                git(&fixture.repo.wt, &["reset", "--hard", &fixture.head]);
            }

            if target == "release" {
                // A complementary pass leaves the hosted rows to this
                // queue. If the queue rule goes away, ordinary worker
                // coverage is owed on the very same candidate.
                let mut rules = queue_rules_at(&fixture.head, &fixture.base, target);
                no_queue(&mut rules);
                fs::write(&fixture.replies, rules.to_string()).unwrap();
                for out in [fixture.send(false), fixture.arm_check()] {
                    let held = refusal(&out);
                    assert!(held.contains("cause=unproved"), "{held}");
                }
                assert!(fixture.repo.remote("ken-1").is_empty());
                let (run, ordinary) = fixture.round_at(false, target);
                assert!(run.status.success(), "{}", stderr(&run));
                assert_eq!(ordinary["proof"]["mode"], "range");
                assert_eq!(
                    result(&fixture.arm_check())["validation"]["status"],
                    "not-required"
                );
                let sent = result(&fixture.send(false));
                assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
                assert_eq!(sent["attempt"]["commit"], fixture.head);
                assert_ne!(sent["validation"]["required_ci"], "pending");
                assert_eq!(fixture.repo.remote("ken-1"), fixture.head);
            }

            let tip = fixture.repo.advance("upstream-after-proof");
            if target == "release" {
                git(
                    &fixture.repo.main,
                    &["push", "-q", "origin", &format!("{tip}:refs/heads/release")],
                );
            }
            fs::write(
                &fixture.replies,
                queue_rules_at(&fixture.head, &tip, target).to_string(),
            )
            .unwrap();
            let arm = result(&fixture.arm_check());
            assert_eq!(arm["validation"]["status"], "passed");
            assert_eq!(arm["head"], fixture.head);
            let mut rules = queue_rules_at(&fixture.head, &tip, target);
            rules["graphql number=1 cursor="]["body"]["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
                json!({"enabledAt": "2026-12-25T17:00:00Z"});
            fs::write(&fixture.replies, rules.to_string()).unwrap();
            let sent = result(&fixture.send(false));
            assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
            assert_eq!(sent["validation"]["required_ci"], "pending");
            assert_eq!(sent["validation"]["run_dir"], stage["run_dir"]);
            assert_eq!(fixture.repo.remote("ken-1"), fixture.head);
            if paths.len() == 19 {
                let compared = git(&fixture.repo.wt, &["rev-parse", "HEAD^"]);
                assert_ne!(compared, fixture.base);
                assert_eq!(
                    git(
                        &fixture.repo.wt,
                        &["rev-parse", &format!("{compared}^{{tree}}")]
                    ),
                    git(
                        &fixture.repo.wt,
                        &["rev-parse", &format!("{}^{{tree}}", fixture.base)]
                    ),
                );
                git(
                    &fixture.repo.main,
                    &[
                        "push",
                        "-q",
                        "--force-with-lease",
                        "origin",
                        &format!("{compared}:refs/heads/main"),
                    ],
                );
                fs::write(
                    &fixture.replies,
                    queue_rules(&fixture.head, &compared).to_string(),
                )
                .unwrap();
                fixture.refuses_stale(&fixture.head, &compared);
            }
            assert_eq!(fs::read_to_string(receipt).unwrap().trim(), command);
        }
    }

    #[test]
    fn a_failed_or_drifted_final_selector_cannot_publish_or_arm_the_head() {
        for marker in ["fail-final", "move-during-final"] {
            let fixture = FinalQueue::new(&["crates/app/tests/test_only.rs".to_owned()]);
            fs::write(fixture.repo.wt.join("tmp").join(marker), "").unwrap();
            let (run, stage) = fixture.round(true);
            assert!(!run.status.success());
            assert_ne!(stage["outcome"], "pass", "{stage}");
            assert_eq!(stage["job"]["runner"], "attached");
            let receipt = fs::read_to_string(fixture.repo.wt.join("tmp/executed-rows")).unwrap();
            assert_eq!(receipt.trim(), "cargo fmt --all --check");
            for answer in [fixture.send(false), fixture.arm_check()] {
                let error = refusal(&answer);
                assert!(error.contains("cause=missing-final-proof"), "{error}");
            }
            assert!(fixture.repo.remote("ken-1").is_empty());
        }
    }

    #[test]
    fn an_unread_live_target_or_queue_policy_refuses_final_head() {
        let fixture = FinalQueue::new(&["crates/app/tests/test_only.rs".to_owned()]);
        let mut rules = queue_rules(&fixture.head, &fixture.base);
        rules.as_object_mut().unwrap().remove(MAIN_REF);
        fs::write(&fixture.replies, rules.to_string()).unwrap();
        let unread = refusal(&fixture.arm_check());
        assert!(unread.contains("read=final-publication-target"), "{unread}");
        fs::write(
            &fixture.replies,
            queue_rules(&fixture.head, &fixture.base).to_string(),
        )
        .unwrap();
        let missing_reader = fixture.repo.root.join("unavailable").join("harness-only");
        let mut env = fixture.env().to_vec();
        env.push(("CHANGE_SCOPE_PATHS_CLI", missing_reader.to_str().unwrap()));
        let unread = refusal(&fixture.arm_env(&fixture.head, &env));
        assert!(unread.contains("read=ci-target-policy"), "{unread}");
    }

    #[test]
    fn intermediate_queue_deferral_requires_the_pull_request_to_be_unarmed_and_unqueued() {
        let fixture = FinalQueue::new(&["crates/app/tests/test_only.rs".to_owned()]);
        let (_, intermediate) = fixture.round(false);
        assert_eq!(intermediate["job"]["runner"], "none");
        for (field, value) in [
            (
                "autoMergeRequest",
                json!({"enabledAt": "2026-12-25T17:00:00Z"}),
            ),
            ("isInMergeQueue", json!(true)),
        ] {
            let mut rules = queue_rules(&fixture.head, &fixture.base);
            rules["graphql number=1 cursor="]["body"]["data"]["repository"]["pullRequest"][field] =
                value;
            fs::write(&fixture.replies, rules.to_string()).unwrap();
            let held = result(&fixture.send(true));
            assert_eq!(held["attempt"]["outcome"], "not-landed", "{held}");
            let error = held["push"]["stderr"].as_str().unwrap();
            assert!(error.contains("pr-armed-or-queued"), "{error}");
            assert!(fixture.repo.remote("ken-1").is_empty());
            for recovery in [
                json!({"op":"record-push", "mode":"branch", "preserve":true, "worktree":fixture.repo.wt}),
                json!({"op":"record-push", "mode":"checkpoint", "args":["--no-rebase"], "worktree":fixture.repo.wt}),
            ] {
                let held = result(&fixture.repo.op_env(
                    &fixture.repo.item,
                    &recovery,
                    &fixture.env(),
                ));
                assert_eq!(held["attempt"]["outcome"], "not-landed", "{held}");
                assert!(
                    held["push"]["stderr"]
                        .as_str()
                        .unwrap()
                        .contains("pr-armed-or-queued"),
                    "{held}"
                );
            }
        }
        fs::write(
            &fixture.replies,
            queue_rules(&fixture.head, &fixture.base).to_string(),
        )
        .unwrap();
        let sent = result(&fixture.send(true));
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(fixture.repo.remote("ken-1"), fixture.head);
        assert!(!fixture.repo.wt.join("tmp/executed-rows").exists());
        assert!(refusal(&fixture.arm_check()).contains("cause=missing-final-proof"));

        let mut rules = queue_rules(&fixture.head, &fixture.base);
        rules[MAIN_RULES]["body"]
            .as_array_mut()
            .unwrap()
            .retain(|rule| rule["type"] != "merge_queue");
        rules["graphql number=1 cursor="]["body"]["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"enabledAt": "2026-12-25T17:00:00Z"});
        fs::write(&fixture.replies, rules.to_string()).unwrap();
        let held = refusal(&fixture.arm_check());
        assert!(held.contains("cause=unproved"), "{held}");
        let recovery = commit(
            &fixture.repo.wt,
            "recovery.rs",
            "pub fn recover() {}\n",
            "recovery candidate",
        );
        assert_ne!(
            git(
                &fixture.repo.wt,
                &["rev-parse", &format!("{recovery}^{{tree}}")]
            ),
            fixture.tree
        );
        for recovery in [
            json!({"op":"record-push", "mode":"branch", "preserve":true, "worktree":fixture.repo.wt}),
            json!({"op":"record-push", "mode":"checkpoint", "args":["--no-rebase"], "worktree":fixture.repo.wt}),
        ] {
            let held = result(
                &fixture
                    .repo
                    .op_env(&fixture.repo.item, &recovery, &fixture.env()),
            );
            assert_eq!(held["attempt"]["outcome"], "not-landed", "{held}");
            assert!(
                held["push"]["stderr"]
                    .as_str()
                    .unwrap()
                    .contains("pr-armed-or-queued"),
                "{held}"
            );
        }
        assert_eq!(fixture.repo.remote("ken-1"), fixture.head);
    }

    #[test]
    fn a_numbered_intermediate_send_reads_origin_with_a_different_gh_default() {
        let fixture = FinalQueue::new(&["crates/app/tests/test_only.rs".to_owned()]);
        let (run, stage) = fixture.round(false);
        assert!(run.status.success(), "{}", stderr(&run));
        assert_eq!(stage["job"]["runner"], "none");
        let path = fixture.numbered_transport();
        git(
            &fixture.repo.main,
            &[
                "remote",
                "add",
                "secondary",
                "https://github.com/o/secondary.git",
            ],
        );
        git(
            &fixture.repo.main,
            &["config", "remote.secondary.gh-resolved", "base"],
        );
        let mut rules = fixture.numbered_rules();
        rules["secondary pull"] = queue_pull(&fixture.base, &fixture.base, "release");
        fs::write(&fixture.replies, rules.to_string()).unwrap();

        let sent = result(&fixture.send_numbered(&path, &[]));
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["validation"]["required_ci"], "pending", "{sent}");
        assert_eq!(
            git(
                &fixture.repo.root.join("origin.git"),
                &["rev-parse", "refs/heads/ken-1"]
            ),
            fixture.head
        );
    }

    #[test]
    fn an_armed_numbered_intermediate_send_refuses_after_live_queue_coverage_ends() {
        let fixture = FinalQueue::new(&["crates/app/tests/test_only.rs".to_owned()]);
        let (run, stage) = fixture.round(false);
        assert!(run.status.success(), "{}", stderr(&run));
        assert_eq!(stage["job"]["runner"], "none");
        let path = fixture.numbered_transport();
        let mut rules = fixture.numbered_rules();
        rules["graphql number=1 cursor="]["body"]["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"enabledAt": "2026-12-25T17:00:00Z"});
        fs::write(&fixture.replies, rules.to_string()).unwrap();
        rules[MAIN_RULES]["body"]
            .as_array_mut()
            .unwrap()
            .retain(|rule| rule["type"] != "merge_queue");
        let without_queue = fixture.repo.root.join("without-queue.json");
        fs::write(&without_queue, rules.to_string()).unwrap();
        let transport = fixture.repo.root.join("bin/drop-queue-on-send");
        write_executable(
            &transport,
            format!(
                r#"#!/bin/sh
if [ "$1" = push ] && [ "$2" != --help ]; then
  cp '{}' "$GH_FAKE_REPLIES" || exit 1
fi
exec '{}' "$@"
"#,
                without_queue.display(),
                worktree_cli().display()
            ),
        );

        let held =
            result(&fixture.send_numbered(&path, &[("WORKTREE_CLI", transport.to_str().unwrap())]));
        assert_eq!(held["attempt"]["outcome"], "not-landed", "{held}");
        let diagnostic = held["push"]["stderr"].as_str().unwrap();
        assert!(diagnostic.contains("pr-armed-or-queued"), "{diagnostic}");
        assert_eq!(
            git(
                &fixture.repo.root.join("origin.git"),
                &["rev-parse", "refs/heads/ken-1"]
            ),
            fixture.base
        );
    }

    #[test]
    fn a_queue_deferred_dev_run_without_a_requested_base_proves_branch_publication() {
        let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
        admit_queue_deferral(&repo, true, false);
        let head = repo.head();
        let path = queue_tool_path(&repo);
        let replies = repo.root.join("gh.json");
        let log = repo.root.join("gh.log");
        let sent = result(&repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "intermediate": true}),
            &queue_env(&path, &replies, &log),
        ));
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["attempt"]["commit"], head);
        assert_eq!(repo.remote("ken-1"), head);
    }

    fn push_with_unreadable_snapshot(
        keep_older_proof: bool,
        corrupt: bool,
    ) -> (Repo, Output, bool) {
        let repo = Repo::with_clone("KEN-1", "ORCH_DELIVERY = \"pr\"\n", true);
        admit_queue_deferral(&repo, false, false);
        let mut state = repo.read();
        let stages = state["stages"].as_array_mut().unwrap();
        let position = stages
            .iter()
            .rposition(|stage| stage["kind"] == "validate")
            .unwrap();
        let mut newer = stages[position].clone();
        if !keep_older_proof {
            stages.remove(position);
        }

        fs::write(repo.wt.join("source.rs"), "fn superseded() {}\n").unwrap();
        git(&repo.wt, &["add", "source.rs"]);
        let tree = git(&repo.wt, &["write-tree"]);
        git(
            &repo.wt,
            &["restore", "--staged", "--worktree", "source.rs"],
        );
        let (prefix, suffix) = tree.split_at(2);
        let object = repo.main.join(".git/objects").join(prefix).join(suffix);
        fs::remove_file(&object).unwrap();
        let quiet_miss = if corrupt {
            fs::write(object, b"invalid loose object").unwrap();
            false
        } else {
            // Older Git still tries to fetch and reports the transport refusal.
            let probe = program("git")
                .current_dir(&repo.wt)
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_ALLOW_PROTOCOL", "")
                .args(["cat-file", "-e", &tree])
                .output()
                .unwrap();
            assert!(!probe.status.success(), "the snapshot must be missing");
            probe.status.code() == Some(1) && probe.stderr.is_empty()
        };
        let start = newer["end"].as_u64().unwrap() + 1;
        newer["start"] = json!(start);
        newer["end"] = json!(start + 1);
        newer["run_dir"] = json!(repo.wt.join("tmp/dev-validate-newer"));
        newer["proof"]["tree"] = json!(tree);
        stages.push(newer);
        repo.record(state);

        let path = queue_tool_path(&repo);
        let replies = repo.root.join("gh.json");
        let log = repo.root.join("gh.log");
        let out = repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "intermediate": true}),
            &queue_env(&path, &replies, &log),
        );
        (repo, out, quiet_miss)
    }

    fn assert_unreadable_snapshot(repo: &Repo, out: &Output) {
        let reason = refusal(out);
        assert!(
            reason.starts_with("orch-runtime: validate-unreadable read=restack object"),
            "{reason}"
        );
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn a_missing_snapshot_leaves_older_queue_proof_available() {
        let (repo, out, quiet_miss) = push_with_unreadable_snapshot(true, false);
        if !quiet_miss {
            assert_unreadable_snapshot(&repo, &out);
            return;
        }
        let sent = result(&out);
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    #[test]
    fn a_missing_snapshot_without_older_queue_proof_leaves_the_head_unproved() {
        let (repo, out, quiet_miss) = push_with_unreadable_snapshot(false, false);
        if !quiet_miss {
            assert_unreadable_snapshot(&repo, &out);
            return;
        }
        let reason = refusal(&out);
        assert!(
            reason.starts_with("orch-runtime: selector-worker-unproved "),
            "{reason}"
        );
        assert!(reason.contains("cause=unproved"), "{reason}");
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn a_corrupt_snapshot_refuses_publication_as_unreadable() {
        let (repo, out, _) = push_with_unreadable_snapshot(true, true);
        assert_unreadable_snapshot(&repo, &out);
    }

    #[test]
    fn retrying_a_sent_queue_candidate_recovers_pending_ci_for_the_confirmed_head() {
        let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
        let (_, run_dir) = admit_queue_deferral(&repo, false, false);
        let head = repo.head();
        let path = queue_tool_path(&repo);
        let replies = repo.root.join("gh.json");
        let log = repo.root.join("gh.log");
        let transport = repo.root.join("lose-push-answer");
        write_executable(
            &transport,
            format!(
                r#"#!/bin/sh
set -eu
if [ "$1" = push ] && [ "$2" != --help ]; then
    '{}' "$@"
    exit 1
fi
exec '{}' "$@"
"#,
                worktree_cli().display(),
                worktree_cli().display(),
            ),
        );
        let mut env = queue_env(&path, &replies, &log).to_vec();
        env.push(("WORKTREE_CLI", transport.to_str().unwrap()));
        let lost = result(&repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "intermediate": true}),
            &env,
        ));
        assert_eq!(lost["exit"], 75, "{lost}");
        assert!(lost["validation"].is_null(), "{lost}");
        assert_eq!(repo.remote("ken-1"), head);

        let id = &lost["attempt"]["id"];
        let wrong_ref = result(&repo.op(json!({
            "op": "record-push", "mode": "retry", "worktree": repo.wt,
            "attempt_id": id, "ref": "refs/heads/other",
        })));
        assert_eq!(
            wrong_ref["attempt"]["cause"], "branch-ref-mismatch",
            "{wrong_ref}"
        );
        assert!(wrong_ref["validation"].is_null(), "{wrong_ref}");
        let recovered = result(&repo.retry(id, &[]));
        assert_eq!(recovered["attempt"]["outcome"], "confirmed", "{recovered}");
        assert_eq!(recovered["attempt"]["commit"], head);
        assert_eq!(
            recovered["validation"],
            json!({"required_ci": "pending", "head": head, "run_dir": run_dir}),
        );
    }

    #[test]
    #[allow(
        clippy::print_stderr,
        reason = "reports the guarded queue publication fixture timing"
    )]
    fn an_admitted_queue_deferral_publishes_the_clean_restack_after_another_base_move() {
        let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
        let (mut rules, run_dir) = admit_queue_deferral(&repo, false, true);
        let old_tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
        let admit = repo.op(json!({
            "op": "record-push", "mode": "check-live-round", "worktree": repo.wt, "landing": true
        }));
        assert!(admit.status.success(), "{}", stderr(&admit));
        let restack_base = repo.advance("upstream-before-restack");
        let restack = program(worktree_cli())
            .args(["create", "KEN-1", "--restack"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        let restacked_at = std::time::Instant::now();
        assert!(restack.status.success(), "{}", stderr(&restack));
        let head = repo.head();
        assert_ne!(git(&repo.wt, &["rev-parse", "HEAD^{tree}"]), old_tree);

        let other = repo.root.join("other");
        git(
            &repo.root,
            &["clone", "-q", "--branch", "main", "origin.git", "other"],
        );
        git(&other, &["config", "gc.auto", "0"]);
        git(&other, &["config", "maintenance.auto", "false"]);
        let tip = commit(
            &other,
            "upstream-after-restack",
            "upstream\n",
            "advance again",
        );
        git(&other, &["push", "-q", "origin", "main"]);
        assert_eq!(git(&repo.wt, &["rev-parse", "origin/main"]), restack_base);
        let unseen = program("git")
            .current_dir(&repo.wt)
            .args(["cat-file", "-e", &tip])
            .status()
            .unwrap();
        assert!(!unseen.success(), "the second advance must need a fetch");

        let before = repo.read();
        let run_home = Path::new(&run_dir).parent().unwrap();
        let dirs = || fs::read_dir(run_home).unwrap().count();
        let run_count = dirs();
        let path = queue_tool_path(&repo);
        let replies = repo.root.join("gh.json");
        let log = repo.root.join("gh.log");
        rules[MAIN_REF]["body"]["commit"]["sha"] = json!(&tip);
        fs::write(&replies, rules.to_string()).unwrap();
        let latest = commit(
            &other,
            "upstream-before-send",
            "upstream\n",
            "advance at transport",
        );
        rules[MAIN_REF]["body"]["commit"]["sha"] = json!(&latest);
        let later_rules = repo.root.join("gh-later.json");
        fs::write(&later_rules, rules.to_string()).unwrap();
        let attempts = repo.root.join("queue-attempts");
        let transport = repo.root.join("worktree-transport");
        write_executable(
            &transport,
            format!(
                r#"#!/bin/sh
set -eu
if [ "$1" = push ] && [ "${{3:-}}" = --publish-queue-candidate ]; then
    printf '%s\n' "$5" >> '{}'
    if [ "$5" = '{tip}' ]; then
        git -C '{}' push -q origin main
        cp '{}' "$GH_FAKE_REPLIES"
    fi
fi
exec '{}' "$@"
"#,
                attempts.display(),
                other.display(),
                later_rules.display(),
                worktree_cli().display(),
            ),
        );
        let mut env = queue_env(&path, &replies, &log).to_vec();
        env[6].1 = "exit 99";
        env.push(("WORKTREE_CLI", transport.to_str().unwrap()));
        let sent = result(&repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "intermediate": true}),
            &env,
        ));
        let seconds = restacked_at.elapsed().as_secs_f64();
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["attempt"]["commit"], head);
        assert_eq!(
            sent["validation"],
            json!({"required_ci": "pending", "head": head, "run_dir": run_dir}),
        );
        assert_eq!(repo.remote("ken-1"), head);
        assert_eq!(repo.head(), head);
        assert_eq!(git(&repo.wt, &["rev-parse", "origin/main"]), latest);
        assert_eq!(
            fs::read_to_string(attempts).unwrap(),
            format!("{tip}\n{latest}\n")
        );
        assert!(
            sent["reconciled"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["key"] == "restack-reconcile")
        );
        assert_eq!(repo.read()["stages"], before["stages"]);
        assert_eq!(dirs(), run_count);
        eprintln!("clean restack to confirmed guarded queue push in the fixture: {seconds:.3}s");
    }

    #[test]
    fn an_admitted_queue_deferral_cannot_publish_after_rules_change_at_the_same_base() {
        let mut unexpected = Vec::new();
        for removed in ["merge_queue", "required_status_checks"] {
            let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
            let (mut rules, _) = admit_queue_deferral(&repo, false, false);
            let path = queue_tool_path(&repo);
            let replies = repo.root.join("gh.json");
            let log = repo.root.join("gh.log");
            rules[MAIN_RULES]["body"]
                .as_array_mut()
                .unwrap()
                .retain(|rule| rule["type"] != removed);
            fs::write(&replies, rules.to_string()).unwrap();
            let out = repo.op_env(
                &repo.item,
                &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
                &queue_env(&path, &replies, &log),
            );
            let error = stderr(&out);
            if out.status.success()
                || !error.contains("selector-worker-unproved")
                || !error.contains("cause=unproved")
                || !repo.remote("ken-1").is_empty()
            {
                unexpected.push(format!(
                    "removed {removed}: {error}{}",
                    String::from_utf8_lossy(&out.stdout)
                ));
            } else {
                let out = repo.op_env(
                    &repo.item,
                    &json!({
                        "op": "record-push", "mode": "branch", "worktree": repo.wt, "queue_only": true
                    }),
                    &queue_env(&path, &replies, &log),
                );
                assert!(refusal(&out).contains("cause=queue-only-ineligible"));
            }
        }
        assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
    }

    #[test]
    fn live_strict_policy_refuses_a_behind_queue_candidate_despite_cached_queue_policy() {
        let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
        let (mut rules, _) = admit_queue_deferral(&repo, false, false);
        let candidate = repo.head();
        let tip = repo.advance("upstream");
        let path = queue_tool_path(&repo);
        let replies = repo.root.join("gh.json");
        let log = repo.root.join("gh.log");
        rules[MAIN_REF]["body"]["commit"]["sha"] = json!(&tip);
        rules[MAIN_RULES]["body"][1]["parameters"]["strict_required_status_checks_policy"] =
            json!(true);
        fs::write(&replies, rules.to_string()).unwrap();
        for cache in [
            repo.map().with_file_name("kendex-base-policy"),
            repo.main.join(".git/kendex-base-policy"),
        ] {
            fs::write(cache, "main queue\n").unwrap();
        }
        let reply = result(&repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "intermediate": true}),
            &queue_env(&path, &replies, &log),
        ));
        assert_eq!(reply["attempt"]["outcome"], "not-landed", "{reply}");
        assert!(
            reply["push"]["stderr"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| line.starts_with("worktree-push-candidate-base-conflict: ")),
            "{reply}"
        );
        assert!(reply["validation"].is_null());
        assert_eq!(repo.head(), candidate);
        assert!(repo.remote("ken-1").is_empty());
    }

    #[test]
    fn a_fix_round_publishes_its_validated_tree() {
        for case in [
            "preview-retry",
            "retargeted",
            "ci",
            "ci-after-docs",
            "docs",
            "range",
            "queue",
            "merge-group-per-push",
        ] {
            fix_round_publication(case);
        }
    }

    fn fix_round_publication(case: &str) {
        let retargeted = case == "retargeted";
        let preview_retry = case == "preview-retry";
        let prior_docs = matches!(case, "ci-after-docs" | "retargeted" | "preview-retry");
        let queue = case == "queue";
        let queue_policy = queue || retargeted || preview_retry;
        let merge_group_per_push = case == "merge-group-per-push";
        let range = case == "range";
        let docs = case == "docs";
        let repo = Repo::new(
            "KEN-1",
            if queue_policy {
                "ORCH_DELIVERY = \"pr\"\n"
            } else if merge_group_per_push {
                "ORCH_DELIVERY = \"pr\"\nHARNESS_CI_QUEUE_PATHS = \"source.rs\"\nHARNESS_CI_PER_PUSH_REASON = \"fixture\"\n"
            } else {
                "ORCH_DELIVERY = \"pr\"\nHARNESS_CI_QUEUE_PATHS = \"queue-only.rs\"\nHARNESS_CI_PER_PUSH_REASON = \"fixture\"\n"
            },
        );
        repo.link_agents();
        repo.record(json!({}));
        if queue_policy {
            let forge = "https://github.com/o/r.git";
            let origin = repo.root.join("origin.git");
            git(
                &repo.main,
                &[
                    "config",
                    &format!("url.{}.insteadOf", origin.display()),
                    forge,
                ],
            );
            git(&repo.main, &["remote", "set-url", "origin", forge]);
        }
        let landing = repo.remote("main");
        if retargeted {
            // A target with the same commit still has a distinct branch identity.
            git(
                &repo.main,
                &[
                    "push",
                    "-q",
                    "origin",
                    &format!("{landing}:refs/heads/release"),
                ],
            );
        }
        let source = (0..100)
            .map(|n| format!("fn fixture_{n}() {{}}\n"))
            .collect::<String>();
        let (source_head, previous) = if prior_docs || docs {
            git(&repo.wt, &["reset", "--hard", &landing]);
            write_executable(&repo.wt.join("guide.md"), "# Guide\n");
            let first = commit(&repo.wt, "guide.md", "# Guide\n", "write a guide");
            let mut head = commit(&repo.wt, "notes.md", "# Notes\n", "write notes");
            if docs {
                head = commit(&repo.wt, "base", "reviewed change\n", "edit a suite input");
            }
            (first, head)
        } else {
            let first = commit(&repo.wt, "source.rs", &source, "add source");
            let head = commit(&repo.wt, "base", "reviewed change\n", "edit a suite input");
            (first, head)
        };
        let path = if queue_policy {
            queue_tool_path(&repo)
        } else {
            tool_path(&[
                &support::fixtures().join("validate-gh"),
                &repo.root.join("bin"),
            ])
        };
        let replies = repo.root.join("gh.json");
        let mut rules = json!({
            "repo view": {"text": "o/r\n"},
            "pr view --json": {"body": queue_pull(&previous, &landing, "main")},
            "graphql number=1 cursor=": queue_arm(&previous),
            "repos/o/r/rules/branches/main?per_page=100&page=1": {"body": [
                {"type": "required_status_checks",
                 "parameters": {"required_status_checks": [{"context": if range { "Other" } else { "CI" }}]}},
            ]},
            "repos/o/r/branches/main": {"body": {
                "commit": {"sha": landing, "commit": {"committer": null}},
                "protected": false,
                "protection": {"required_status_checks": {"contexts": [], "checks": []}},
            }},
        });
        if queue_policy || merge_group_per_push {
            rules[MAIN_RULES]["body"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"merge_queue"}));
        }
        if retargeted {
            rules["pr view --json"]["body"]["baseRefName"] = json!("release");
            rules["repos/o/r/rules/branches/release?per_page=100&page=1"] =
                rules[MAIN_RULES].clone();
            rules["repos/o/r/branches/release"] = rules[MAIN_REF].clone();
        }
        fs::write(&replies, rules.to_string()).unwrap();
        let log = repo.root.join("gh.log");
        let env = [
            ("PATH", path.as_str()),
            ("GH_FAKE_REPLIES", replies.to_str().unwrap()),
            ("GH_FAKE_LOG", log.to_str().unwrap()),
            ("GH_REPO", "o/r"),
            ("DEV_VALIDATE_CI_CONTEXT", "CI"),
            ("DEV_VALIDATE_CMD", "exit 1"),
            ("DEV_VALIDATE_RANGE_CMD", "echo range-suite"),
            (
                "FIXTURE_PREVIEW_RETRY",
                if preview_retry { "true" } else { "false" },
            ),
            (
                "DEV_VALIDATE_SELECTION_CMD",
                r#"
                if test "$DEV_VALIDATE_SCOPED" = true; then
                    echo selected >> tmp/selector-runs
                    if grep -Fxq base "$DEV_VALIDATE_PATHS"; then echo base-suite; fi
                    if grep -Fxq source.rs "$DEV_VALIDATE_PATHS"; then echo source-suite; fi
                    if grep -Fxq notes.md "$DEV_VALIDATE_PATHS"; then echo docs-suite; fi
                else
                    printf '%s\n' "$DEV_VALIDATE_BASE" > tmp/preview-base
                    printf '%s\n' "$DEV_VALIDATE_BASE" >> tmp/preview-bases
                    if test "$FIXTURE_PREVIEW_RETRY" = true && test "$DEV_VALIDATE_MODE" != docs &&
                        grep -Fxq guide.md "$DEV_VALIDATE_PATHS"; then
                        exit 1
                    fi
                    cp "$DEV_VALIDATE_PATHS" tmp/preview-paths
                    if test -n "$DEV_VALIDATE_MERGE_GROUP_CONTEXT"; then
                        cp "$DEV_VALIDATE_MERGE_GROUP_CONTEXT" tmp/preview-context.json
                    fi
                fi
                echo selection=subset
            "#,
            ),
        ];
        let wt = repo.wt.to_str().unwrap();
        let command = |args: &[&str]| {
            let mut command = isolated();
            command
                .args(["--state-dir", repo.state.to_str().unwrap()])
                .args(args)
                .current_dir(&repo.wt)
                .envs(env);
            command
        };
        let run = |args: &[&str]| {
            let out = command(args).output().unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                stderr(&out)
            );
            out
        };
        let begin = || {
            result(&repo.op(json!({"op": "begin-round", "kind": "dev"})))["report"]["round_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let validate = |round: &str, base: &str| {
            let admission = result(&repo.op(json!({
                "op": "record-validation-admission", "round_id": round
            })));
            run(&[
                "validate",
                "entry",
                "--worktree",
                wt,
                "--base",
                base,
                "--run-id",
                admission["report"]["run_id"].as_str().unwrap(),
                "--foreground",
                "--poll",
                "1",
            ]);
            repo.read()["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|stage| stage["kind"] == "validate" && stage["round_id"] == round)
                .unwrap()
                .clone()
        };
        let push_command = |path: &str| {
            let mut command = repo.op_command_at(
                &repo.main,
                &repo.item,
                &json!({
                    "op": "record-push", "mode": "branch", "worktree": repo.wt,
                    "intermediate": queue_policy,
                }),
            );
            command.envs(env).env("PATH", path);
            command
        };
        let push = |path: &str| push_command(path).output().unwrap();
        let accept = |round: &str| {
            result(&repo.op(json!({"op": "accept-result", "round_id": round, "outcome": "pass"})));
        };

        let implementation = begin();
        let initial = validate(&implementation, &landing);
        assert_eq!(initial["outcome"], "pass");
        assert_eq!(
            initial["proof"]["mode"],
            if prior_docs {
                "docs"
            } else if range {
                "range"
            } else {
                "ci"
            }
        );
        accept(&implementation);
        let published = result(&push(&path));
        assert_eq!(published["attempt"]["commit"], previous, "{published}");
        if retargeted || preview_retry {
            fs::write(repo.wt.join("tmp/preview-bases"), "").unwrap();
            fs::write(repo.wt.join("tmp/selector-runs"), "").unwrap();
        }

        let fix = result(&repo.op(json!({
            "op": "begin-round", "kind": "dev", "checkpoint_base": previous,
        })))["report"]["round_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let identity = ["--worktree", wt, "--issue", "KEN-1", "--round-id", &fix];
        let mut stamp = vec!["round", "stamp"];
        stamp.extend(identity);
        stamp.extend([
            "--item",
            "1",
            "Restore the suite input",
            "review fix fixture",
        ]);
        run(&stamp);
        let (changed_path, contents, expected_suite, other_suite) = if docs {
            ("base", "base\n", "docs-suite", "base-suite")
        } else if prior_docs {
            ("source.rs", source.as_str(), "source-suite", "base-suite")
        } else {
            ("base", "base\n", "base-suite", "source-suite")
        };
        fs::write(repo.wt.join(changed_path), contents).unwrap();
        git(&repo.wt, &["add", changed_path]);
        let stage = validate(&fix, &previous);
        let dir = stage["run_dir"].as_str().unwrap();
        assert_eq!(stage["outcome"], "pass");
        let proof = &stage["proof"];
        assert_eq!(
            proof["mode"],
            if docs {
                "docs"
            } else if range {
                "range"
            } else {
                "ci"
            },
            "{case}"
        );
        assert_eq!(proof["head"], previous, "{case}");
        let selected = fs::read_to_string(Path::new(dir).join("log")).unwrap();
        if queue_policy || merge_group_per_push {
            assert_eq!(proof["ci_event"], "merge_group", "{case}");
        }
        if retargeted || preview_retry {
            assert_eq!(proof["scoped"], true, "{case}: {proof}");
            assert!(proof["queue_deferred"].is_null(), "{case}: {proof}");
            let previews = fs::read_to_string(repo.wt.join("tmp/preview-bases")).unwrap();
            let expected = if preview_retry {
                format!("{landing}\n{previous}\n")
            } else {
                format!("{previous}\n")
            };
            assert_eq!(previews, expected, "{case}");
            assert_eq!(
                fs::read_to_string(repo.wt.join("tmp/selector-runs")).unwrap(),
                "selected\n",
                "{case}"
            );
            assert_eq!(
                fs::read_to_string(repo.wt.join("tmp/preview-paths")).unwrap(),
                "source.rs\n",
                "{case}"
            );
            let context: Value = serde_json::from_slice(
                &fs::read(repo.wt.join("tmp/preview-context.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(context["base"], previous);
            assert_eq!(context["tree"], proof["tree"]);
            assert_eq!(context["paths"], json!(["source.rs"]));
        }
        if queue {
            assert_eq!(proof["queue_deferred"], landing);
            assert_eq!(proof["scoped"], false);
            assert_eq!(stage["job"]["runner"], "none");
            assert_eq!(
                fs::read_to_string(repo.wt.join("tmp/preview-base"))
                    .unwrap()
                    .trim(),
                landing
            );
            assert_eq!(
                fs::read_to_string(repo.wt.join("tmp/preview-paths")).unwrap(),
                "feature\nsource.rs\n"
            );
            let context: Value = serde_json::from_slice(
                &fs::read(repo.wt.join("tmp/preview-context.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(context["base"], landing);
            assert_eq!(context["tree"], proof["tree"]);
            assert_eq!(context["paths"], json!(["feature", "source.rs"]));
        } else if range {
            assert_eq!(proof["class_base"], previous);
            assert!(
                selected.lines().any(|line| line == "range-suite"),
                "{selected}"
            );
        } else {
            assert_eq!(proof["scoped"], true, "{case}: {proof}");
            if !docs {
                assert_eq!(proof["class_base"], previous);
            }

            assert!(
                selected.lines().any(|line| line == expected_suite),
                "{selected}"
            );
            assert!(
                !selected.lines().any(|line| line == other_suite),
                "{selected}"
            );
        }
        git(&repo.wt, &["commit", "-qm", "fix the suite input"]);
        let fixed = repo.head();
        assert_eq!(
            proof["tree"],
            git(&repo.wt, &["rev-parse", "HEAD^{tree}"]),
            "{case}"
        );
        assert!(
            git(&repo.wt, &["diff", "--name-only", &landing, &fixed])
                .lines()
                .all(|path| path != "base")
        );
        let mut write = vec!["dev-return", "write"];
        write.extend(identity);
        write.extend([
            "--kind",
            "fix",
            "--branch",
            "ken-1",
            "--commit",
            &fixed,
            "--validate",
            "pass",
            "--validate-run-dir",
            dir,
            "--item",
            "1",
            "Applied",
            "Restored the suite input",
            "--no-labels",
            "--no-summary",
        ]);
        run(&write);
        let mut check = vec!["dev-return", "check"];
        check.extend(identity);
        check.push("--expect-items-from-round");
        run(&check);
        let checkpoint = result(&repo.op_env(&repo.item, &save_request(&repo, &fix, &fixed), &env));
        assert_eq!(
            checkpoint["attempt"]["commit"], fixed,
            "{case}: {checkpoint}"
        );
        assert_eq!(
            checkpoint["attempt"]["outcome"], "confirmed",
            "{case}: {checkpoint}"
        );
        assert_eq!(repo.remote("ken-1"), previous, "{case}");
        accept(&fix);

        // A distinct unvalidated descendant must refuse without moving origin.
        let changed = commit(
            &repo.wt,
            "unvalidated.rs",
            "fn unvalidated() {}\n",
            "unvalidated edit",
        );
        let refused = refusal(&push(&path));
        assert!(
            refused.starts_with("orch-runtime: selector-worker-unproved ")
                && refused.contains("cause=unproved"),
            "{case}: {changed}: {refused}"
        );
        assert_eq!(repo.remote("ken-1"), previous, "{case}");
        git(&repo.wt, &["reset", "--hard", &fixed]);

        if docs || range || queue_policy || merge_group_per_push {
            let sent = result(&push(&path));
            assert_eq!(sent["attempt"]["outcome"], "confirmed", "{case}: {sent}");
            assert_eq!(sent["attempt"]["commit"], fixed, "{case}");
            assert_eq!(repo.remote("ken-1"), fixed, "{case}");
            return;
        }

        if prior_docs {
            let checked = repo.read();
            let after_fix = stage["start"].as_u64().unwrap() + 1;
            for case in ["missing proof", "unadmitted", "later pass", "later failure"] {
                let mut state = checked.clone();
                let stages = state["stages"].as_array_mut().unwrap();
                let prior = stages
                    .iter_mut()
                    .find(|stage| {
                        stage["kind"] == "validate" && stage["round_id"] == implementation
                    })
                    .unwrap();
                match case {
                    "missing proof" => prior["proof"] = Value::Null,
                    "unadmitted" => prior["round_id"] = Value::Null,
                    "later pass" => {
                        prior["start"] = json!(after_fix);
                        prior["end"] = json!(after_fix);
                    }
                    "later failure" => {
                        let mut failed = prior.clone();
                        failed["start"] = json!(after_fix);
                        failed["end"] = json!(after_fix);
                        failed["outcome"] = json!("fail");
                        stages.push(failed);
                    }
                    _ => unreachable!(),
                }
                repo.record(state);
                let refused = refusal(&push(&path));
                assert!(
                    refused.starts_with("orch-runtime: selector-worker-unproved ")
                        && refused.contains("cause=unproved"),
                    "{case}: {refused}"
                );
                assert_eq!(repo.remote("ken-1"), previous, "{case}");
            }
            repo.record(checked.clone());
            let bin = repo.root.join("bin-docs-diff");
            fs::create_dir(&bin).unwrap();
            // Let the shipped classifier report failed comparison reads.
            write_executable(
                &bin.join("git"),
                r#"#!/bin/sh
if [ "$#" -eq 9 ] && [ "$1 $3 $4 $5 $6 $7" = '-C -c core.quotePath=false diff --name-only --no-renames' ] &&
    [ "$2" = "$DOCS_REPO" ] && [ "$8" = "$DOCS_BASE" ] && [ "$9" = "$DOCS_HEAD" ]; then
    exit 128
fi
if [ "$#" -eq 5 ] && [ "$1 $3 $4" = '-C cat-file blob' ] &&
    [ "$2" = "$DOCS_REPO" ] && [ "$5" = "$DOCS_BLOB" ]; then
    exit 128
fi
PATH="$ORIGINAL_PATH" exec git "$@"
"#,
            );
            let unread = push_command(&format!("{}:{path}", bin.display()))
                .env("ORIGINAL_PATH", &path)
                .env("DOCS_REPO", &repo.wt)
                .env("DOCS_BASE", &landing)
                .env("DOCS_HEAD", &previous)
                .output()
                .unwrap();
            assert!(
                refusal(&unread).starts_with("orch-runtime: validate-unreadable ")
                    && stderr(&unread).contains("fallback: cause=unreadable-diff "),
                "{}",
                stderr(&unread)
            );
            assert_eq!(repo.read()["stages"], checked["stages"]);
            assert_eq!(repo.remote("ken-1"), previous);

            let classifier = repo.root.join("failing-docs-classifier");
            // Keep change-class readable so this plants a failure only in
            // the independent docs verdict.
            write_executable(
                &repo.root.join("change-scope"),
                format!(
                    "#!/bin/sh\nexec '{}' \"$@\"\n",
                    skills().join("harness-ci/scripts/change-class").display(),
                ),
            );
            write_executable(
                &classifier,
                "#!/bin/sh\nprintf 'fixture classifier failed\\n' >&2\nexit 19\n",
            );
            let unread = push_command(&path)
                .env("CHANGE_SCOPE_PATHS_CLI", &classifier)
                .output()
                .unwrap();
            assert!(
                refusal(&unread).starts_with("orch-runtime: validate-unreadable ")
                    && stderr(&unread).contains("docs-reader-exit")
                    && stderr(&unread).contains("fixture classifier failed"),
                "{}",
                stderr(&unread)
            );
            assert_eq!(repo.remote("ken-1"), previous);
            let sent = result(&push(&path));
            assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
            assert_eq!(sent["attempt"]["commit"], fixed);
            assert_eq!(repo.remote("ken-1"), fixed);

            let settings = fs::read_to_string(repo.main.join("kendex.settings.toml")).unwrap();
            let declared = commit(
                &repo.main,
                "kendex.settings.toml",
                &format!("{settings}HARNESS_CI_DOCS_PATHS = \"guide.md\"\n"),
                "declare guide as text",
            );
            let comparison = [
                "read-proof",
                "--item",
                "KEN-1",
                "--need",
                "submit",
                "--tree",
                initial["proof"]["tree"].as_str().unwrap(),
                "--head",
                &previous,
                "--base",
                &declared,
            ];
            assert_eq!(result(&run(&comparison))["proof"], "missing");

            let blob = git(&repo.wt, &["rev-parse", &format!("{previous}:guide.md")]);
            let unread = command(&comparison)
                .env("PATH", format!("{}:{path}", bin.display()))
                .env("ORIGINAL_PATH", &path)
                .env("DOCS_REPO", &repo.wt)
                .env("DOCS_BLOB", blob)
                .output()
                .unwrap();
            assert!(
                refusal(&unread).starts_with("orch-runtime: validate-unreadable read=docs")
                    && stderr(&unread).contains("fallback: cause=unreadable-docs-path"),
                "{}",
                stderr(&unread)
            );
            return;
        }

        let checked = repo.read();
        let previous_tree = git(&repo.wt, &["rev-parse", &format!("{previous}^{{tree}}")]);
        let off_branch = git(
            &repo.wt,
            &[
                "commit-tree",
                &previous_tree,
                "-p",
                &landing,
                "-m",
                "off-branch comparison",
            ],
        );
        // An admitted run can name another comparison. The same tree on a
        // sibling commit, or an earlier pass that starts above main, cannot
        // supply the missing boundary.
        for (round, comparison) in [(&fix, &off_branch), (&implementation, &source_head)] {
            let mut state = checked.clone();
            let changed = state["stages"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|stage| stage["kind"] == "validate" && stage["round_id"] == *round)
                .unwrap();
            changed["proof"]["base"] = json!(comparison);
            changed["proof"]["class_base"] = json!(comparison);
            repo.record(state);
            let refused = refusal(&push(&path));
            assert!(
                refused.starts_with("orch-runtime: selector-worker-unproved ")
                    && refused.contains("cause=unproved"),
                "{refused}"
            );
            assert_eq!(repo.remote("ken-1"), previous);
        }

        // The fix's comparison is on the branch, but the earlier range
        // proof leads through a sibling with the same tree as an ancestor.
        let ancestor = git(&repo.wt, &["rev-parse", &format!("{source_head}~1")]);
        let tree = git(&repo.wt, &["rev-parse", &format!("{ancestor}^{{tree}}")]);
        assert_ne!(tree, previous_tree);
        assert_ne!(stage["proof"]["tree"], tree);
        let sibling = git(
            &repo.wt,
            &[
                "commit-tree",
                &tree,
                "-p",
                &landing,
                "-m",
                "partial comparison",
            ],
        );
        assert_eq!(git(&repo.wt, &["merge-base", &sibling, &fixed]), landing);
        let mut state = checked.clone();
        let stages = state["stages"].as_array_mut().unwrap();
        let partial = stages
            .iter_mut()
            .find(|stage| stage["kind"] == "validate" && stage["round_id"] == implementation)
            .unwrap();
        let proof = &mut partial["proof"];
        proof["mode"] = json!("range");
        proof["cmd"] = json!("true");
        proof["scoped"] = json!(false);
        proof["base"] = json!(sibling);
        proof["class_base"] = json!(sibling);
        proof["ci_fallback"] = json!("class-uncovered");
        proof["ci_event"] = Value::Null;
        let mut earlier = partial.clone();
        earlier["start"] = json!(partial["start"].as_u64().unwrap() - 1);
        earlier["end"] = earlier["start"].clone();
        earlier["run_dir"] = json!(repo.wt.join("tmp/dev-validate-sibling"));
        earlier["proof"]["head"] = json!(sibling);
        earlier["proof"]["tree"] = json!(tree);
        earlier["proof"]["base"] = json!(landing);
        earlier["proof"]["class_base"] = json!(landing);
        stages.push(earlier);
        repo.record(state.clone());
        let partial = push_command(&path)
            .env("DEV_VALIDATE_RANGE_CMD", "true")
            .output()
            .unwrap();
        let refused = refusal(&partial);
        assert!(
            refused.starts_with("orch-runtime: selector-worker-unproved ")
                && refused.contains("cause=unproved"),
            "{refused}"
        );
        assert_eq!(repo.remote("ken-1"), previous);
        let read_proof = |head: &str, tree: &str| {
            result(
                &isolated()
                    .args(["--state-dir", repo.state.to_str().unwrap()])
                    .args([
                        "read-proof",
                        "--item",
                        "KEN-1",
                        "--need",
                        "submit",
                        "--head",
                        head,
                        "--tree",
                        tree,
                        "--base",
                        &landing,
                    ])
                    .current_dir(&repo.wt)
                    .envs(env)
                    .env("DEV_VALIDATE_RANGE_CMD", "true")
                    .output()
                    .unwrap(),
            )
        };
        let sibling_proof = read_proof(&previous, &previous_tree);
        repo.record(checked);

        let bin = repo.root.join("bin-proof-git");
        fs::create_dir(&bin).unwrap();
        let real_git = program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(real_git.status.success());
        let real_git = String::from_utf8(real_git.stdout).unwrap();
        for (args, read) in [
            (
                "[ \"$1 $2\" = 'merge-base --all' ]",
                "restack prior merge base",
            ),
            (
                "[ \"$1 $2 $3 $4\" = 'rev-parse --verify -q --end-of-options' ]",
                "restack object",
            ),
        ] {
            write_executable(
                &bin.join("git"),
                format!(
                    "#!/bin/sh\nif {args}; then printf 'fixture read failed\\n' >&2; exit 128; fi\nexec '{}' \"$@\"\n",
                    real_git.trim()
                ),
            );
            let refused = push(&format!("{}:{path}", bin.display()));
            assert!(
                refusal(&refused).starts_with("orch-runtime: validate-unreadable ")
                    && stderr(&refused).contains(read)
                    && stderr(&refused).contains(&previous),
                "{}",
                stderr(&refused)
            );
            assert_eq!(repo.remote("ken-1"), previous);
        }

        let fixed_tree = stage["proof"]["tree"].as_str().unwrap();
        let original = read_proof(&fixed, fixed_tree);
        assert_eq!(original["proof"], "pending");
        assert_eq!(original["rows"][0]["worker_pass"], true);
        assert_eq!(original["rows"][1]["head"], previous);

        // Change only the older comparison's commit. The tree and the runs
        // stay the same, and both recursive comparisons are now on the branch.
        for proof in state["stages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter_map(|stage| stage.get_mut("proof"))
        {
            if proof["base"] == sibling {
                proof["base"] = json!(ancestor);
                proof["class_base"] = json!(ancestor);
            }
            if proof["head"] == sibling {
                proof["head"] = json!(ancestor);
            }
        }
        repo.record(state);
        let covered = read_proof(&fixed, fixed_tree);
        let sent = push_command(&path)
            .env("DEV_VALIDATE_RANGE_CMD", "true")
            .output()
            .unwrap();
        let reply = support::reply(&sent);
        assert_eq!(
            (sibling_proof["proof"].as_str(), reply["ok"].as_bool()),
            (Some("missing"), Some(true)),
            "direct sibling proof: {sibling_proof}\nguarded ancestor push: {}",
            stderr(&sent)
        );
        assert_eq!(covered["proof"], "pending");
        assert_eq!(covered["rows"][0]["worker_pass"], true);
        assert_eq!(covered["rows"][1]["head"], previous);
        assert_eq!(covered["rows"][2]["head"], ancestor);
        let sent = &reply["result"];
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["attempt"]["commit"], fixed);
        assert_eq!(repo.remote("ken-1"), fixed);
    }

    #[test]
    fn a_failed_comparison_does_not_hide_another_ancestor_with_the_same_tree() {
        let repo = Repo::new(
            "KEN-1",
            "ORCH_DELIVERY = \"pr\"\nDEV_VALIDATE_CI_CONTEXT = \"CI\"\nDEV_VALIDATE_SELECTION_CMD = \"sh selector.sh\"\nDEV_VALIDATE_RANGE_CMD = \"true\"\n",
        );
        repo.link_agents();
        let landing = repo.remote("main");
        let first = repo.head();
        let edited = commit(&repo.wt, "feature", "intermediate\n", "edit feature");
        let restored = commit(&repo.wt, "feature", "feature\n", "restore feature");
        let candidate = commit(&repo.wt, "feature", "candidate\n", "finish feature");
        let tree = |head: &str| git(&repo.wt, &["rev-parse", &format!("{head}^{{tree}}")]);
        assert_eq!(tree(&first), tree(&restored));

        let range_pass = |start, head: &str, base: &str| {
            json!({
                "kind": "validate", "round_id": format!("r{start}"),
                "start": start, "end": start + 1, "outcome": "pass",
                "run_dir": repo.wt.join(format!("tmp/dev-validate-{start}")),
                "proof": {
                    "tree": tree(head), "head": head, "base": base, "class_base": base,
                    "mode": "range", "caller": "dev", "cmd": "true", "class": "standard",
                    "docs_only": false, "scoped": false, "ci_fallback": "class-uncovered",
                    "paths_hash": "", "selection": "subset", "finding_prefix": "", "poll_secs": 1,
                },
            })
        };
        repo.record(json!({"stages": [
            range_pass(10, &edited, &landing),
            range_pass(20, &restored, &edited),
            range_pass(30, &candidate, &restored),
            range_pass(40, &candidate, &first),
        ]}));
        let sent = result(&repo.push("branch"));
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["attempt"]["commit"], candidate, "{sent}");
        assert_eq!(repo.remote("ken-1"), candidate);
    }

    /// Under a declaration naming a selector and a CI context, a branch
    /// publication sends only the exact head the admitted worker's result
    /// authorizes over the base it lands on. The publisher's runtime, run
    /// from the main checkout, reads that result from the item's record,
    /// and the request's own arguments never rebase the head.
    #[test]
    fn a_gated_branch_publication_sends_only_the_head_the_worker_authorized() {
        let repo = Repo::new("KEN-1", "ORCH_DELIVERY = \"pr\"\n");
        repo.link_agents();
        let gated = [
            ("DEV_VALIDATE_CI_CONTEXT", "CI"),
            ("DEV_VALIDATE_SELECTION_CMD", "sh selector.sh"),
        ];
        let push = |args: &[&str]| {
            repo.op_env(
                &repo.item,
                &json!({"op":"record-push","mode":"branch","worktree":repo.wt,"args":args}),
                &gated,
            )
        };
        // The admitted worker's selector pass at the head's tree over the
        // base it lands on, as the validation entry records it.
        let worker_pass = |head: &str| {
            let tree = git(&repo.wt, &["rev-parse", &format!("{head}^{{tree}}")]);
            let base = git(&repo.wt, &["merge-base", head, "origin/main"]);
            json!({
                "kind": "validate", "round_id": "r1", "start": 10, "end": 11, "outcome": "pass",
                "run_dir": repo.wt.join("tmp/dev-validate-1").display().to_string(),
                "proof": {
                    "tree": tree, "head": head, "base": base, "mode": "ci", "caller": "dev",
                    "cmd": "sh selector.sh", "class": "standard", "docs_only": false,
                    "paths_hash": "", "scoped": true, "selection": "subset",
                    "finding_prefix": "", "poll_secs": 1, "class_base": base,
                    "ci_event": "pull_request",
                },
            })
        };
        let unproved = |out: &Output, cause: &str| {
            let line = refusal(out);
            assert!(
                line.contains("selector-worker-unproved")
                    && line.contains(&format!("cause={cause}")),
                "{cause}: {}",
                stderr(out)
            );
        };

        repo.record(json!({}));
        unproved(&push(&["--no-rebase"]), "unproved");
        assert_eq!(repo.remote("ken-1"), "");

        let head = repo.head();
        repo.record(json!({"stages": [worker_pass(&head)]}));
        let sent = result(&push(&["--no-rebase"]));
        assert_eq!(sent["attempt"]["outcome"], "confirmed", "{sent}");
        assert_eq!(sent["attempt"]["commit"], head, "{sent}");
        assert_eq!(repo.remote("ken-1"), head);

        // The base moved after the proof: the exact head is refused, never
        // rebased into a tree no worker validated.
        let revised = commit(&repo.wt, "feature", "revised\n", "revise");
        repo.record(json!({"stages": [worker_pass(&revised)]}));
        let read_base = git(&repo.wt, &["rev-parse", "origin/main"]);
        repo.advance("base-moved");
        // The checkout last read the base before it moved.
        git(
            &repo.wt,
            &["update-ref", "refs/remotes/origin/main", &read_base],
        );
        let refused = result(&push(&[]));
        assert_eq!(refused["push"]["status"], "failed", "{refused}");
        assert!(
            refused["push"]["stderr"]
                .as_str()
                .is_some_and(|text| text.contains("worktree-push-candidate-base-conflict")),
            "{refused}"
        );
        assert_eq!(repo.remote("ken-1"), head);
        git(&repo.wt, &["fetch", "-q", "origin"]);
        unproved(&push(&[]), "base-behind");
        assert_eq!(repo.remote("ken-1"), head);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn installed_publication_reads_user_defaults_below_the_candidate_commit() {
        for (candidate, expected) in [(None, "unproved"), (Some(""), "declaration-conflict")] {
            let repo = Repo::new("KEN-1", "ORCH_DELIVERY = 'pr'\n");
            repo.link_agents();
            let home = repo.root.join("portable-home");
            let config = if cfg!(target_os = "macos") {
                "Library/Application Support"
            } else {
                ".config"
            };
            let config = home.join(config).join("kendex/user-settings");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("env.toml"),
                "[env]\nDEV_VALIDATE_CI_CONTEXT = 'CI'\nDEV_VALIDATE_SELECTION_CMD = 'sh selector.sh'\n",
            ).unwrap();
            if let Some(value) = candidate {
                let name = "kendex.settings.toml";
                let mut settings = fs::read_to_string(repo.wt.join(name)).unwrap();
                settings.push_str(&format!("DEV_VALIDATE_SELECTION_CMD = '{value}'\n"));
                commit(&repo.wt, name, &settings, "set the candidate selector");
            }
            repo.record(json!({"stages": []}));
            let out = repo.op_installed(
                &repo.main,
                &json!({"op":"record-push","mode":"branch","worktree":repo.wt,"args":["--no-rebase"]}),
                &[("KENDEX_REAL_HOME", home.to_str().unwrap())],
            );
            let line = refusal(&out);
            assert!(
                line.split_whitespace()
                    .any(|field| field == format!("cause={expected}")),
                "{line}"
            );
            assert_eq!(repo.remote("ken-1"), "");
        }
    }

    /// One request's publication judgement: whether the gate holds, which
    /// declaration judges the candidate and how the change is delivered.
    /// The runtime reads settings files (no `--no-private-env`, no
    /// declaration in its environment), as an installed publisher does.
    /// Each row plants what a worker can write, a file in the candidate
    /// worktree or the candidate's own commit, or moves the base under it,
    /// against one defence of the judgement.
    #[test]
    fn the_publication_judgement_holds_against_what_the_worker_writes() {
        struct Row {
            name: &'static str,
            /// The base's committed `[env]` pairs when the lane branched.
            publisher: &'static [(&'static str, &'static str)],
            /// The main checkout's private env file.
            private_env: &'static str,
            /// A file the worker writes in the candidate worktree, never
            /// committed: its path and text.
            planted: Option<(&'static str, &'static str)>,
            /// Keys the candidate's own commit drops from the settings file.
            commit_drops: &'static [&'static str],
            /// `[env]` pairs the base commits after the lane branched.
            base_adopts: &'static [(&'static str, &'static str)],
            /// The base adopts them from another clone, so the main
            /// checkout's branch stays before them; the checkout reads the
            /// base after them either way.
            adopted_upstream: bool,
            /// Sent from the candidate worktree rather than the main checkout.
            from_candidate: bool,
            /// The admitted worker's selector pass at the head, by its `cmd`.
            worker_pass: Option<&'static str>,
            /// `None` sends the head; else the refusal's key and cause.
            refused: Option<(&'static str, &'static str)>,
        }
        const GATED: &[(&str, &str)] = &[
            ("ORCH_DELIVERY", "pr"),
            ("DEV_VALIDATE_CI_CONTEXT", "CI"),
            ("DEV_VALIDATE_SELECTION_CMD", "sh selector.sh"),
        ];
        const SELECTOR: &[(&str, &str)] = &[
            ("DEV_VALIDATE_CI_CONTEXT", "CI"),
            ("DEV_VALIDATE_SELECTION_CMD", "sh selector.sh"),
        ];
        const UNTRACKED_BLANK: (&str, &str) = (
            ".kendex/settings.toml",
            "[env]\nDEV_VALIDATE_SELECTION_CMD = \"\"\n",
        );
        const PRIVATE_BLANK: (&str, &str) = (".env.local", "DEV_VALIDATE_SELECTION_CMD=\n");
        let blank = |name, planted, from_candidate, cause| Row {
            name,
            publisher: GATED,
            private_env: "",
            planted: Some(planted),
            commit_drops: &[],
            base_adopts: &[],
            adopted_upstream: false,
            from_candidate,
            worker_pass: None,
            refused: Some(("selector-worker-unproved", cause)),
        };
        let rows = [
            blank(
                "untracked-blank-from-main",
                UNTRACKED_BLANK,
                false,
                "unproved",
            ),
            blank(
                "private-env-blank-from-main",
                PRIVATE_BLANK,
                false,
                "unproved",
            ),
            blank(
                "untracked-blank-from-the-candidate",
                UNTRACKED_BLANK,
                true,
                "publisher-is-candidate",
            ),
            blank(
                "private-env-blank-from-the-candidate",
                PRIVATE_BLANK,
                true,
                "publisher-is-candidate",
            ),
            Row {
                name: "commit-retires-the-selector",
                publisher: GATED,
                private_env: "",
                planted: None,
                commit_drops: &["DEV_VALIDATE_SELECTION_CMD"],
                base_adopts: &[],
                adopted_upstream: false,
                from_candidate: false,
                worker_pass: Some("sh selector.sh"),
                refused: Some(("selector-worker-unproved", "declaration-conflict")),
            },
            // Sent from the candidate checkout, the publisher's settings
            // are the worker's: the base's settings files hold the gate.
            Row {
                name: "commit-retires-the-selector-from-the-candidate",
                publisher: GATED,
                private_env: "",
                planted: None,
                commit_drops: &["DEV_VALIDATE_SELECTION_CMD"],
                base_adopts: &[],
                adopted_upstream: false,
                from_candidate: true,
                worker_pass: None,
                refused: Some(("selector-worker-unproved", "publisher-is-candidate")),
            },
            // The base the checkout last read declares the gate, though
            // the publisher's checked-out files do not.
            Row {
                name: "upstream-adopts-the-selector-while-the-publisher-is-behind",
                publisher: &[("ORCH_DELIVERY", "pr")],
                private_env: "",
                planted: None,
                commit_drops: &[],
                base_adopts: SELECTOR,
                adopted_upstream: true,
                from_candidate: false,
                worker_pass: None,
                refused: Some(("selector-worker-unproved", "base-behind")),
            },
            // A lane branched before its base declared the gate restacks.
            Row {
                name: "base-adopts-the-selector-after-branching",
                publisher: &[("ORCH_DELIVERY", "pr")],
                private_env: "",
                planted: None,
                commit_drops: &[],
                base_adopts: SELECTOR,
                adopted_upstream: false,
                from_candidate: false,
                worker_pass: None,
                refused: Some(("selector-worker-unproved", "base-behind")),
            },
            Row {
                name: "selector-in-the-publishers-private-env",
                publisher: &[("ORCH_DELIVERY", "pr"), ("DEV_VALIDATE_CI_CONTEXT", "CI")],
                private_env: "DEV_VALIDATE_SELECTION_CMD='sh selector.sh'\n",
                planted: None,
                commit_drops: &[],
                base_adopts: &[],
                adopted_upstream: false,
                from_candidate: false,
                worker_pass: Some("sh selector.sh"),
                refused: None,
            },
            // The gate's push-base exemption is the publisher's to grant.
            Row {
                name: "candidate-claims-push-base",
                publisher: GATED,
                private_env: "",
                planted: Some((
                    ".kendex/settings.toml",
                    "[env]\nORCH_DELIVERY = \"push-base\"\n",
                )),
                commit_drops: &[],
                base_adopts: &[],
                adopted_upstream: false,
                from_candidate: false,
                worker_pass: None,
                refused: Some(("selector-worker-unproved", "unproved")),
            },
            // The delivery phase is the publisher's to say.
            Row {
                name: "candidate-claims-pr-delivery",
                publisher: &[
                    ("ORCH_DELIVERY", "push-base"),
                    ("DEV_VALIDATE_CI_CONTEXT", "CI"),
                    ("DEV_VALIDATE_SELECTION_CMD", "sh selector.sh"),
                ],
                private_env: "",
                planted: Some((".kendex/settings.toml", "[env]\nORCH_DELIVERY = \"pr\"\n")),
                commit_drops: &[],
                base_adopts: &[],
                adopted_upstream: false,
                from_candidate: false,
                worker_pass: None,
                refused: Some(("delivery-phase", "")),
            },
        ];
        let pairs = |pairs: &[(&str, &str)]| -> String {
            pairs
                .iter()
                .map(|(key, value)| format!("{key} = \"{value}\"\n"))
                .collect()
        };
        for row in rows {
            let repo = Repo::new("KEN-1", &pairs(row.publisher));
            repo.link_agents();
            let exclude = repo.main.join(".git/info/exclude");
            let mut excluded = fs::read_to_string(&exclude).unwrap();
            excluded.push_str(".kendex/\n.env.local\n");
            fs::write(&exclude, excluded).unwrap();
            if !row.private_env.is_empty() {
                fs::write(repo.main.join(".env.local"), row.private_env).unwrap();
            }
            if let Some((planted, text)) = row.planted {
                let file = repo.wt.join(planted);
                // The worker's own file, never a link to the main checkout's.
                assert!(fs::symlink_metadata(&file).is_err(), "{}", row.name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
            }
            if !row.commit_drops.is_empty() {
                let text = fs::read_to_string(repo.wt.join("kendex.settings.toml")).unwrap();
                let kept: String = text
                    .lines()
                    .filter(|line| !row.commit_drops.iter().any(|key| line.starts_with(key)))
                    .map(|line| format!("{line}\n"))
                    .collect();
                assert_ne!(kept, text, "{}: nothing dropped", row.name);
                commit(
                    &repo.wt,
                    "kendex.settings.toml",
                    &kept,
                    "retire the selector",
                );
            }
            if !row.base_adopts.is_empty() {
                let adopter = if row.adopted_upstream {
                    let upstream = repo.root.join("upstream");
                    git(
                        &repo.root,
                        &[
                            "clone",
                            "-q",
                            "-b",
                            "main",
                            repo.root.join("origin.git").to_str().unwrap(),
                            upstream.to_str().unwrap(),
                        ],
                    );
                    upstream
                } else {
                    repo.main.clone()
                };
                let text = fs::read_to_string(adopter.join("kendex.settings.toml")).unwrap();
                commit(
                    &adopter,
                    "kendex.settings.toml",
                    &format!("{text}{}", pairs(row.base_adopts)),
                    "adopt the selector",
                );
                git(&adopter, &["push", "-q", "origin", "main"]);
                git(&repo.wt, &["fetch", "-q", "origin"]);
            }
            let head = repo.head();
            let stages: Vec<Value> = row
                .worker_pass
                .iter()
                .map(|cmd| {
                    let tree = git(&repo.wt, &["rev-parse", &format!("{head}^{{tree}}")]);
                    let base = git(&repo.wt, &["merge-base", &head, "origin/main"]);
                    json!({
                        "kind": "validate", "round_id": "r1", "start": 10, "end": 11,
                        "outcome": "pass",
                        "run_dir": repo.wt.join("tmp/dev-validate-1").display().to_string(),
                        "proof": {
                            "tree": tree, "head": head, "base": base, "mode": "ci",
                            "caller": "dev", "cmd": cmd, "class": "standard",
                            "docs_only": false, "paths_hash": "", "scoped": true,
                            "selection": "subset", "finding_prefix": "", "poll_secs": 1,
                            "class_base": base, "ci_event": "pull_request",
                        },
                    })
                })
                .collect();
            repo.record(json!({"stages": stages}));
            let out = repo.op_installed(
                if row.from_candidate {
                    &repo.wt
                } else {
                    &repo.main
                },
                &json!({"op":"record-push","mode":"branch","worktree":repo.wt,"args":["--no-rebase"]}),
                &[],
            );
            match row.refused {
                None => {
                    let sent = support::reply(&out);
                    assert_eq!(
                        sent["result"]["attempt"]["outcome"],
                        "confirmed",
                        "{}: {}",
                        row.name,
                        stderr(&out)
                    );
                    assert_eq!(repo.remote("ken-1"), head, "{}", row.name);
                }
                Some((key, cause)) => {
                    let line = refusal(&out);
                    let fields: Vec<&str> = line.split_whitespace().collect();
                    assert!(
                        fields.contains(&key)
                            && (cause.is_empty() || fields.contains(&&*format!("cause={cause}"))),
                        "{}: {}",
                        row.name,
                        stderr(&out)
                    );
                    if cause == "publisher-is-candidate" {
                        let reply = support::reply(&out);
                        let fields = reply["refusal"]["fields"].as_array().unwrap();
                        assert!(
                            fields.contains(&json!(["publisher-root", repo.main])),
                            "{}: {reply}",
                            row.name
                        );
                    }
                    assert_eq!(repo.remote("ken-1"), "", "{}", row.name);
                }
            }
        }
    }

    #[test]
    fn the_publishers_untracked_settings_can_supply_the_selector() {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        let local = repo.main.join(".kendex");
        fs::create_dir_all(&local).unwrap();
        fs::write(
            local.join("settings.toml"),
            "[env]\nDEV_VALIDATE_CI_CONTEXT = \"CI\"\nDEV_VALIDATE_SELECTION_CMD = \"sh selector.sh\"\n",
        )
        .unwrap();
        repo.record(json!({}));
        let request = json!({
            "op": "record-push",
            "mode": "branch",
            "worktree": repo.wt,
            "args": ["--no-rebase"],
        });

        let out = repo.op_installed(&repo.main, &request, &[]);
        let line = refusal(&out);
        assert!(
            line.contains("selector-worker-unproved")
                && line
                    .split_whitespace()
                    .any(|field| field == "cause=unproved"),
            "{}",
            stderr(&out)
        );
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn branch_publication_reads_the_gate_at_the_transport_base() {
        let repo = Repo::new("KEN-1", "");
        let settings = "kendex.settings.toml";
        let shared = fs::read_to_string(repo.main.join(settings)).unwrap();
        git(&repo.main, &["push", "-q", "origin", "main:old-default"]);
        commit(
            &repo.main,
            settings,
            &format!(
                "{shared}DEV_VALIDATE_CI_CONTEXT = \"CI\"\nDEV_VALIDATE_SELECTION_CMD = \"sh selector.sh\"\n"
            ),
            "declare the gate at the shared base",
        );
        git(&repo.main, &["push", "-q", "origin", "main"]);
        fs::write(repo.main.join(settings), &shared).unwrap();
        git(&repo.wt, &["rebase", "origin/main"]);
        commit(
            &repo.wt,
            settings,
            &shared.replace("\"main\"", "\"old-default\""),
            "choose another default in the candidate",
        );
        repo.record(json!({}));

        let out = repo.op_installed(
            &repo.main,
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[],
        );
        let line = refusal(&out);
        assert!(
            line.contains("selector-worker-unproved")
                && line.contains("cause=declaration-conflict"),
            "{line}"
        );
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn an_unreadable_github_default_branch_cannot_open_the_publication_gate() {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        let original_base = git(&repo.wt, &["rev-parse", "origin/main"]);
        let settings = "kendex.settings.toml";
        let names = "[env]\nWORKTREE_BASE_DIR = \"../trees\"\n";
        let gated = format!(
            "{names}DEV_VALIDATE_CI_CONTEXT = \"CI\"\nDEV_VALIDATE_SELECTION_CMD = \"sh selector.sh\"\n"
        );
        git(&repo.main, &["branch", "old-default", &original_base]);
        git(&repo.main, &["push", "-q", "origin", "old-default"]);
        commit(&repo.main, settings, &gated, "adopt the selector");
        git(&repo.main, &["push", "-q", "origin", "main"]);
        // The publisher's settings do not declare the gate. Its only
        // declaration is on the new default branch's tracked settings.
        fs::write(repo.main.join(settings), names).unwrap();
        commit(&repo.wt, settings, names, "drop the branch override");
        git(&repo.wt, &["fetch", "-q", "origin"]);
        git(
            &repo.wt,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/old-default",
            ],
        );
        write_executable(
            &repo.root.join("bin/gh"),
            "#!/bin/sh\ncase \"$1 $2\" in\n'repo view') echo fixture/publication ;;\n'pr list') exit 0 ;;\n*) exit 1 ;;\nesac\n",
        );
        repo.record(json!({}));
        let request = json!({
            "op": "record-push",
            "mode": "branch",
            "worktree": repo.wt,
            "args": ["--no-rebase"],
        });

        let out = repo.op_installed(&repo.main, &request, &[]);
        let line = refusal(&out);
        assert!(
            line.contains("selector-worker-unproved")
                && line.contains("cause=unread")
                && line.contains("publication-base:")
                && line.contains("default-branch: unreadable repo=fixture/publication"),
            "{}",
            stderr(&out)
        );
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn a_field_the_mode_cannot_honour_refuses_before_any_push() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let before = repo.remote("ken-1");
        for request in [
            json!({"op": "record-push", "mode": "check-live-round", "worktree": repo.wt, "args": ["--no-rebase"]}),
            json!({"op": "record-push", "mode": "record-restack-validation", "worktree": repo.wt, "run_dir": "x", "args": []}),
            json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "sate_dir": "/nowhere"}),
        ] {
            let out = repo.op(request.clone());
            assert!(
                refusal(&out).starts_with("orch-runtime: request-invalid"),
                "{request}: {}",
                stderr(&out)
            );
            assert_eq!(repo.remote("ken-1"), before, "{request} pushed");
        }
        let out = repo.op_env(
            "a..b",
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[],
        );
        assert!(
            refusal(&out).starts_with("orch-runtime: invalid-issue"),
            "{}",
            stderr(&out)
        );
    }

    fn record_with_fixes(repo: &Repo, commit: &str) {
        repo.record(json!({
            "fixed_items": [{"description": "fix", "commit": &commit[..7], "source": "pr-review"}],
            "pr_comment_review": {"fixes": [{"description": "reply fix", "commit": &commit[..10], "source": "bot"}]},
        }));
    }

    #[test]
    fn a_bare_numeric_key_reconciles_only_its_own_record() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        fs::write(
            repo.record_path("issue-7"),
            json!({"issue_id": "issue-7", "fixed_items": [{"commit": &old[..7]}]}).to_string(),
        )
        .unwrap();
        let before = fs::read_to_string(repo.record_path("issue-7")).unwrap();
        let send = || {
            repo.op_env(
                "7",
                &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
                &[],
            )
        };
        let retry = |id: &str| {
            repo.op_env(
            "7",
            &json!({"op":"record-push","mode":"retry","worktree":repo.wt,"attempt_id":id,"ref":"refs/heads/ken-1"}),
            &[],
        )
        };
        let first = result(&send());
        let first_id = first["attempt"]["id"].as_str().unwrap();
        assert_eq!(result(&retry(first_id))["attempt"]["commit"], old);
        repo.advance("moved");
        let out = send();
        let line = refusal(&out);
        assert!(
            line.starts_with("orch-runtime: restack-map-nostate issue=7"),
            "{line}"
        );
        assert!(line.contains("push-exit=0"), "the push itself ran: {line}");
        assert!(line.contains("attempt-outcome=confirmed"), "{line}");
        let id = line
            .split_whitespace()
            .find_map(|word| word.strip_prefix("attempt-id="))
            .unwrap();
        assert_ne!(id, first_id);
        let read = result(&retry(id));
        assert_eq!(read["attempt"]["outcome"], "confirmed");
        assert_eq!(read["attempt"]["id"], id);
        assert_eq!(read["attempt"]["commit"], repo.remote("ken-1"));
        assert_eq!(
            fs::read_to_string(repo.record_path("issue-7")).unwrap(),
            before
        );
        assert!(fs::metadata(repo.map()).is_ok(), "the stranded map is kept");
    }

    #[test]
    fn a_worktree_that_does_not_resolve_refuses_before_any_push() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({"worktree": ""}));
        let plain = repo.root.join("plain");
        fs::create_dir_all(&plain).unwrap();
        for (tree, key) in [
            (repo.root.join("absent"), "not-directory"),
            (plain, "not-worktree"),
        ] {
            let out = repo.op(json!({"op": "record-push", "mode": "branch", "worktree": tree}));
            let line = refusal(&out);
            assert!(line.starts_with(&format!("orch-runtime: {key}")), "{line}");
        }
        assert_eq!(repo.remote("ken-1"), "", "nothing was pushed");
    }

    /// A hosted `read_only` launch's record in the worktree's git directory
    /// refuses every publishing mode before anything runs, whatever the
    /// delivery, and pushes nothing; with the record emptied, as a hosted
    /// writing launch over the same worktree puts it, the worktree pushes
    /// its branch.
    #[test]
    fn a_read_only_record_refuses_every_publishing_mode_and_an_emptied_one_pushes() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let record = PathBuf::from(git(&repo.wt, &["rev-parse", "--absolute-git-dir"]))
            .join("lane-read-only");
        fs::write(&record, format!("{}\n", repo.wt.display())).unwrap();
        let head = repo.head();
        let base = repo.remote("main");
        for request in [
            json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            json!({"op": "record-push", "mode": "checkpoint", "worktree": repo.wt}),
            json!({"op": "record-push", "mode": "prepare", "worktree": repo.wt}),
            json!({"op": "record-push", "mode": "publish", "worktree": repo.wt, "base": head, "head": head}),
        ] {
            let out = repo.op(request.clone());
            let line = refusal(&out);
            assert!(
                line.starts_with("orch-runtime: push-read-only issue=KEN-1"),
                "{request}: {line}"
            );
            assert_eq!(repo.remote("ken-1"), "", "{request} pushed");
            assert_eq!(repo.remote("main"), base, "{request} published");
        }
        fs::write(&record, "").unwrap();
        let out = repo.push("branch");
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    #[test]
    fn an_unreadable_record_refuses_before_any_push() {
        let repo = Repo::new("KEN-1", "");
        fs::write(repo.record_path("KEN-1"), "{").unwrap();
        let out = repo.push("branch");
        assert!(
            refusal(&out).starts_with("orch-runtime: "),
            "{}",
            stderr(&out)
        );
        assert_eq!(repo.remote("ken-1"), "", "nothing was pushed");
    }

    #[test]
    fn a_record_naming_another_issue_or_worktree_refuses_before_any_push() {
        let repo = Repo::new("KEN-1", "");
        let other = repo.root.join("other");
        fs::create_dir_all(&other).unwrap();
        for (extra, key) in [
            (
                json!({"issue_id": "KEN-9"}),
                "issue-mismatch issue=KEN-1 recorded=KEN-9",
            ),
            (json!({"worktree": other}), "worktree-mismatch issue=KEN-1"),
            (
                json!({"worktree": repo.root.join("gone")}),
                "state-worktree issue=KEN-1",
            ),
        ] {
            repo.record(extra.clone());
            let line = refusal(&repo.push("branch"));
            assert!(
                line.starts_with(&format!("orch-runtime: {key}")),
                "{extra}: {line}"
            );
        }
        assert_eq!(repo.remote("ken-1"), "", "nothing was pushed");
    }

    #[test]
    fn a_live_fix_round_refuses_and_pushes_nothing() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({"dev_round_id": "1-1"}));
        fs::write(repo.wt.join("tmp/dev-round-KEN-1-1-1.json"), "{}").unwrap();
        let line = refusal(&repo.push("branch"));
        assert_eq!(
            line,
            format!(
                "orch-runtime: live-round round=1-1 worktree={}",
                repo.wt.display()
            )
        );
        assert_eq!(
            repo.remote("ken-1"),
            "",
            "the refusal lands before the push"
        );
        assert!(repo.read().get("rebase_map").is_none());
        let out = repo.push("check-live-round");
        assert_eq!(exit(&out), Some(3), "{}", stderr(&out));
        assert_eq!(result(&out)["live_round"], "1-1");
    }

    /// A round ends at its run-keyed receipt, and at the paths ask a round
    /// paused before an edit outside its admitted set writes in place of
    /// one: no dev agent works it after either, so the freshness gate a
    /// fresh round runs answers no live round and the push proceeds.
    #[test]
    fn a_returned_paused_or_unrecorded_round_permits_the_push() {
        let ends = [
            (
                "a run-keyed receipt",
                "dev-return-KEN-1-1-1-20260101T000000Z-1.json",
            ),
            ("a paths ask", "paths-ask-KEN-1-1-1.md"),
        ];
        for (row, end) in ends {
            let repo = Repo::new("KEN-1", "");
            repo.record(json!({"dev_round_id": "1-1"}));
            fs::write(repo.wt.join("tmp/dev-round-KEN-1-1-1.json"), "{}").unwrap();
            fs::write(repo.wt.join("tmp").join(end), "{}").unwrap();
            let out = repo.push("check-live-round");
            assert_eq!(
                exit(&out),
                Some(0),
                "{row} ends the round: {}",
                stderr(&out)
            );
            assert!(result(&out).get("live_round").is_none(), "{row}");
            let out = repo.push("branch");
            assert_eq!(exit(&out), Some(0), "{row}: {}", stderr(&out));
            assert_eq!(repo.remote("ken-1"), repo.head(), "{row}");
        }
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({"dev_round_id": "9-9"}));
        let out = repo.push("branch");
        assert_eq!(
            exit(&out),
            Some(0),
            "a round with no record does not block: {}",
            stderr(&out)
        );
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    /// A hand `accept-result` closes the round's stage and writes no
    /// receipt: no dev agent works the round, so a rewrite may proceed.
    #[test]
    fn a_round_closed_by_hand_acceptance_is_not_live() {
        let repo = Repo::new("KEN-1", BASE);
        // A finished run of the round and an earlier round's close leave it
        // live.
        repo.record(json!({
            "dev_round_id": "1-1",
            "stages": [
                {"kind": "dev", "round_id": "0-1", "start": 1, "end": 2, "outcome": "pass"},
                {"kind": "dev", "round_id": "1-1", "start": 3, "end": null},
                {"kind": "validate", "round_id": "1-1", "start": 4, "end": 5, "outcome": "pass"},
            ],
        }));
        fs::write(repo.wt.join("tmp/dev-round-KEN-1-1-1.json"), "{}").unwrap();
        let out = repo.push("check-live-round");
        assert_eq!(exit(&out), Some(3), "{}", stderr(&out));
        assert_eq!(result(&out)["live_round"], "1-1");

        result(&repo.op(json!({"op": "accept-result", "round_id": "1-1", "outcome": "pass"})));
        let out = repo.push("check-live-round");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let reply = result(&out);
        assert_eq!(reply["exit"], 0);
        assert!(reply.get("live_round").is_none(), "{reply}");
        prepared(&repo);
    }

    #[test]
    fn the_live_round_check_answers_alone_and_changes_nothing() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let text = format!(
            "rebase-hop:\nrebase-map: {} {}\n",
            repo.head(),
            "c".repeat(40)
        );
        fs::write(repo.map(), &text).unwrap();
        let out = repo.push("check-live-round");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(
            fs::read_to_string(repo.map()).unwrap(),
            text,
            "the check consumes no map"
        );
        assert_eq!(repo.remote("ken-1"), "", "the check pushes nothing");
        assert!(repo.read().get("rebase_map").is_none());
    }

    #[test]
    fn a_push_that_never_started_refuses_with_nothing_pushed() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let out = repo.op_env(
            "KEN-1",
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[("WORKTREE_CLI", "/nonexistent/worktree")],
        );
        assert!(
            refusal(&out).starts_with("orch-runtime: push-not-started"),
            "{}",
            stderr(&out)
        );
        assert_eq!(repo.read()["push_attempt"]["state"], "failed");
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn push_arguments_reach_the_real_push_verbatim() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let out = repo.op(json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "args": ["--sate-dir=/nowhere"]}));
        let reply = result(&out);
        assert_eq!(
            exit(&out),
            Some(1),
            "the real push's own refusal is the exit"
        );
        assert!(
            reply["push"]["stderr"]
                .as_str()
                .unwrap()
                .contains("--sate-dir=/nowhere"),
            "{reply}"
        );
        assert_eq!(repo.remote("ken-1"), "");
        let out = repo.op(json!({"op": "record-push", "mode": "branch", "worktree": repo.wt, "args": ["--set-upstream"]}));
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(
            git(&repo.wt, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
            "origin/ken-1"
        );
    }

    #[test]
    fn branch_push_reports_hold_evidence_only_for_a_clean_worktree() {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        repo.record(json!({}));
        for (name, expected_clean) in [
            ("clean", true),
            ("unstaged", false),
            ("staged", false),
            ("untracked", false),
        ] {
            git(&repo.wt, &["reset", "--hard", "HEAD"]);
            match name {
                "unstaged" | "staged" => {
                    fs::write(repo.wt.join("feature"), "working copy\n").unwrap();
                    if name == "staged" {
                        git(&repo.wt, &["add", "feature"]);
                    }
                }
                "untracked" => fs::write(repo.wt.join("scratch"), "untracked\n").unwrap(),
                _ => {}
            }
            let out = repo.op(json!({
                "op": "record-push", "mode": "branch", "worktree": repo.wt,
                "args": ["--no-rebase"],
            }));
            assert_eq!(exit(&out), Some(0), "{name}: {}", stderr(&out));
            let record = repo.read();
            let attempt = &record["push_attempt"];
            assert_eq!(attempt["head"], repo.head(), "{name}");
            if expected_clean {
                assert_eq!(attempt["clean_worktree"], true);
                assert_eq!(attempt["hold_base"], repo.remote("main"));
            } else {
                assert!(attempt.get("clean_worktree").is_none(), "{name}");
                assert!(attempt.get("hold_base").is_none(), "{name}");
            }
        }
        let request = json!({
            "op": "record-push", "mode": "branch", "worktree": repo.wt,
            "args": ["--no-rebase"],
        });
        let path = repo.planted_git("hold-status-fail");
        let out = repo.op_env("KEN-1", &request, &[("PATH", &path)]);
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let reply = result(&out);
        assert_eq!(reply["attempt"]["outcome"], "confirmed");
        assert!(
            reply["hold_evidence_unread"]
                .as_str()
                .unwrap()
                .starts_with(&format!(
                    "hold-evidence-unread head={} cause=publication-status:",
                    repo.head()
                ))
        );
        assert_eq!(
            repo.read()["push_attempt"]["hold_evidence_unread"],
            reply["hold_evidence_unread"],
        );
    }

    #[test]
    fn an_unanswered_push_keeps_its_identity_and_still_reconciles() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        repo.advance("moved");
        let path = repo.planted_git("fail");
        let out = repo.op_env(
            "KEN-1",
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[("PATH", &path)],
        );
        assert_eq!(
            exit(&out),
            Some(75),
            "the push's own status: {}",
            stderr(&out)
        );
        let reply = result(&out);
        assert_eq!(reply["push"]["exit"], 1);
        assert_eq!(reply["push"]["status"], "unknown");
        assert_eq!(reply["attempt"]["outcome"], "unresolved");
        let new = repo.head();
        assert_ne!(new, old, "the push rebased before its transport failed");
        let record = repo.read();
        assert_eq!(
            record["fixed_items"][0]["commit"],
            &new[..7],
            "the map is applied whatever the push answered"
        );
        assert_eq!(record["rebase_map"][&old], new);
        assert_eq!(record["push_attempt"]["state"], "attempted");
        assert_eq!(reply["attempt"]["commit"], new);
        assert!(
            record.get("stages").is_none(),
            "a failed push records no restack stage"
        );
        assert!(fs::metadata(repo.map()).is_err(), "the map is consumed");
    }

    #[test]
    fn the_pushs_own_hop_reconciles_after_the_push() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        repo.advance("moved");
        let out = repo.push("branch");
        let reply = result(&out);
        let new = repo.head();
        assert_eq!(
            reply["reconciled"],
            json!([{"key": "sha-reconcile", "map_entries": 1, "fixed_items": 1, "pr_fixes": 1}])
        );
        let record = repo.read();
        assert_eq!(record["fixed_items"][0]["commit"], &new[..7]);
        assert_eq!(
            record["pr_comment_review"]["fixes"][0]["commit"],
            &new[..10]
        );
        assert!(
            record.get("restacks").is_none(),
            "the push's own rebase is no restack"
        );
        assert_eq!(repo.remote("ken-1"), new);
    }

    #[test]
    fn a_recorded_prefix_follows_each_hop_and_a_dropped_commit_stays_marked() {
        let repo = Repo::new("KEN-1", "");
        let feature = repo.head();
        let dup = commit(&repo.wt, "dup", "same\n", "dup");
        repo.record(json!({
            "fixed_items": [{"commit": &dup[..8]}],
            "pr_comment_review": {"fixes": [{"commit": &feature[..10]}]},
        }));
        commit(&repo.main, "dup", "same\n", "dup upstream");
        git(&repo.main, &["push", "-q", "origin", "main"]);
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let record = repo.read();
        assert_eq!(record["rebase_map"][&dup], "dropped");
        assert_eq!(
            record["fixed_items"][0]["commit"],
            format!("dropped:{}", &dup[..8])
        );
        let moved = repo.head();
        assert_eq!(
            record["pr_comment_review"]["fixes"][0]["commit"],
            &moved[..10]
        );
        repo.advance("again");
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let record = repo.read();
        assert_eq!(
            record["fixed_items"][0]["commit"],
            format!("dropped:{}", &dup[..8]),
            "a dropped commit stays marked"
        );
        assert_eq!(
            record["pr_comment_review"]["fixes"][0]["commit"],
            &repo.head()[..10],
            "a moved prefix follows the next hop"
        );
    }

    #[test]
    fn a_map_that_is_not_a_hop_record_refuses_and_keeps_the_file() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        let new = "c".repeat(40);
        record_with_fixes(&repo, &old);
        let before = repo.read();
        for (text, cause, line) in [
            ("not a map line\n".to_owned(), "restack-map-grammar", 1),
            (
                format!("rebase-map: {old} {new}\n"),
                "restack-map-grammar",
                1,
            ),
            (
                format!("rebase-hop:\nrebase-hop:\nrebase-map: {old} {new}\n"),
                "restack-map-grammar",
                1,
            ),
            (
                format!("rebase-hop:\nrebase-map: not-a-sha {new}\n"),
                "map-sha",
                2,
            ),
            (
                format!("rebase-hop:\nrebase-map: {old} not-a-sha\n"),
                "map-sha",
                2,
            ),
            (
                format!("rebase-hop:\nrebase-map: {old} {new}\nrebase-hop:\nnot a map line\n"),
                "restack-map-grammar",
                4,
            ),
            (
                format!("rebase-hop:\nrebase-map: {old} {new}\nrebase-unmapped: {old}\n"),
                "rebase-unmapped",
                3,
            ),
        ] {
            fs::write(repo.map(), &text).unwrap();
            let got = refusal(&repo.push("branch"));
            assert_eq!(
                got,
                format!(
                    "orch-runtime: rebase-map-unreadable cause={cause} line={line} file={}",
                    repo.map().display()
                ),
                "{text}"
            );
            assert_eq!(
                fs::read_to_string(repo.map()).unwrap(),
                text,
                "the file is kept"
            );
            assert_eq!(
                repo.read(),
                before,
                "no hop applies from a map that does not parse whole: {text}"
            );
        }
        let map = repo.map();
        fs::write(&map, format!("rebase-hop:\nrebase-map: {old} {new}\n")).unwrap();
        let mode = |m: u32| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&map, fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o000);
        let got = refusal(&repo.push("branch"));
        mode(0o644);
        assert!(
            got.starts_with(&format!(
                "orch-runtime: rebase-map-unreadable cause=map-read file={}",
                map.display()
            )),
            "{got}"
        );
        assert_eq!(repo.read(), before, "an unreadable map applies nothing");
        assert_eq!(
            repo.remote("ken-1"),
            "",
            "every refusal lands before the push"
        );
    }

    #[test]
    fn one_hop_never_chains_its_own_mappings() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        let mid = "c".repeat(40);
        let last = "d".repeat(40);
        fs::write(
            repo.map(),
            format!("rebase-hop:\nrebase-map: {old} {mid}\nrebase-map: {mid} {last}\n"),
        )
        .unwrap();
        let out = repo.push("branch");
        assert_eq!(
            repo.read()["fixed_items"][0]["commit"],
            &mid[..7],
            "{}",
            stderr(&out)
        );
    }

    #[test]
    fn a_map_with_no_record_refuses_keeps_the_file_and_reconciles_on_the_rerun() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        let new = "c".repeat(40);
        let text = format!("rebase-hop:\nrebase-map: {old} {new}\n");
        fs::write(repo.map(), &text).unwrap();
        let line = refusal(&repo.push("branch"));
        assert!(
            line.starts_with("orch-runtime: restack-map-nostate issue=KEN-1"),
            "{line}"
        );
        assert!(
            !line.contains("push-exit"),
            "it refuses before the push: {line}"
        );
        assert_eq!(fs::read_to_string(repo.map()).unwrap(), text);
        assert_eq!(repo.remote("ken-1"), "");
        record_with_fixes(&repo, &old);
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(
            repo.read()["fixed_items"][0]["commit"],
            &new[..7],
            "the kept map reconciles on the re-run"
        );
        assert!(
            fs::metadata(repo.map()).is_err(),
            "and goes once its hop is recorded"
        );
    }

    #[test]
    fn a_record_that_cannot_be_written_keeps_the_map() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        let before = repo.read();
        let text = format!("rebase-hop:\nrebase-map: {old} {}\n", "c".repeat(40));
        fs::write(repo.map(), &text).unwrap();
        let mode = |m: u32| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                repo.record_path("KEN-1").parent().unwrap(),
                fs::Permissions::from_mode(m),
            )
            .unwrap();
        };
        mode(0o555);
        let out = repo.push("branch");
        mode(0o755);
        assert!(
            refusal(&out).starts_with("orch-runtime: restack-map-write issue=KEN-1"),
            "{}",
            stderr(&out)
        );
        assert_eq!(repo.read(), before);
        assert_eq!(fs::read_to_string(repo.map()).unwrap(), text);
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn a_map_that_cannot_be_removed_fails_the_call() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        let map = repo.map();
        fs::write(
            &map,
            format!("rebase-hop:\nrebase-map: {old} {}\n", "c".repeat(40)),
        )
        .unwrap();
        let dir = map.parent().unwrap().to_path_buf();
        // Let the publisher take its lock before testing map removal.
        let lock = agent_runtime::record::lock_path(&dir.join("kendex-push"));
        fs::File::create_new(lock).unwrap();
        let mode = |m: u32| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o555);
        let out = repo.push("branch");
        mode(0o755);
        let line = refusal(&out);
        assert!(
            line.starts_with(&format!(
                "orch-runtime: restack-map-clear file={}",
                map.display()
            )),
            "{line}"
        );
        assert_eq!(repo.remote("ken-1"), "", "it refuses before the push");
    }

    /// A published branch, a base that moved, and the worktree skill's own
    /// guarded restack, which leaves its hop in the map. The restack's live
    /// read asks this build of the runtime, as an install's wrapper would
    /// ask its own.
    fn restacked(repo: &Repo) {
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        repo.advance("moved");
        let out = program(worktree_cli())
            .args(["create", &repo.item, "--restack"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(out.status.success(), "restack: {}", stderr(&out));
        assert!(fs::metadata(repo.map()).is_ok(), "the restack left its hop");
    }

    #[test]
    fn two_hops_in_one_file_carry_a_record_through_both() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        let mid = "c".repeat(40);
        let last = "d".repeat(40);
        fs::write(
            repo.map(),
            format!(
                "rebase-hop:\nrebase-map: {old} {mid}\nrebase-hop:\nrebase-map: {mid} {last}\n"
            ),
        )
        .unwrap();
        // The planted SHAs name no commit the push could publish, so the
        // row reads the reconcile, which lands before the push.
        let out = repo.push("branch");
        let record = repo.read();
        assert_eq!(
            record["fixed_items"][0]["commit"],
            &last[..7],
            "{}",
            stderr(&out)
        );
        assert_eq!(
            record["pr_comment_review"]["fixes"][0]["commit"],
            &last[..10]
        );
        assert_eq!(record["restacks"], 2, "each hop is its own restack");
    }

    #[test]
    fn each_restack_hop_counts_once_and_the_push_hop_counts_none() {
        let repo = Repo::new("KEN-1", "");
        record_with_fixes(&repo, &repo.head());
        restacked(&repo);
        let hop = fs::read_to_string(repo.map()).unwrap();
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(repo.read()["restacks"], 1);
        fs::write(repo.map(), &hop).unwrap();
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(
            repo.read()["restacks"],
            1,
            "a hop the record holds whole counts no second restack"
        );
        repo.advance("again");
        let out = repo.push("branch");
        assert_eq!(result(&out)["reconciled"][0]["key"], "sha-reconcile");
        assert_eq!(repo.read()["restacks"], 1, "the push's own hop counts none");
    }

    /// One finished range validation at the worktree's head, through the
    /// runtime's own validation entry: its run directory.
    fn range_run(repo: &Repo, base: &str) -> String {
        let mut command = isolated();
        for (k, v) in &repo.env {
            command.env(k, v);
        }
        let out = command
            .args(["validate", "entry", "--worktree", repo.wt.to_str().unwrap()])
            .args([
                "--validate-mode",
                "range",
                "--base",
                base,
                "--attached",
                "--poll",
                "1",
            ])
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.wt)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(text.contains("validate=pass"), "{text}\n{}", stderr(&out));
        text.lines()
            .find_map(|l| l.strip_prefix("state=started run-dir="))
            .and_then(|l| l.split(' ').next())
            .unwrap()
            .to_owned()
    }

    const RANGE: &str = "DEV_VALIDATE_RANGE_CMD = \"true\"\nDEV_VALIDATE_CMD = \"true\"\n";

    #[test]
    fn a_legacy_validation_file_allows_worktree_reuse_and_a_new_run() {
        let repo = Repo::new("KEN-1", RANGE);
        // Released orch left help and log files beside its run directories.
        let legacy = repo.wt.join("tmp/dev-validate-help.txt");
        fs::write(&legacy, "legacy help\n").unwrap();
        let live = isolated()
            .args(["validate", "entry", "--live", "--worktree"])
            .arg(&repo.wt)
            .current_dir(&repo.wt)
            .output()
            .unwrap();
        assert_eq!(live.status.code(), Some(1), "{}", stderr(&live));
        assert_eq!(live.stdout, b"live=none\n");

        let base = repo.advance("moved");
        let reuse = program(worktree_cli())
            .args(["create", &repo.item, "--reuse"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(reuse.status.success(), "{}", stderr(&reuse));
        git(&repo.wt, &["merge-base", "--is-ancestor", &base, "HEAD"]);

        // The whole install, the github package Repo links among it.
        fs::remove_file(repo.wt.join(".agents/skills/github")).unwrap();
        support::install_orch_scripts(&repo.wt);
        let run = range_run(&repo, &base);
        let name = Path::new(&run).file_name().unwrap().to_str().unwrap();
        let index = fs::read_to_string(repo.wt.join("tmp/validation-runs")).unwrap();
        assert_eq!(index, format!("dev-validate-runs-v1\n{name}\n"));
        assert_eq!(fs::read_to_string(&legacy).unwrap(), "legacy help\n");
    }

    #[test]
    fn the_restack_stage_records_the_newest_finished_run_for_its_head_once() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        repo.record(json!({}));
        let earlier = range_run(&repo, "origin/main");
        restacked(&repo);
        let run = range_run(&repo, "origin/main");
        let out = repo.push("branch");
        let reply = result(&out);
        assert_eq!(reply["stage"], run, "{reply}");
        let record = repo.read();
        let stages = record["stages"].as_array().unwrap();
        assert_eq!(stages.len(), 1, "{record}");
        let stage = &stages[0];
        assert_eq!(
            (
                stage["kind"].clone(),
                stage["reason"].clone(),
                stage["round_id"].clone(),
                stage["run_dir"].clone()
            ),
            (json!("validate"), json!("restack"), Value::Null, json!(run))
        );
        assert!(stage["start"].is_u64() && stage["end"].is_u64(), "{stage}");
        assert_eq!(stage["outcome"], "pass");
        assert_eq!(stage["proof"]["head"], repo.head());
        assert_ne!(
            stage["run_dir"], earlier,
            "a run for another head is no candidate"
        );
        let row = &record["validate_rounds"][0];
        assert_eq!(
            (row["kind"].clone(), row["mode"].clone()),
            (json!("restack"), json!("range"))
        );
        assert!(
            row["seconds"].is_u64() && row["round_id"].as_str().unwrap().starts_with("restack-")
        );
        let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
        let base = git(&repo.wt, &["merge-base", "HEAD", "origin/main"]);
        let proof = isolated()
            .args(["--state-dir", repo.state.to_str().unwrap()])
            .args([
                "read-proof",
                "--item",
                "KEN-1",
                "--need",
                "restack",
                "--tree",
                &tree,
                "--head",
                &repo.head(),
                "--base",
                &base,
            ])
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .env("DEV_VALIDATE_RANGE_CMD", "true")
            .env("DEV_VALIDATE_CMD", "true")
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert_eq!(
            result(&proof)["proof"],
            "complete",
            "read-proof reads the restack stage"
        );
        let again = repo.push("branch");
        assert_eq!(exit(&again), Some(0), "{}", stderr(&again));
        assert_eq!(
            repo.read()["stages"].as_array().unwrap().len(),
            1,
            "once per run directory"
        );
    }

    /// A round's stage spells its run's directory from the record's
    /// worktree, which may name the checkout through a link: the restack
    /// push over that same run records no second stage and no second
    /// validation row.
    #[test]
    fn a_run_a_round_recorded_through_another_spelling_of_its_worktree_is_recorded_once() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        let link = repo.root.join("link");
        std::os::unix::fs::symlink(&repo.wt, &link).unwrap();
        repo.record(json!({"worktree": link.display().to_string()}));
        restacked(&repo);
        let run = range_run(&repo, "origin/main");
        let spelled = link.join("tmp").join(Path::new(&run).file_name().unwrap());
        let mut record = repo.read();
        record["stages"] = json!([{"kind": "validate", "round_id": "r1", "start": 1, "end": 2,
                                   "run_dir": spelled.display().to_string(), "outcome": "pass"}]);
        fs::write(repo.record_path("KEN-1"), record.to_string()).unwrap();
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let record = repo.read();
        assert_eq!(
            record["stages"].as_array().map(Vec::len),
            Some(1),
            "{record}"
        );
        assert!(record.get("validate_rounds").is_none(), "{record}");
    }

    #[test]
    fn an_unrecorded_timing_write_keeps_the_push_verdict_and_the_retry_identity() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        repo.record(json!({}));
        restacked(&repo);
        let run = range_run(&repo, "origin/main");
        fs::remove_file(Path::new(&run).join("paths")).ok();
        fs::create_dir_all(Path::new(&run).join("paths")).unwrap();
        let out = repo.push("branch");
        assert_eq!(
            exit(&out),
            Some(0),
            "the timing write is advisory: {}",
            stderr(&out)
        );
        let reply = result(&out);
        assert!(
            reply["stage"].as_str().unwrap().starts_with("unrecorded"),
            "{reply}"
        );
        let pending = repo.map().with_file_name("kendex-restack-validation");
        assert!(
            fs::read_to_string(pending).unwrap().contains(&run),
            "the run's identity is kept"
        );
    }

    #[test]
    fn a_publication_retry_keeps_the_restack_runs_identity() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        repo.record(json!({}));
        restacked(&repo);
        let run = range_run(&repo, "origin/main");
        let path = repo.planted_git("land-and-kill");
        let out = repo.op_env(
            "KEN-1",
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[("PATH", &path)],
        );
        assert_eq!(exit(&out), Some(75), "{}", stderr(&out));
        let id = result(&out)["attempt"]["id"].clone();
        assert_eq!(repo.remote("ken-1"), repo.head());
        assert!(
            fs::metadata(repo.map()).is_err(),
            "the map was reconciled before the transport"
        );
        assert!(repo.read().get("stages").is_none());
        let pending = repo.map().with_file_name("kendex-restack-validation");
        assert!(pending.is_file());
        repo.lift("land-and-kill");
        let reject_send = repo.planted_git("fail");
        let out = repo.retry(&id, &[("PATH", &reject_send)]);
        assert_eq!(result(&out)["stage"], run, "{}", stderr(&out));
        assert!(
            fs::metadata(&pending).is_err(),
            "the identity goes once the stage is written"
        );
        assert_eq!(
            result(&repo.retry(&id, &[]))["attempt"]["outcome"],
            "confirmed"
        );
        assert_eq!(repo.read()["stages"].as_array().unwrap().len(), 1);
        assert_eq!(repo.read()["validate_rounds"].as_array().unwrap().len(), 1);
        assert_eq!(
            fs::read_to_string(repo.root.join("push.calls")).unwrap(),
            "push\n"
        );
        let next = commit(&repo.wt, "next", "next", "next");
        let marker = json!({"issue":repo.item,"head":next,"run_dir":run}).to_string();
        fs::write(&pending, &marker).unwrap();
        assert_eq!(
            result(&repo.retry(&id, &[]))["attempt"]["outcome"],
            "confirmed"
        );
        assert_eq!(fs::read_to_string(pending).unwrap(), marker);
    }

    #[test]
    fn a_skip_or_a_push_time_rewrite_records_no_earlier_run() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        repo.record(json!({}));
        range_run(&repo, "origin/main");
        repo.advance("moved");
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert!(
            repo.read().get("stages").is_none(),
            "a push-time rewrite binds no earlier run"
        );
    }

    #[test]
    fn the_post_push_record_publishes_nothing_and_consumes_no_map() {
        let repo = Repo::new("KEN-1", RANGE);
        repo.link_agents();
        repo.record(json!({}));
        let run = range_run(&repo, "origin/main");
        let map = format!("rebase-unmapped: {}\n", repo.head());
        fs::write(repo.map(), &map).unwrap();
        let request = |dir: &str| json!({"op": "record-push", "mode": "record-restack-validation", "worktree": repo.wt, "run_dir": dir});
        let reply = result(&repo.op(request(&run)));
        assert_eq!(reply["stage"], run);
        assert_eq!(
            fs::read_to_string(repo.map()).unwrap(),
            map,
            "recording consumes no map"
        );
        assert_eq!(repo.remote("ken-1"), "", "recording publishes nothing");
        commit(&repo.wt, "later", "later\n", "later");
        let reply = result(&repo.op(request(&run)));
        assert_eq!(
            reply["stage"], "unrecorded cause=no-run",
            "a run for another head is unavailable"
        );
        assert_eq!(repo.read()["stages"].as_array().unwrap().len(), 1);
    }

    const BASE: &str = "ORCH_DELIVERY = \"push-base\"\n";

    #[test]
    fn the_delivery_setting_selects_the_publication_mode() {
        let repo = Repo::new("KEN-1", BASE);
        repo.record(json!({}));
        assert_eq!(
            refusal(&repo.push("branch")),
            "orch-runtime: delivery-phase phase=missing"
        );
        let bad = repo.op(json!({"op": "record-push", "mode": "publish", "worktree": repo.wt, "base": "abc", "head": repo.head()}));
        assert!(
            refusal(&bad).starts_with("orch-runtime: delivery-phase mode=publish"),
            "{}",
            stderr(&bad)
        );
        let pr = Repo::new("KEN-1", "");
        pr.record(json!({}));
        assert_eq!(
            refusal(&pr.push("prepare")),
            "orch-runtime: delivery-phase delivery=pr"
        );
        assert_eq!(
            repo.remote("main"),
            git(&repo.main, &["rev-parse", "HEAD"]),
            "no base publication"
        );
        // A delivery word outside the two refuses the publication on either
        // route, never read as a pull request.
        let misspelt = Repo::new("KEN-1", "ORCH_DELIVERY = \"push_base\"\n");
        misspelt.record(json!({}));
        assert_eq!(
            refusal(&misspelt.push("branch")),
            "orch-runtime: setting-invalid key=ORCH_DELIVERY value=push_base"
        );
        assert_eq!(misspelt.remote("ken-1"), "", "no branch publication");
    }

    #[test]
    fn the_checkpoint_publishes_the_guarded_branch_under_either_delivery() {
        let repo = Repo::new("KEN-1", BASE);
        repo.record(json!({}));
        let base = repo.remote("main");
        let out = repo.push("checkpoint");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(repo.remote("ken-1"), repo.head());
        assert_eq!(repo.remote("main"), base, "a checkpoint publishes no base");
    }

    fn prepared(repo: &Repo) -> Value {
        let out = repo.push("prepare");
        assert_eq!(
            exit(&out),
            Some(0),
            "{}{}",
            stderr(&out),
            String::from_utf8_lossy(&out.stdout)
        );
        result(&out)["prepared"].clone()
    }

    #[test]
    fn preparation_returns_its_receipt_before_validation_or_transport() {
        let repo = Repo::new(
            "KEN-1",
            &format!("{BASE}DEV_VALIDATE_RANGE_CMD = \"touch tmp/validated\"\n"),
        );
        repo.record(json!({}));
        let base = repo.remote("main");
        let receipt = prepared(&repo);
        assert_eq!(receipt["before"], base);
        assert_eq!(receipt["commit"], repo.head());
        assert_eq!(repo.message(), "feature", "one commit keeps its message");
        assert_eq!(repo.remote("main"), base, "preparation leaves the base");
        assert!(
            fs::metadata(repo.wt.join("tmp/validated")).is_err(),
            "preparation runs no validation"
        );
    }

    #[test]
    fn a_fold_names_the_item_and_carries_every_folded_subject_through_the_gate() {
        let repo = Repo::new("KEN-1", BASE);
        repo.record(json!({}));
        git(
            &repo.wt,
            &[
                "commit",
                "-q",
                "--amend",
                "-m",
                "docs: describe the feature",
            ],
        );
        repo.arm_gate();
        commit(&repo.wt, "flag", "flag\n", "feat(KEN-1): add the flag");
        let out = repo.push("checkpoint");
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        git(
            &repo.wt,
            &[
                "push",
                "-q",
                "origin",
                "HEAD:refs/heads/recovery/ken-1-review-1-1",
            ],
        );
        git(&repo.wt, &["fetch", "-q", "origin"]);
        commit(&repo.wt, "path", "path\n", "fix(KEN-1): quote the path");
        let receipt = prepared(&repo);
        let before = receipt["before"].as_str().unwrap();
        assert_eq!(
            git(
                &repo.wt,
                &["rev-list", "--count", &format!("{before}..HEAD")]
            ),
            "1"
        );
        assert_eq!(
            repo.message(),
            "feat(KEN-1): add the flag\n\n- docs: describe the feature\n- feat(KEN-1): add the flag\n- fix(KEN-1): quote the path"
        );
        assert!(
            fs::metadata(repo.map().with_file_name("kendex-fold-message")).is_err(),
            "the message file is removed"
        );
    }

    #[test]
    fn a_fold_whose_headers_never_name_the_item_refuses_before_it_folds() {
        let repo = Repo::new("KEN-1", BASE);
        repo.record(json!({}));
        commit(&repo.wt, "child", "child\n", "feat(KEN-2): the first child");
        let head = repo.head();
        assert_eq!(
            refusal(&repo.push("prepare")),
            "orch-runtime: delivery-message item=KEN-1 cause=no-item-header commits=2"
        );
        assert_eq!(repo.head(), head, "nothing is folded");
        assert_eq!(repo.message(), "feat(KEN-2): the first child");
    }

    fn read_only_slot_queue(repo: &Repo) {
        let queue = repo.main.join("tmp/nested-slots/queue");
        fs::create_dir_all(&queue).unwrap();
        let mut permissions = fs::metadata(&queue).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&queue, permissions).unwrap();
    }

    #[test]
    fn confined_publication_leaves_validation_to_the_overseer_before_starting_a_run() {
        let range = "DEV_VALIDATE_RANGE_CMD = \"touch ../../main/tmp/nested-slots/queue/slot\"\nDEV_VALIDATE_CMD = \"true\"\n";
        let repo = Repo::new("KEN-1", &format!("{BASE}{range}"));
        repo.link_agents();
        repo.record(json!({}));
        read_only_slot_queue(&repo);
        let receipt = prepared(&repo);
        let out = repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": receipt["before"], "head": receipt["commit"]}),
            &[(agent_runtime::confine::CONFINED_VAR, "1")],
        );
        assert!(
            orch_runtime::validate::files::runs(&repo.wt)
                .unwrap()
                .is_empty(),
            "confined publication started validation: {}",
            stderr(&out)
        );
        assert_eq!(exit(&out), Some(1));
        assert_eq!(
            refusal(&out),
            "orch-runtime: delivery-validate cause=confined route=overseer-run-validation"
        );
        assert_eq!(repo.remote("main"), receipt["before"]);
    }

    #[test]
    fn publication_reuses_a_standalone_range_pass_at_the_prepared_base() {
        let repo = Repo::new("KEN-1", &format!("{BASE}{RANGE}"));
        repo.link_agents();
        repo.record(json!({}));
        let receipt = prepared(&repo);
        let base = receipt["before"].as_str().unwrap();
        let run = range_run(&repo, base);
        let reply = result(&repo.op(json!({
            "op": "record-push", "mode": "publish", "worktree": repo.wt,
            "base": base, "head": receipt["commit"],
        })));
        assert_eq!(reply["delivery"]["commit"], receipt["commit"]);
        assert!(reply["delivery"]["at"].is_string());
        let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].dir, Path::new(&run));
    }

    #[test]
    fn a_lost_base_reply_cannot_supply_a_publication_time() {
        let repo = Repo::new("KEN-1", &format!("{BASE}{RANGE}"));
        repo.link_agents();
        repo.record(json!({}));
        let receipt = prepared(&repo);
        let base = receipt["before"].as_str().unwrap();
        range_run(&repo, base);
        let request = json!({
            "op": "record-push", "mode": "publish", "worktree": repo.wt,
            "base": base, "head": receipt["commit"],
        });
        let path = repo.planted_git("land-and-fail");
        let lost = repo.op_env("KEN-1", &request, &[("PATH", &path)]);
        assert_eq!(exit(&lost), Some(75), "{}", stderr(&lost));
        assert!(result(&lost).get("delivery").is_none());
        assert_eq!(repo.remote("main"), receipt["commit"]);
        let id = result(&lost)["attempt"]["id"].clone();
        assert!(id.is_string());
        repo.lift("land-and-fail");
        let retry = json!({
            "op": "record-push", "mode": "retry", "worktree": repo.wt, "attempt_id": id,
            "base": base, "head": receipt["commit"],
        });
        let no_send = repo.planted_git("fail");
        let proof = repo.op_env("KEN-1", &retry, &[("PATH", &no_send)]);
        assert_eq!(exit(&proof), Some(75), "{}", stderr(&proof));
        let proof = result(&proof);
        assert_eq!(proof["attempt"]["id"], id);
        assert_eq!(proof["attempt"]["commit"], receipt["commit"]);
        assert_eq!(proof["attempt"]["outcome"], "held");
        assert_eq!(proof["attempt"]["cause"], "publication-time-unproved");
        assert_eq!(proof["attempt"]["overseer"]["role"], "item-overseer");
        assert_eq!(proof["attempt"]["overseer"]["item"], repo.item);
        assert_eq!(proof["attempt"]["overseer"]["checkout"], json!(repo.main));
        assert!(proof.get("delivery").is_none());

        let attempt = repo.read()["push_attempt"].clone();
        let mut tampered = attempt.clone();
        tampered["send"]["repositories"] = json!([repo.root.join("untrusted")]);
        repo.record(json!({"push_attempt": tampered}));
        let refusal = result(&repo.op_env("KEN-1", &retry, &[("PATH", &no_send)]));
        assert_eq!(refusal["attempt"]["cause"], "base-destination-mismatch");
        assert_eq!(refusal["attempt"]["outcome"], "unresolved");
        repo.record(json!({"push_attempt": attempt}));
        git(&repo.main, &["pull", "--ff-only"]);
        let later = repo.advance("later");
        assert_ne!(later, receipt["commit"]);
        let moved = result(&repo.op_env("KEN-1", &retry, &[("PATH", &no_send)]));
        assert_eq!(moved["attempt"]["outcome"], "unresolved");
        assert_eq!(moved["attempt"]["cause"], "remote-moved");
        assert!(moved.get("delivery").is_none());
        for out in [repo.push("prepare"), repo.op(request)] {
            assert_eq!(exit(&out), Some(75));
            assert_eq!(result(&out)["attempt"]["id"], id);
            assert_eq!(result(&out)["attempt"]["cause"], "retry-required");
        }
        assert_eq!(
            fs::read_to_string(repo.root.join("push.calls")).unwrap(),
            "push\n"
        );
    }

    #[test]
    fn publication_reuses_a_range_pass_covering_the_rebased_scope() {
        let cmd = "DEV_VALIDATE_RANGE_CMD = \"git diff --check $DEV_VALIDATE_BASE -- && cat tmp/scope\"\nDEV_VALIDATE_CMD = \"true\"\n";
        for (old_text, covering) in [("retained trailing space \n", false), ("clean\n", true)] {
            let repo = Repo::new("KEN-1", &format!("{BASE}{cmd}"));
            repo.link_agents();
            repo.record(json!({}));
            fs::write(repo.wt.join("tmp/scope"), "").unwrap();
            fs::write(repo.wt.join("feature"), format!("{old_text}before\n")).unwrap();
            git(&repo.wt, &["add", "feature"]);
            git(&repo.wt, &["commit", "--amend", "--no-edit", "-q"]);
            let old_head = repo.head();
            let base = repo.remote("main");
            let record_run = |run: &str| {
                let recorded = result(&repo.op(json!({
                    "op": "record-push", "mode": "record-restack-validation", "worktree": repo.wt,
                    "run_dir": run,
                })));
                assert_eq!(recorded["stage"], run);
            };
            let previous = covering.then(|| {
                let run = range_run(&repo, &base);
                record_run(&run);
                run
            });
            commit(
                &repo.wt,
                "feature",
                &format!("{old_text}after\n"),
                "fix(KEN-1): fix feature",
            );
            let receipt = prepared(&repo);
            assert_eq!(receipt["before"], base);
            let head = receipt["commit"].as_str().unwrap();
            let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
            assert!(
                !git(&repo.wt, &["rev-list", head])
                    .lines()
                    .any(|sha| sha == old_head)
            );
            for from in [&base, &old_head] {
                assert_eq!(
                    git(&repo.wt, &["diff", "--name-only", from, head, "--"]),
                    "feature"
                );
            }
            // Selection can report the same branch points while a check
            // still reads the original comparison base.
            fs::write(
                repo.wt.join("tmp/scope"),
                format!("validate: scope=rebased base={old_head} old-point={base} point={base}\nvalidate: lanes=all selection=all\n"),
            )
            .unwrap();
            let run = range_run(&repo, &old_head);
            record_run(&run);

            let proof = isolated()
                .args(["--state-dir", repo.state.to_str().unwrap()])
                .args([
                    "read-proof",
                    "--item",
                    &repo.item,
                    "--need",
                    "submit",
                    "--tree",
                    &tree,
                    "--head",
                    head,
                    "--base",
                    &base,
                ])
                .envs(repo.env.iter().map(|(key, value)| (key, value)))
                .current_dir(&repo.main)
                .output()
                .unwrap();
            let proof = result(&proof);
            assert_eq!(
                proof["proof"],
                if covering { "complete" } else { "missing" },
                "prior proof: {previous:?}"
            );
            if let Some(previous) = previous {
                assert_eq!(proof["rows"][0]["run_dir"], run);
                assert_eq!(proof["rows"][1]["run_dir"], previous);
            }
            let out = repo.op(json!({
                "op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": base, "head": head,
            }));
            let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
            assert_eq!(runs.len(), 2);
            if covering {
                assert_eq!(result(&out)["delivery"]["commit"], head);
                assert_eq!(repo.remote("main"), head);
            } else {
                assert!(refusal(&out).starts_with("orch-runtime: delivery-validate"));
                assert_eq!(repo.remote("main"), base);
                let fallback = runs.iter().find(|row| row.dir != Path::new(&run)).unwrap();
                assert_eq!(fallback.get("validate-base"), base);
                assert_eq!(fallback.verdict().unwrap(), "FAILING");
            }
        }
    }

    #[test]
    fn a_docs_pass_is_reused_only_while_its_tree_is_docs_only_against_the_prepared_base() {
        let docs = "DEV_VALIDATE_TEXT_CMD = \"true\"\n";
        for moved in [false, true] {
            let repo = Repo::new("KEN-1", &format!("{BASE}{RANGE}{docs}"));
            repo.link_agents();
            repo.record(json!({}));
            git(&repo.wt, &["rm", "-q", "feature"]);
            fs::write(repo.wt.join("note.md"), "note\n").unwrap();
            git(&repo.wt, &["add", "note.md"]);
            git(
                &repo.wt,
                &["commit", "--amend", "-q", "-m", "docs(KEN-1): add the note"],
            );
            let docs_run = range_run(&repo, &repo.remote("main"));
            let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
            assert_eq!(runs[0].get("validate-mode"), "docs");
            let tree = git(&repo.wt, &["rev-parse", "HEAD^{tree}"]);
            if moved {
                // Upstream changes the product file and the branch keeps
                // the old text: the same tree now carries a code diff.
                commit(&repo.main, "base", "moved\n", "moved");
                git(&repo.main, &["push", "-q", "origin", "main"]);
                prepared(&repo);
                commit(&repo.wt, "base", "base\n", "fix(KEN-1): keep the base text");
            }
            let receipt = prepared(&repo);
            let (base, head) = (receipt["before"].as_str().unwrap(), &receipt["commit"]);
            assert_eq!(git(&repo.wt, &["rev-parse", "HEAD^{tree}"]), tree);
            let out = repo.op(json!({
                "op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": base, "head": head,
            }));
            assert_eq!(result(&out)["delivery"]["commit"], *head);
            let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
            let own: Vec<_> = runs
                .iter()
                .filter(|run| run.dir != Path::new(&docs_run))
                .map(|run| (run.get("validate-mode"), run.get("validate-base")))
                .collect();
            assert_eq!(
                own,
                if moved { vec![("range", base)] } else { vec![] },
                "moved: {moved}"
            );
        }
    }

    /// With no standing pass, a docs-only publication runs its docs command
    /// from the prepared base, with or without a declared range command,
    /// and the push confirms that run.
    #[test]
    fn a_fresh_docs_publication_validates_from_the_prepared_base() {
        let docs = "DEV_VALIDATE_TEXT_CMD = \"printf %s $DEV_VALIDATE_BASE > tmp/docs-base\"\n";
        for range in [RANGE, ""] {
            let repo = Repo::new("KEN-1", &format!("{BASE}{range}{docs}"));
            repo.link_agents();
            repo.record(json!({}));
            git(&repo.wt, &["rm", "-q", "feature"]);
            fs::write(repo.wt.join("note.md"), "note\n").unwrap();
            git(&repo.wt, &["add", "note.md"]);
            git(
                &repo.wt,
                &["commit", "--amend", "-q", "-m", "docs(KEN-1): add the note"],
            );
            let receipt = prepared(&repo);
            let (base, head) = (receipt["before"].as_str().unwrap(), &receipt["commit"]);
            let out = repo.op(json!({
                "op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": base, "head": head,
            }));
            assert_eq!(
                result(&out)["delivery"]["commit"],
                *head,
                "range: {range:?}"
            );
            assert_eq!(repo.remote("main"), *head, "range: {range:?}");
            let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
            let own: Vec<_> = runs
                .iter()
                .map(|run| (run.get("validate-mode"), run.get("validate-base")))
                .collect();
            assert_eq!(own, vec![("docs", base)], "range: {range:?}");
            assert_eq!(
                fs::read_to_string(repo.wt.join("tmp/docs-base")).unwrap(),
                base,
                "range: {range:?}"
            );
        }
    }

    #[test]
    fn publication_validates_the_exact_prepared_head_then_transports_it() {
        let range = "DEV_VALIDATE_RANGE_CMD = \"test ! -e tmp/fail && git rev-parse HEAD > tmp/validated\"\nDEV_VALIDATE_CMD = \"true\"\n";
        let repo = Repo::new("KEN-1", &format!("{BASE}{range}"));
        repo.link_agents();
        repo.record(json!({}));
        let base = repo.remote("main");
        let publish = |receipt: &Value| {
            repo.op(
                json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": receipt["before"], "head": receipt["commit"]}),
            )
        };
        let receipt = prepared(&repo);
        commit(&repo.wt, "late", "late\n", "fix(KEN-1): late");
        assert!(refusal(&publish(&receipt)).starts_with("orch-runtime: delivery-validate"));
        assert_eq!(
            repo.remote("main"),
            base,
            "a changed head publishes nothing"
        );
        let receipt = prepared(&repo);
        fs::write(repo.wt.join("tmp/fail"), "").unwrap();
        assert!(refusal(&publish(&receipt)).starts_with("orch-runtime: delivery-validate"));
        assert_eq!(
            repo.remote("main"),
            base,
            "a failed validation publishes nothing"
        );
        fs::remove_file(repo.wt.join("tmp/fail")).unwrap();
        let out = publish(&receipt);
        let reply = result(&out);
        assert_eq!(
            fs::read_to_string(repo.wt.join("tmp/validated"))
                .unwrap()
                .trim(),
            receipt["commit"]
        );
        assert_eq!(
            repo.remote("main"),
            receipt["commit"],
            "the exact prepared head reaches the base"
        );
        assert_eq!(reply["delivery"]["commit"], receipt["commit"]);
        assert!(reply["delivery"]["at"].is_string(), "{reply}");
    }

    /// The publication validates the prepared head under the publisher's
    /// delivery. A candidate checkout whose untracked settings name pull
    /// request delivery and a context its base's required CI holds would
    /// have that range deferred to CI, which runs nothing before the base
    /// transport.
    #[test]
    fn publication_validates_locally_whatever_delivery_the_candidate_names() {
        let range = "DEV_VALIDATE_RANGE_CMD = \"git rev-parse HEAD > tmp/validated\"\nDEV_VALIDATE_CMD = \"true\"\n";
        let repo = Repo::new("KEN-1", &format!("{BASE}{range}"));
        repo.link_agents();
        let exclude = repo.main.join(".git/info/exclude");
        let mut excluded = fs::read_to_string(&exclude).unwrap();
        excluded.push_str(".kendex/\n");
        fs::write(&exclude, excluded).unwrap();
        fs::create_dir_all(repo.wt.join(".kendex")).unwrap();
        fs::write(
            repo.wt.join(".kendex/settings.toml"),
            "[env]\nORCH_DELIVERY = \"pr\"\nDEV_VALIDATE_CI_CONTEXT = \"CI\"\n",
        )
        .unwrap();
        repo.record(json!({}));
        let base = repo.remote("main");
        // GitHub as it answers for a base whose merge queue requires the
        // context, the open pull request's base.
        let replies = json!({
            "repo view": {"text": "o/r\n"},
            "pr view --json": {"body": {"state": "OPEN", "baseRefName": "main"}},
            "repos/o/r/branches/main": {"body": {
                "commit": {"sha": base, "commit": {"committer": null}},
                "protected": false,
                "protection": {"required_status_checks": {"contexts": [], "checks": []}},
            }},
            "repos/o/r/rules/branches/main?per_page=100&page=1": {"body": [
                {"type": "merge_queue"},
                {"type": "required_status_checks",
                 "parameters": {"required_status_checks": [{"context": "CI"}]}},
            ]},
        });
        let file = repo.root.join("gh.json");
        fs::write(&file, replies.to_string()).unwrap();
        let ci_bin = repo.root.join("bin-ci");
        fs::create_dir_all(&ci_bin).unwrap();
        write_executable(
            &ci_bin.join("gh"),
            format!(
                "#!/bin/sh\nif [ \"$1 $2\" = 'pr list' ]; then exit 0; fi\nexec '{}' \"$@\"\n",
                support::fixtures().join("validate-gh/gh").display()
            ),
        );
        let path = tool_path(&[&ci_bin]);
        let log = repo.root.join("gh.log");
        let gh = [
            ("PATH", path.as_str()),
            ("GH_FAKE_REPLIES", file.to_str().unwrap()),
            ("GH_FAKE_LOG", log.to_str().unwrap()),
            ("GH_REPO", "o/r"),
        ];
        let out = repo.op_installed(
            &repo.main,
            &json!({"op": "record-push", "mode": "prepare", "worktree": repo.wt}),
            &gh,
        );
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let receipt = support::reply(&out)["result"]["prepared"].clone();
        let out = repo.op_installed(
            &repo.main,
            &json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": receipt["before"], "head": receipt["commit"]}),
            &gh,
        );
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        assert_eq!(
            fs::read_to_string(repo.wt.join("tmp/validated"))
                .map(|head| head.trim().to_owned())
                .ok(),
            receipt["commit"].as_str().map(str::to_owned),
            "the range ran locally over the prepared head: {}",
            support::reply(&out)["result"]["validation"]
        );
        assert_eq!(repo.remote("main"), receipt["commit"]);
    }

    #[test]
    fn fresh_base_publication_validation_uses_the_publishers_judgement() {
        let repo = Repo::new(
            "KEN-1",
            &format!("{BASE}DEV_VALIDATE_RANGE_CMD = \"true\"\n"),
        );
        repo.link_agents();
        let exclude = repo.main.join(".git/info/exclude");
        let mut excluded = fs::read_to_string(&exclude).unwrap();
        excluded.push_str(".kendex/\n");
        fs::write(&exclude, excluded).unwrap();
        let command = "git rev-parse HEAD > tmp/validated; test -e tmp/allow-validation";
        let override_text = format!("[env]\nDEV_VALIDATE_RANGE_CMD = {command:?}\n");
        for checkout in [&repo.main, &repo.wt] {
            fs::create_dir_all(checkout.join(".kendex")).unwrap();
        }
        fs::write(repo.main.join(".kendex/settings.toml"), override_text).unwrap();
        let candidate_settings = repo.wt.join(".kendex/settings.toml");
        let candidate_program = repo.wt.join("tmp/harness-only");
        write_executable(
            &candidate_program.with_file_name("change-scope"),
            "#!/bin/sh\ntouch tmp/candidate-classifier-ran\nexit 1\n",
        );
        fs::write(
            &candidate_settings,
            format!(
                "[env]\nDEV_VALIDATE_RANGE_CMD = \"true\"\nCHANGE_SCOPE_PATHS_CLI = {:?}\n",
                candidate_program.display().to_string()
            ),
        )
        .unwrap();
        repo.record(json!({}));
        let receipt = prepared(&repo);
        let base = receipt["before"].as_str().unwrap();
        let commit = receipt["commit"].as_str().unwrap();
        let request = json!({
            "op": "record-push", "mode": "publish", "worktree": repo.wt,
            "base": base, "head": commit,
        });

        let out = repo.op_installed(&repo.main, &request, &[]);
        assert!(refusal(&out).starts_with("orch-runtime: delivery-validate"));
        let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
        let red = runs.last().unwrap();
        assert_eq!(red.verdict().unwrap(), "FAILING");
        assert_eq!(red.proof().unwrap().cmd, command);
        assert!(!repo.wt.join("tmp/candidate-classifier-ran").exists());
        assert!(repo.read().get("push_attempt").is_none());
        assert_eq!(repo.remote("main"), base);

        fs::write(candidate_settings, "[env\n").unwrap();
        fs::write(repo.wt.join("tmp/allow-validation"), "").unwrap();
        let command = "git rev-parse HEAD > tmp/environment-only-validation";
        let out = repo.op_env(&repo.item, &request, &[("DEV_VALIDATE_RANGE_CMD", command)]);
        assert_eq!(result(&out)["delivery"]["commit"], commit);
        let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
        let green = runs.iter().find(|run| run.dir != red.dir).unwrap();
        assert_eq!(green.verdict().unwrap(), "pass");
        let proof = green.proof().unwrap();
        assert_eq!(proof.head, commit);
        assert_eq!(proof.tree, git(&repo.wt, &["rev-parse", "HEAD^{tree}"]));
        assert_eq!(proof.base, base);
        assert_eq!(proof.class_base.as_deref(), Some(base));
        assert_eq!(proof.cmd, command);
        assert_eq!(
            fs::read_to_string(repo.wt.join("tmp/environment-only-validation"))
                .unwrap()
                .trim(),
            commit,
        );
        assert_eq!(repo.remote("main"), commit);
    }

    #[test]
    fn publication_follows_a_validation_job_owned_outside_its_bounded_calls() {
        let range = "DEV_VALIDATE_RANGE_CMD = \"echo ready > tmp/validation-ready; while test ! -e tmp/validation-release; do sleep 0.1; done; git rev-parse HEAD > tmp/validated\"\nDEV_VALIDATE_CMD = \"true\"\n";
        let repo = Repo::new("KEN-1", &format!("{BASE}{range}"));
        repo.link_agents();
        repo.record(json!({}));
        let receipt = prepared(&repo);
        let (out, runner) = std::thread::scope(|scope| {
            let publication = scope.spawn(|| {
                repo.op_env(
                    &repo.item,
                    &json!({
                        "op": "record-push", "mode": "publish", "worktree": repo.wt,
                        "base": receipt["before"], "head": receipt["commit"],
                    }),
                    &[(agent_runtime::confine::CONFINED_VAR, "1")],
                )
            });
            let bound = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !repo.wt.join("tmp/validation-ready").exists() {
                if std::time::Instant::now() >= bound {
                    fs::write(repo.wt.join("tmp/validation-release"), "").unwrap();
                    panic!("publication validation did not reach its barrier");
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let runs = orch_runtime::validate::files::runs(&repo.wt).unwrap();
            let runner = fs::read_to_string(runs.last().unwrap().dir.join("runner")).unwrap();
            // Keep the command across the start call's one-second follow
            // budget so publication must follow the detached job again.
            std::thread::sleep(std::time::Duration::from_millis(1200));
            fs::write(repo.wt.join("tmp/validation-release"), "").unwrap();
            (publication.join().unwrap(), runner)
        });
        let answer = result(&out);
        assert!(
            runner
                .lines()
                .any(|line| matches!(line, "runner=setsid" | "runner=systemd")),
            "the validation executor must outlive a bounded follow call: {runner}"
        );
        assert_eq!(answer["validation"]["exit"], 0);
        assert_eq!(repo.remote("main"), receipt["commit"]);
        assert_eq!(
            fs::read_to_string(repo.wt.join("tmp/validated"))
                .unwrap()
                .trim(),
            receipt["commit"]
        );
    }

    #[test]
    fn a_micro_publication_checks_the_tier_and_runs_no_validation() {
        let repo = Repo::new("KEN-1", BASE);
        repo.link_agents();
        repo.record(json!({"tier": "micro"}));
        read_only_slot_queue(&repo);
        let receipt = prepared(&repo);
        let out = repo.op_env(
            &repo.item,
            &json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
            "base": receipt["before"], "head": receipt["commit"]}),
            &[(agent_runtime::confine::CONFINED_VAR, "1")],
        );
        let reply = result(&out);
        assert!(
            reply.get("validation").is_none(),
            "micro starts no validation: {reply}"
        );
        assert_eq!(repo.remote("main"), receipt["commit"]);
    }

    /// Where the main checkout's committed stage list leaves out
    /// `git-hooks`, as a repository whose lanes validate through the runner
    /// commits it, the armed chain proves nothing: a micro publication
    /// validates its range through the runner, a red run publishing
    /// nothing; a list outside its form refuses before any transport.
    #[test]
    fn a_micro_publication_validates_its_range_where_the_policy_runs_no_git_hooks() {
        let range = "DEV_VALIDATE_RANGE_CMD = \"test ! -e tmp/fail && git rev-parse HEAD > tmp/validated\"\nDEV_VALIDATE_CMD = \"true\"\n";
        let stages = "ORCH_STAGES = \"external-review local-review preflight doc-limits\"\n";
        let repo = Repo::new("KEN-1", &format!("{BASE}{stages}{range}"));
        repo.link_agents();
        repo.record(json!({"tier": "micro"}));
        let base = repo.remote("main");
        let publish = |repo: &Repo, receipt: &Value| {
            repo.op(
                json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": receipt["before"], "head": receipt["commit"]}),
            )
        };
        let receipt = prepared(&repo);
        fs::write(repo.wt.join("tmp/fail"), "").unwrap();
        assert!(
            refusal(&publish(&repo, &receipt)).starts_with("orch-runtime: delivery-validate"),
            "a red range run refuses the publication"
        );
        assert_eq!(repo.remote("main"), base, "a red run publishes nothing");
        fs::remove_file(repo.wt.join("tmp/fail")).unwrap();
        let reply = result(&publish(&repo, &receipt));
        assert_eq!(reply["validation"]["exit"], 0, "{reply}");
        assert_eq!(
            fs::read_to_string(repo.wt.join("tmp/validated"))
                .unwrap()
                .trim(),
            receipt["commit"]
        );
        assert_eq!(repo.remote("main"), receipt["commit"]);

        let misspelt = Repo::new("KEN-1", &format!("{BASE}ORCH_STAGES = \"git-hook\"\n"));
        misspelt.link_agents();
        misspelt.record(json!({"tier": "micro"}));
        let base = misspelt.remote("main");
        let receipt = prepared(&misspelt);
        assert_eq!(
            refusal(&publish(&misspelt, &receipt)),
            "orch-runtime: setting-invalid key=ORCH_STAGES value=git-hook"
        );
        assert_eq!(
            misspelt.remote("main"),
            base,
            "an unread policy publishes nothing"
        );
    }

    /// The micro cycle's own check refuses the publication where change-scope
    /// cannot classify the prepared range (none installed beside the
    /// configured path reader), then where the range earns a wider cycle (an
    /// instruction file), and neither publishes.
    #[test]
    fn a_micro_publication_unclassified_or_earning_more_publishes_nothing() {
        let repo = Repo::new("KEN-1", BASE);
        repo.link_agents();
        repo.record(json!({"tier": "micro"}));
        let base = repo.remote("main");
        let absent = repo.root.join("absent/harness-only");
        let publish = |receipt: &Value, env: &[(&str, &str)]| {
            repo.op_env(
                &repo.item,
                &json!({"op": "record-push", "mode": "publish", "worktree": repo.wt,
                "base": receipt["before"], "head": receipt["commit"]}),
                env,
            )
        };
        let receipt = prepared(&repo);
        assert_eq!(
            refusal(&publish(
                &receipt,
                &[("CHANGE_SCOPE_PATHS_CLI", absent.to_str().unwrap())]
            )),
            format!(
                "orch-runtime: delivery-tier result=orch-runtime: tier cause=dependency-absent skill=change-scope path={}",
                repo.root.join("absent/change-scope").display()
            )
        );
        assert_eq!(
            repo.remote("main"),
            base,
            "an unclassified range publishes nothing"
        );
        fs::create_dir_all(repo.wt.join(".github/workflows")).unwrap();
        commit(
            &repo.wt,
            ".github/workflows/ci.yml",
            "name: ci\n",
            "feat(KEN-1): workflow",
        );
        let receipt = prepared(&repo);
        assert_eq!(
            refusal(&publish(&receipt, &[])),
            "orch-runtime: delivery-tier result=tier=standard brief=start cause=excluded-path path=.github/workflows/ci.yml glob=.github/workflows/* estimate=- delta=- paths=2"
        );
        assert_eq!(repo.remote("main"), base, "a wider cycle publishes nothing");
    }

    #[test]
    fn a_conflicting_history_refuses_with_the_worktree_key_and_publishes_nothing() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        commit(&repo.wt, "base", "lane\n", "lane edit");
        commit(&repo.main, "base", "main\n", "main edit");
        git(&repo.main, &["push", "-q", "origin", "main"]);
        let out = repo.push("branch");
        assert_eq!(exit(&out), Some(1));
        let reply = result(&out);
        assert!(
            reply["push"]["stderr"]
                .as_str()
                .unwrap()
                .starts_with("worktree-push-rebase-failed:"),
            "{reply}"
        );
        assert_eq!(repo.remote("ken-1"), "");
    }

    #[test]
    fn restack_landing_survives_failed_topic_retry_when_only_the_base_holds_its_head() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let original = repo.head();
        assert_eq!(exit(&repo.push("branch")), Some(0));
        let base = commit(&repo.main, "feature", "feature\n", "integrated feature");
        git(&repo.main, &["push", "-q", "origin", "main"]);
        let admitted = repo.op(json!({
            "op":"record-push","mode":"check-live-round","worktree":repo.wt,"landing":true
        }));
        assert_eq!(exit(&admitted), Some(0), "{}", stderr(&admitted));
        let restack = program(worktree_cli())
            .args(["create", "KEN-1", "--restack"])
            .env("ORCH_RUNTIME_BINARY", support::binary())
            .env("PATH", tool_path(&[&repo.root.join("bin")]))
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(restack.status.success(), "{}", stderr(&restack));
        assert_eq!(repo.head(), base);
        let hook = repo.main.join(".git/hooks/pre-push");
        write_executable(
            &hook,
            "#!/bin/sh\nprintf 'pre-push: result=1\\n' >&2\nexit 1\n",
        );
        let refused = result(&repo.push("branch"));
        assert_eq!(refused["push"]["status"], "failed");
        assert_eq!(repo.remote("ken-1"), original);
        assert_eq!(
            repo.read()["restack_landing"]["head"],
            base,
            "the base's ref must not spend the landing owed to the topic ref"
        );
        fs::remove_file(hook).unwrap();
        let confirmed = result(&repo.push("branch"));
        assert_eq!(confirmed["push"]["status"], "confirmed");
        assert_eq!(repo.remote("ken-1"), base);
        assert!(repo.read().get("restack_landing").is_none());
    }

    #[test]
    fn a_push_whose_answer_is_lost_reads_unknown_and_keeps_the_map() {
        let repo = Repo::new("KEN-1", "");
        let old = repo.head();
        record_with_fixes(&repo, &old);
        repo.advance("moved");
        let path = repo.planted_git("kill");
        let out = repo.op_env(
            "KEN-1",
            &json!({"op": "record-push", "mode": "branch", "worktree": repo.wt}),
            &[("PATH", &path)],
        );
        assert_eq!(exit(&out), Some(75), "{}", stderr(&out));
        assert_eq!(result(&out)["push"]["status"], "unknown");
        let record = repo.read();
        assert_eq!(
            record["push_attempt"]["state"], "attempted",
            "the attempt stays for the next call"
        );
        assert_eq!(
            record["fixed_items"][0]["commit"],
            &repo.head()[..7],
            "the rewrite's map is reconciled"
        );
        let id = &record["push_attempt"]["id"];
        let base = repo.remote("main");
        git(
            &repo.main,
            &["push", "origin", &format!("{base}:refs/heads/ken-1")],
        );
        let fresh = repo.push("branch");
        assert_eq!(exit(&fresh), Some(75));
        assert_eq!(result(&fresh)["attempt"]["cause"], "retry-required");
        assert_eq!(result(&fresh)["attempt"]["id"], *id);
        let ambiguous = repo.retry(id, &[]);
        assert_eq!(exit(&ambiguous), Some(75));
        assert_eq!(result(&ambiguous)["attempt"]["cause"], "remote-moved");
        assert_eq!(repo.read()["push_attempt"], record["push_attempt"]);
        git(&repo.main, &["push", "origin", ":refs/heads/ken-1"]);
        let absent = result(&repo.retry(id, &[]));
        assert_eq!(absent["attempt"]["cause"], "remote-ref-absent");
        assert_eq!(absent["attempt"]["id"], *id);
    }

    #[test]
    fn retry_settles_the_recorded_send_after_the_checkout_rebases_again() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let lease = repo.head();
        assert_eq!(exit(&repo.push("branch")), Some(0));
        repo.advance("moved");
        let origin = repo.root.join("origin.git");
        let alternate = repo.root.join("alternate.git");
        let fetch = repo.root.join("fetch.git");
        git(&repo.root, &["init", "--bare", alternate.to_str().unwrap()]);
        let base = repo.advance("moved-again");
        git(
            &repo.root,
            &[
                "clone",
                "--bare",
                repo.main.to_str().unwrap(),
                fetch.to_str().unwrap(),
            ],
        );
        git(
            &repo.wt,
            &["remote", "set-url", "origin", fetch.to_str().unwrap()],
        );
        git(
            &repo.wt,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                "item-fixture:origin",
            ],
        );
        git(
            &repo.wt,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                "item-fixture:origin",
            ],
        );
        git(
            &repo.wt,
            &[
                "config",
                &format!("url.{}.insteadOf", alternate.display()),
                origin.to_str().unwrap(),
            ],
        );
        let origin_tip = || git(&origin, &["rev-parse", "refs/heads/ken-1"]);
        let request = json!({"op": "record-push", "mode": "branch", "worktree": repo.wt});
        let path = repo.planted_git("land-and-kill");
        let lost = result(&repo.op_env("KEN-1", &request, &[("PATH", &path)]));
        assert_eq!(lost["push"]["status"], "unknown");
        let sent = repo.head();
        assert_ne!(sent, lease);
        assert_eq!(origin_tip(), sent);
        let next = commit(&repo.main, "next-base", "next\n", "advance the base");
        assert_ne!(base, next);
        git(&repo.wt, &["rebase", &next]);
        assert_ne!(repo.head(), sent);
        let other = repo.root.join("other.git");
        git(&repo.root, &["init", "--bare", other.to_str().unwrap()]);
        git(
            &repo.wt,
            &["remote", "set-url", "origin", other.to_str().unwrap()],
        );
        git(
            &repo.wt,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                other.to_str().unwrap(),
            ],
        );
        repo.lift("land-and-kill");
        let fail = repo.planted_git("fail");
        let record = repo.read();
        let attempt = &record["push_attempt"];
        let id = &attempt["id"];
        let retry = result(&repo.retry_in_lane(id, &[("PATH", &fail)]));
        assert_eq!(retry["attempt"]["outcome"], "confirmed");
        assert_eq!(retry["attempt"]["id"], *id);
        assert_eq!(retry["attempt"]["commit"], sent);
        assert_eq!(retry["attempt"]["ref"], "refs/heads/ken-1");
        assert_eq!(retry["attempt"]["repositories"], json!([origin]));
        assert!(retry.get("push").is_none());
        assert_eq!(attempt["send"]["lease"], lease);
        assert_eq!(attempt["send"]["head"], sent);
        assert_eq!(origin_tip(), sent);
        assert_eq!(
            fs::read_to_string(repo.root.join("push.calls")).unwrap(),
            "push\n",
            "explicit retry never sends",
        );
        repo.lift("fail");
        let head = repo.head();
        let fresh = result(&repo.op(json!({
            "op": "record-push", "mode": "branch", "worktree": repo.wt,
            "args": ["--no-rebase"],
        })));
        assert_eq!(fresh["attempt"]["outcome"], "confirmed");
        assert_ne!(fresh["attempt"]["id"], *id);
        assert_eq!(fresh["attempt"]["commit"], head);
        assert_eq!(fresh["attempt"]["repositories"], json!([other]));
        assert_eq!(git(&other, &["rev-parse", "refs/heads/ken-1"]), head);
        let earlier = result(&repo.retry_in_lane(id, &[]));
        assert_eq!(earlier["attempt"]["commit"], sent);
        assert_eq!(earlier["attempt"]["outcome"], "confirmed");
        assert_eq!(repo.read()["push_attempt"]["id"], fresh["attempt"]["id"]);
    }

    #[test]
    fn a_numeric_transport_failure_with_no_remote_read_stays_attempted() {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        repo.record(json!({}));
        let path = repo.planted_git("land-and-fail");
        let request = json!({"op": "record-push", "mode": "branch", "worktree": repo.wt});
        let lost = repo.op_env("KEN-1", &request, &[("PATH", &path)]);
        assert_eq!(exit(&lost), Some(75));
        assert_eq!(result(&lost)["push"]["status"], "unknown");
        assert_eq!(repo.read()["push_attempt"]["state"], "attempted");
        assert_eq!(repo.remote("ken-1"), repo.head());
        let sent = repo.head();
        let id = result(&lost)["attempt"]["id"].clone();
        repo.lift("land-and-fail");
        let origin = repo.root.join("origin.git");
        let confirm = || {
            let out = repo.retry(&id, &[]);
            assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
            assert_eq!(result(&out)["attempt"]["outcome"], "confirmed");
        };
        confirm();
        let attempt = repo.read()["push_attempt"].clone();
        assert_eq!(attempt["clean_worktree"], true);
        assert_eq!(attempt["hold_base"], repo.remote("main"));
        git(&origin, &["update-ref", "refs/heads/competing", &sent]);
        let other = repo.remote("main");
        git(&origin, &["update-ref", "refs/heads/ken-1", &other]);
        let moved = repo.retry(&id, &[]);
        assert_eq!(exit(&moved), Some(75));
        let gone = result(&moved);
        assert_eq!(gone["attempt"]["outcome"], "unresolved");
        assert_eq!(gone["attempt"]["cause"], "remote-moved");
        assert_eq!(gone["attempt"]["id"], id);
        assert_eq!(gone["attempt"]["commit"], sent);
        git(&origin, &["update-ref", "-d", "refs/heads/ken-1"]);
        let deleted = repo.retry(&id, &[]);
        assert_eq!(exit(&deleted), Some(75));
        let deleted = result(&deleted);
        assert_eq!(deleted["attempt"]["outcome"], "unresolved");
        assert_eq!(deleted["attempt"]["cause"], "remote-ref-absent");
        assert_eq!(deleted["attempt"]["id"], id);
        assert_eq!(deleted["attempt"]["commit"], sent);
        let unreadable = repo.planted_git("read-fail");
        let reply = result(&repo.retry(&id, &[("PATH", &unreadable)]));
        assert_eq!(reply["attempt"]["outcome"], "unresolved");
        assert_eq!(reply["attempt"]["cause"], "remote-unreadable");
        assert_eq!(reply["attempt"]["overseer"]["role"], "item-overseer");
        assert_eq!(reply["attempt"]["id"], id);
        assert_eq!(reply["attempt"]["commit"], sent);
        git(&origin, &["update-ref", "refs/heads/ken-1", &sent]);
        confirm();
    }

    #[test]
    fn a_plain_push_records_the_previous_tip_independent_of_a_lease() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let before = repo.head();
        assert_eq!(exit(&repo.push("branch")), Some(0));
        let head = commit(&repo.wt, "next", "next\n", "next");
        let request = json!({"op":"record-push","mode":"checkpoint","worktree":repo.wt,"args":["--no-rebase"]});
        let path = repo.planted_git("kill");
        let lost = repo.op_env("KEN-1", &request, &[("PATH", &path)]);
        assert_eq!(exit(&lost), Some(75), "{}", stderr(&lost));
        let attempt = repo.read()["push_attempt"].clone();
        assert_eq!(attempt["send"]["lease"], Value::Null);
        assert_eq!(attempt["send"]["observations"], json!([before]));
        repo.lift("kill");
        let id = &attempt["id"];
        let retry = repo.retry(id, &[]);
        assert_eq!(exit(&retry), Some(75), "{}", stderr(&retry));
        let reply = result(&retry);
        assert_eq!(reply["attempt"]["outcome"], "unresolved");
        assert_eq!(reply["attempt"]["cause"], "remote-moved");
        assert_eq!(reply["attempt"]["commit"], head);
        assert_eq!(repo.remote("ken-1"), before);
        let origin = repo.root.join("origin.git");
        git(&repo.wt, &["push", "origin", "HEAD:refs/heads/ken-1"]);
        assert_eq!(
            result(&repo.retry(id, &[]))["attempt"]["outcome"],
            "confirmed"
        );
        git(&origin, &["update-ref", "refs/heads/ken-1", &before]);
        let reverted = result(&repo.retry(id, &[]));
        assert_eq!(reverted["attempt"]["outcome"], "unresolved");
        assert_eq!(reverted["attempt"]["cause"], "remote-moved");
    }

    #[test]
    fn a_silent_native_hook_refusal_allows_a_corrected_fresh_send() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let hook = repo.main.join(".git/hooks/pre-push");
        write_executable(&hook, "#!/bin/sh\nexit 1\n");
        let rejected = repo.push("branch");
        assert_eq!(exit(&rejected), Some(1), "{}", stderr(&rejected));
        let rejected = result(&rejected);
        assert_eq!(rejected["attempt"]["outcome"], "not-landed");
        assert!(
            rejected["push"]["stderr"]
                .as_str()
                .unwrap()
                .contains("worktree-push-hook-rejected:")
        );
        assert_eq!(repo.remote("ken-1"), "");
        fs::remove_file(hook).unwrap();
        let fresh = result(&repo.push("branch"));
        assert_eq!(fresh["attempt"]["outcome"], "confirmed");
        assert_ne!(fresh["attempt"]["id"], rejected["attempt"]["id"]);
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    #[test]
    fn preserving_a_branch_accepts_equivalent_local_origin_spellings() {
        for (origin_name, owner_is_url) in [
            ("origin space+%.git", false),
            ("origin space+%.git\n", true),
        ] {
            let repo = Repo::new("KEN-1", "");
            repo.link_agents();
            repo.record(json!({}));
            let origin = repo.root.join(origin_name);
            fs::rename(repo.root.join("origin.git"), &origin).unwrap();
            let pathname = origin.to_str().unwrap();
            let encoded = pathname
                .replace('%', "%25")
                .replace(' ', "%20")
                .replace('\n', "%0A");
            let file_url = format!("file://{encoded}");
            let localhost_url = format!("file://localhost{encoded}");
            let (owner_url, item_url) = if owner_is_url {
                (file_url.as_str(), localhost_url.as_str())
            } else {
                (pathname, file_url.as_str())
            };
            git(&repo.main, &["config", "extensions.worktreeConfig", "true"]);
            git(&repo.main, &["remote", "set-url", "origin", owner_url]);
            git(
                &repo.wt,
                &["config", "--worktree", "remote.origin.pushurl", item_url],
            );

            let head = repo.head();
            let published = repo.op(json!({
                "op": "record-push", "mode": "branch", "worktree": repo.wt, "preserve": true,
            }));
            assert_eq!(
                exit(&published),
                Some(0),
                "{owner_url} and {item_url}: {published:?}"
            );
            let receipt = result(&published);
            assert_eq!(receipt["head"], head);
            assert_eq!(receipt["attempt"]["repositories"], json!([owner_url]));
            assert_eq!(git(&origin, &["rev-parse", "refs/heads/ken-1"]), head);

            let checked = result(&repo.retry(&receipt["attempt"]["id"], &[]));
            assert_eq!(checked["attempt"]["outcome"], "confirmed", "{checked}");
            assert_eq!(checked["attempt"]["commit"], head);
        }
    }

    #[test]
    fn preserving_a_branch_keeps_git_home_relative_origin_resolution() {
        let mut repo = Repo::new("KEN-1", "");
        repo.link_agents();
        repo.record(json!({}));
        for (key, path) in [
            ("HOME", repo.root.clone()),
            ("XDG_CONFIG_HOME", repo.root.join("xdg-config")),
            ("XDG_DATA_HOME", repo.root.join("xdg-data")),
            ("XDG_STATE_HOME", repo.root.join("xdg-state")),
            ("XDG_CACHE_HOME", repo.root.join("xdg-cache")),
        ] {
            repo.env
                .push((key.into(), path.into_os_string().into_string().unwrap()));
        }
        let origin = repo.root.join("origin.git");
        git(&repo.main, &["remote", "set-url", "origin", "~/origin.git"]);
        let head = repo.head();
        let published = repo.op(json!({
            "op": "record-push", "mode": "branch", "worktree": repo.wt, "preserve": true,
        }));
        assert_eq!(exit(&published), Some(0), "{:?}", published);
        let receipt = result(&published);
        assert_eq!(receipt["head"], head);
        assert_eq!(receipt["attempt"]["repositories"], json!([origin]));
        assert_eq!(git(&origin, &["rev-parse", "refs/heads/ken-1"]), head);

        let checked = result(&repo.retry(&receipt["attempt"]["id"], &[]));
        assert_eq!(checked["attempt"]["outcome"], "confirmed", "{checked}");
        assert_eq!(checked["attempt"]["commit"], head);
    }

    #[test]
    fn preserving_a_branch_returns_its_exact_origin_head_without_tracking() {
        let repo = Repo::new("KEN-1", "");
        repo.link_agents();
        repo.record(json!({}));
        repo.advance("moved");
        let head = repo.head();
        let other = repo.root.join("alternate.git");
        git(&repo.root, &["init", "--bare", other.to_str().unwrap()]);
        git(
            &repo.wt,
            &["remote", "add", "alternate", other.to_str().unwrap()],
        );
        let out = repo.op_env(
            &repo.item,
            &json!({"op":"record-push","mode":"branch","worktree":repo.wt,"preserve":true}),
            &[("BOT_REMOTE_NAME", "alternate")],
        );
        assert_eq!(exit(&out), Some(0), "{}", stderr(&out));
        let reply = result(&out);
        assert_eq!(reply["head"], head);
        assert_eq!(reply["attempt"]["commit"], head);
        assert_eq!(repo.head(), head);
        assert_eq!(repo.remote("ken-1"), head);
        assert_eq!(repo.read()["push_attempt"]["head"], head);
        let tracking = program("git")
            .current_dir(&repo.wt)
            .args(["config", "branch.ken-1.remote"])
            .output()
            .unwrap();
        assert_eq!(tracking.status.code(), Some(1));
        assert_eq!(git(&other, &["for-each-ref", "--format=%(refname)"]), "");

        let diverged = repo.remote("main");
        let origin = repo.root.join("origin.git");
        git(&origin, &["update-ref", "refs/heads/ken-1", &diverged]);
        let preserve = || {
            repo.op(json!({
                "op":"record-push","mode":"branch","worktree":repo.wt,"preserve":true,
            }))
        };
        let rejected = preserve();
        assert_eq!(exit(&rejected), Some(1));
        let rejected = result(&rejected);
        assert_eq!(rejected["attempt"]["outcome"], "not-landed");
        assert!(
            rejected["push"]["stderr"]
                .as_str()
                .unwrap()
                .contains("worktree-push-ref-rejected:")
        );
        assert_eq!(repo.remote("ken-1"), diverged);
        git(&repo.wt, &["merge", "--no-edit", &diverged]);
        let corrected = result(&preserve());
        assert_eq!(corrected["head"], repo.head());
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    #[test]
    fn a_lane_can_send_and_recover_while_the_common_package_is_older() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let common = repo.main.join(".agents/skills/worktree/scripts/worktree");
        fs::create_dir_all(common.parent().unwrap()).unwrap();
        write_executable(
            &common,
            "#!/bin/sh\nprintf 'worktree-command-unknown: %s\\n' \"$1\" >&2\nexit 1\n",
        );
        let install = repo.wt.join(".agents/skills");
        fs::create_dir_all(&install).unwrap();
        std::os::unix::fs::symlink(skills().join("worktree"), install.join("worktree")).unwrap();
        let request = repo.root.join("request.json");
        fs::write(
            &request,
            json!({"op":"record-push","mode":"branch","worktree":repo.wt}).to_string(),
        )
        .unwrap();
        let invoke = |cwd: &Path, path: &str, confined: bool| {
            isolated()
                .args(["--state-dir", repo.state.to_str().unwrap()])
                .args([
                    "op",
                    "--item",
                    "KEN-1",
                    "--request",
                    request.to_str().unwrap(),
                ])
                .env("PATH", path)
                .env("KENDEX_LANE_ORIGIN", &repo.wt)
                .env(
                    agent_runtime::confine::CONFINED_VAR,
                    if confined { "1" } else { "0" },
                )
                .current_dir(cwd)
                .output()
                .unwrap()
        };
        let lost = invoke(&repo.wt, &repo.planted_git("land-and-fail"), true);
        assert_eq!(exit(&lost), Some(75), "{}", stderr(&lost));
        assert_eq!(repo.remote("ken-1"), repo.head());
        let attempt = repo.read()["push_attempt"].clone();

        let fail = repo.planted_git("fail");
        fs::write(
            &request,
            json!({
                "op":"record-push","mode":"retry","worktree":repo.wt,"attempt_id":attempt["id"],
            })
            .to_string(),
        )
        .unwrap();
        let outside = result(&invoke(&repo.wt, &fail, false));
        assert_eq!(outside["attempt"]["cause"], "recovery-cli-incompatible");
        assert_eq!(outside["attempt"]["id"], attempt["id"]);
        assert_eq!(repo.read()["push_attempt"], attempt);
        let retry = invoke(&repo.wt, &fail, true);
        assert_eq!(exit(&retry), Some(0), "{}", stderr(&retry));
        assert_eq!(result(&retry)["attempt"]["outcome"], "confirmed");
    }

    #[test]
    fn a_trusted_retry_holds_a_mismatched_destination_before_transport() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let id = result(&repo.push("branch"))["attempt"]["id"].clone();
        let original = repo.read()["push_attempt"].clone();
        let bin = repo.root.join("retry-bin");
        fs::create_dir(&bin).unwrap();
        let real = program("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = std::str::from_utf8(&real.stdout).unwrap().trim();
        let calls = repo.root.join("retry-contacts");
        write_executable(
            &bin.join("git"),
            format!(
                "#!/bin/sh\nfor arg in \"$@\"; do if [ \"$arg\" = --refs ]; then echo read >> '{}'; fi; done\nexec '{}' \"$@\"\n",
                calls.display(),
                real,
            ),
        );
        let path = tool_path(&[&bin, &repo.root.join("bin")]);
        let env = &[("PATH", path.as_str())];
        let mut changed = original.clone();
        changed["send"]["repositories"] = json!([repo.root.join("other.git")]);
        repo.record(json!({"push_attempt": changed}));
        let outside = repo.retry(&id, env);
        assert_eq!(exit(&outside), Some(75));
        assert_eq!(
            result(&outside)["attempt"]["cause"],
            "branch-destination-mismatch"
        );
        let mut changed = original.clone();
        changed["send"]["ref"] = json!("refs/heads/other");
        repo.record(json!({"push_attempt": changed}));
        let outside = repo.retry(&id, env);
        assert_eq!(exit(&outside), Some(75));
        assert_eq!(result(&outside)["attempt"]["cause"], "branch-ref-mismatch");
        assert!(!calls.exists());
        repo.record(json!({"push_attempt": original}));
        assert_eq!(
            result(&repo.retry(&id, env))["attempt"]["outcome"],
            "confirmed"
        );
        assert_eq!(fs::read_to_string(calls).unwrap(), "read\n");
    }

    #[test]
    fn a_shipped_legacy_attempt_has_an_explicit_resolution() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({
            "push_attempt":{"state":"attempted","mode":"branch","head":repo.head(),"at":100}
        }));
        let first = result(&repo.push("branch"));
        assert_eq!(first["attempt"]["cause"], "legacy-attempt");
        let id = &first["attempt"]["id"];
        assert!(id.is_string());
        let retry = result(&repo.retry(id, &[]));
        assert_eq!(retry["attempt"]["id"], *id);
        assert_eq!(retry["attempt"]["cause"], "legacy-attempt");
        assert_eq!(retry["attempt"]["overseer"]["item"], repo.item);
        assert_eq!(retry["attempt"]["commit"], repo.head());
        let resolved = isolated()
            .args([
                "--state-dir",
                repo.state.to_str().unwrap(),
                "state",
                "set",
                "--item",
                "KEN-1",
                "/push_attempt",
                "null",
            ])
            .current_dir(&repo.main)
            .output()
            .unwrap();
        assert!(resolved.status.success(), "{}", stderr(&resolved));
        assert_eq!(exit(&repo.push("branch")), Some(0));
    }

    #[test]
    fn an_interrupted_preparation_without_a_send_can_retry() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        let request = json!({"op":"record-push","mode":"branch","worktree":repo.wt});
        let path = repo.planted_git("kill-preparing");
        let lost = repo.op_env("KEN-1", &request, &[("PATH", &path)]);
        assert_eq!(exit(&lost), Some(75), "{}", stderr(&lost));
        let attempt = repo.read()["push_attempt"].clone();
        let file = repo
            .record_path("KEN-1")
            .with_file_name(attempt["receipt"].as_str().unwrap());
        let provisional: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(provisional["phase"], "preparing");
        assert_eq!(repo.remote("ken-1"), "");
        repo.lift("kill-preparing");
        let retry = repo.retry(&attempt["id"], &[]);
        assert_eq!(exit(&retry), Some(1), "{}", stderr(&retry));
        assert_eq!(result(&retry)["attempt"]["outcome"], "not-landed");
        assert_eq!(repo.remote("ken-1"), "");
        let fresh = result(&repo.op(request));
        assert_eq!(fresh["attempt"]["outcome"], "confirmed");
        assert_ne!(fresh["attempt"]["id"], attempt["id"]);
        assert_eq!(repo.remote("ken-1"), repo.head());
    }

    #[test]
    fn a_rejection_after_one_destination_accepts_keeps_the_attempt() {
        let repo = Repo::new("KEN-1", "");
        repo.record(json!({}));
        assert_eq!(exit(&repo.push("branch")), Some(0));
        let origin = repo.root.join("origin.git");
        let second = repo.root.join("second.git");
        let base = repo.remote("main");
        git(&repo.root, &["init", "--bare", second.to_str().unwrap()]);
        git(
            &repo.main,
            &[
                "push",
                second.to_str().unwrap(),
                &format!("{base}:refs/heads/ken-1"),
            ],
        );
        for url in [&origin, &second] {
            git(
                &repo.main,
                &[
                    "remote",
                    "set-url",
                    "--add",
                    "--push",
                    "origin",
                    url.to_str().unwrap(),
                ],
            );
        }
        let head = commit(&repo.wt, "next", "next\n", "next");
        let rejected = repo.push("branch");
        assert_eq!(exit(&rejected), Some(75), "{}", stderr(&rejected));
        assert!(
            result(&rejected)["push"]["stderr"]
                .as_str()
                .unwrap()
                .contains("worktree-push-rejected")
        );
        assert_eq!(repo.remote("ken-1"), head);
        assert_eq!(git(&second, &["rev-parse", "refs/heads/ken-1"]), base);
        let attempt = repo.read()["push_attempt"].clone();
        assert_eq!(attempt["state"], "attempted");
        let id = &attempt["id"];
        let held = result(&repo.retry(id, &[]));
        assert_eq!(held["attempt"]["cause"], "partial-publication");
        assert_eq!(repo.read()["push_attempt"], attempt);
        git(
            &repo.main,
            &[
                "push",
                "--force",
                second.to_str().unwrap(),
                &format!("{head}:refs/heads/ken-1"),
            ],
        );
        assert_eq!(
            result(&repo.retry(id, &[]))["attempt"]["outcome"],
            "confirmed"
        );
        git(&second, &["update-ref", "-d", "refs/heads/ken-1"]);
        let partial = result(&repo.retry(id, &[]));
        assert_eq!(partial["attempt"]["outcome"], "unresolved");
        assert_eq!(partial["attempt"]["cause"], "partial-publication");
    }
}

mod prune {
    use super::*;

    /// A checkout with a linked worktree on `branch` holding one Cargo
    /// profile, leased to `owner` as start-worktree claims it, and a `df`
    /// answering the row's use for a path ending in `/target`, the outside
    /// use for one ending in `/cargo-out`, 10 for any other, in `df -P`'s
    /// form.
    struct Lane {
        _dir: tempfile::TempDir,
        root: PathBuf,
        main: PathBuf,
        wt: PathBuf,
        state: PathBuf,
        key: String,
    }

    fn fill(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    impl Lane {
        fn new(key: &str, branch: &str, owner: Option<&str>) -> Lane {
            let dir = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(dir.path()).unwrap();
            let main = root.join("main");
            let wt = root.join("trees/topic");
            fs::create_dir_all(&main).unwrap();
            git(&main, &["init", "-q", "-b", "main"]);
            for (k, v) in [
                ("gc.auto", "0"),
                ("maintenance.auto", "false"),
                ("commit.gpgsign", "false"),
            ] {
                git(&main, &["config", k, v]);
            }
            fs::write(main.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
            fs::write(main.join(".gitignore"), "/target\n").unwrap();
            git(&main, &["add", "-A"]);
            git(&main, &["commit", "-qm", "base"]);
            support::github_skill_under(&main);
            git(
                &main,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    branch,
                    wt.to_str().unwrap(),
                    "main",
                ],
            );
            fill(&wt.join("target/debug/.cargo-lock"), 0);
            fill(&wt.join("target/debug/deps/unit-0.rlib"), 65536);
            fs::write(
                wt.join("target/CACHEDIR.TAG"),
                b"Signature: 8a477f597d28d172789f06886806bc55\n",
            )
            .unwrap();
            if let Some(owner) = owner {
                let out = program(skills().join("worktree/scripts/worktree-session-guard"))
                    .args(["claim", wt.to_str().unwrap(), "--owner", owner])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "claim: {}", stderr(&out));
            }
            let bin = root.join("bin");
            fs::create_dir_all(&bin).unwrap();
            write_executable(
                &bin.join("df"),
                "#!/bin/sh\n[ -z \"$DF_FAIL\" ] || exit 1\nused=10\nfor a in \"$@\"; do last=$a; done\ncase \"$last\" in */target) used=$DF_TARGET_USED ;; */cargo-out) used=$DF_OUTSIDE_USED ;; esac\n[ -z \"$DF_JUNK\" ] || used=unknown\nprintf 'Filesystem 1024-blocks Used Available Capacity Mounted on\\n/dev/fake 1000 1 1 %s%% /\\n' \"$used\"\n",
            );
            let state = root.join("state");
            fs::create_dir_all(&state).unwrap();
            Lane {
                _dir: dir,
                root,
                main,
                wt,
                state,
                key: key.to_owned(),
            }
        }

        fn record(&self, doc: Value) {
            fs::write(
                support::item_record(&self.state, &self.key),
                doc.to_string(),
            )
            .unwrap();
        }

        fn lane_record(&self, round: &str) {
            self.record(json!({"worktree": self.wt, "branch": "ken-1", "dev_round_id": round}));
        }

        fn read(&self) -> Value {
            serde_json::from_str(
                &fs::read_to_string(support::item_record(&self.state, &self.key)).unwrap(),
            )
            .unwrap()
        }

        fn prune(&self, field: &str, used: &str, env: &[(&str, &str)]) -> Output {
            let file = self.root.join("request.json");
            fs::write(
                &file,
                json!({"op": "prune-round", "field": field}).to_string(),
            )
            .unwrap();
            let mut command = isolated();
            command
                .args(["--state-dir", self.state.to_str().unwrap()])
                .args([
                    "op",
                    "--item",
                    &self.key,
                    "--request",
                    file.to_str().unwrap(),
                ])
                .env("WORKTREE_CLI", worktree_cli())
                .env("PATH", tool_path(&[&self.root.join("bin")]))
                .env("DF_TARGET_USED", used)
                .env("ORCH_ROUND_PRUNE_DISK_PCT", "75")
                .current_dir(&self.main);
            for (k, v) in env {
                command.env(k, v);
            }
            command.output().unwrap()
        }

        fn artifacts(&self) -> Vec<String> {
            let mut found = Vec::new();
            let base = self.wt.join("target/debug");
            let mut stack = vec![base.clone()];
            while let Some(dir) = stack.pop() {
                for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        found.push(path.strip_prefix(&base).unwrap().display().to_string());
                    }
                }
            }
            found.sort();
            found
        }
    }

    const KEPT: [&str; 2] = [".cargo-lock", "deps/unit-0.rlib"];

    /// The reply's action, use and bytes, and what the record holds.
    fn answer(lane: &Lane, out: &Output, round: &str) -> (String, u64, bool) {
        let reply = support::reply(out);
        assert!(reply["ok"].as_bool().unwrap(), "refused: {}", stderr(out));
        let r = &reply["result"];
        let recorded = &lane.read()["round_prunes"][round];
        assert_eq!(
            recorded["action"], r["action"],
            "the record says what the reply says"
        );
        assert_eq!(recorded["bytes"], r["bytes"]);
        (
            r["action"].as_str().unwrap().to_owned(),
            r["used_pct"].as_u64().unwrap(),
            r["bytes"].as_u64().unwrap() > 0,
        )
    }

    #[test]
    fn a_record_with_no_round_refuses_naming_the_field() {
        let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
        let out = lane.prune("dev", "80", &[]);
        assert_eq!(
            refusal(&out),
            "orch-runtime: state-missing field=dev_round_id"
        );
        lane.record(json!({"worktree": lane.wt, "branch": "ken-1"}));
        let out = lane.prune("dev", "80", &[]);
        assert_eq!(
            refusal(&out),
            "orch-runtime: state-missing field=dev_round_id"
        );
        assert_eq!(lane.artifacts(), KEPT, "nothing is pruned");
    }

    #[test]
    fn the_prune_resolves_its_lane_worktree_or_records_none() {
        let lane = Lane::new("pr-5", "ken-1", Some("KEN-1"));
        lane.record(json!({"branch": "ken-1", "dev_round_id": "1-1"}));
        let out = lane.prune("dev", "80", &[]);
        assert_eq!(
            answer(&lane, &out, "1-1").0,
            "pruned",
            "a branch alone names the worktree holding it"
        );
        for (doc, why) in [
            (
                json!({"branch": "gone-branch", "dev_round_id": "2-2"}),
                "a branch no worktree holds",
            ),
            (
                json!({"worktree": lane.main, "branch": "main", "dev_round_id": "3-3"}),
                "the main checkout",
            ),
        ] {
            lane.record(doc.clone());
            let out = lane.prune("dev", "80", &[]);
            let round = doc["dev_round_id"].as_str().unwrap();
            assert_eq!(
                answer(&lane, &out, round),
                ("no-worktree".to_owned(), 0, false),
                "{why}"
            );
            assert_eq!(exit(&out), Some(0), "{why}: the round goes ahead");
        }
        fs::remove_dir_all(&lane.wt).unwrap();
        lane.record(json!({"branch": "ken-1", "dev_round_id": "4-4"}));
        let out = lane.prune("dev", "80", &[]);
        assert_eq!(
            answer(&lane, &out, "4-4").0,
            "no-worktree",
            "a registered tree whose directory is gone"
        );
        let bin = lane.root.join("bin-list");
        fs::create_dir_all(&bin).unwrap();
        let real = String::from_utf8_lossy(
            &program("sh")
                .args(["-c", "command -v git"])
                .output()
                .unwrap()
                .stdout,
        )
        .trim()
        .to_owned();
        write_executable(
            &bin.join("git"),
            format!(
                "#!/bin/sh\ncase \"$*\" in *'worktree list'*) echo 'fatal: planted' >&2; exit 128 ;; esac\nexec '{real}' \"$@\"\n"
            ),
        );
        let path = tool_path(&[&bin, &lane.root.join("bin")]);
        let out = lane.prune("dev", "80", &[("PATH", &path)]);
        assert!(
            refusal(&out).starts_with("orch-runtime: worktree-list branch=ken-1"),
            "{}",
            stderr(&out)
        );
        assert!(
            lane.read()["round_prunes"].get("4-4").is_some()
                && lane.read()["round_prunes"].get("5-5").is_none()
        );
    }

    #[test]
    fn a_mark_outside_one_to_a_hundred_refuses_before_any_prune() {
        for bad in ["0", "101", "abc"] {
            let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
            lane.lane_record("1-1");
            let out = lane.prune("dev", "80", &[("ORCH_ROUND_PRUNE_DISK_PCT", bad)]);
            assert_eq!(
                refusal(&out),
                format!("orch-runtime: setting-invalid key=ORCH_ROUND_PRUNE_DISK_PCT value={bad}")
            );
            assert_eq!(lane.artifacts(), KEPT, "{bad}");
            assert!(lane.read().get("round_prunes").is_none(), "{bad}");
        }
    }

    #[test]
    fn the_prune_runs_under_the_owner_its_branch_names() {
        for (key, branch, owner, setup) in [
            ("pr-5", "ken-1", "KEN-1", ""),
            ("pr-5", "ISSUE-1", "issue-1", ""),
            ("KEN-1", "topic", "KEN-1", ""),
            ("local-1-1-1", "ken-1", "KEN-1", "merge"),
            ("local-1-1-1", "ken-1", "KEN-1", "apply"),
        ] {
            let lane = Lane::new(key, branch, Some(owner));
            if !setup.is_empty() {
                commit(&lane.main, "f", "main\n", "main");
                commit(&lane.wt, "f", "topic\n", "topic");
                let out = program("git")
                    .arg("-C")
                    .arg(&lane.wt)
                    .args(["rebase", &format!("--{setup}"), "main"])
                    .output()
                    .unwrap();
                assert!(!out.status.success(), "the rebase pauses on its conflict");
            }
            lane.record(json!({"worktree": lane.wt, "branch": branch, "dev_round_id": "1-1"}));
            let out = lane.prune("dev", "80", &[]);
            assert_eq!(
                answer(&lane, &out, "1-1").0,
                "pruned",
                "{key} on {branch} {setup}: {}",
                stderr(&out)
            );
            assert_eq!(lane.artifacts(), [".cargo-lock"], "{key} {setup}");
        }
    }

    #[test]
    fn the_prune_reads_the_volume_of_the_target_the_build_uses() {
        for (target, used, outside, action) in [
            ("target", "80", "", "pruned"),
            ("ABS", "80", "", "pruned"),
            ("OUT", "10", "80", "target-elsewhere"),
            ("OUT", "80", "74", "below-mark"),
        ] {
            let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
            lane.lane_record("1-1");
            let outside_dir = lane.root.join("outside/cargo-out");
            fill(&outside_dir.join("debug/deps/unit-9.rlib"), 4096);
            let value = match target {
                "ABS" => lane.wt.join("target").display().to_string(),
                "OUT" => outside_dir.display().to_string(),
                t => t.to_owned(),
            };
            let out = lane.prune(
                "dev",
                used,
                &[("CARGO_TARGET_DIR", &value), ("DF_OUTSIDE_USED", outside)],
            );
            let (got, _, _) = answer(&lane, &out, "1-1");
            assert_eq!(got, action, "{target}");
            if action == "target-elsewhere" {
                assert_eq!(
                    exit(&out),
                    Some(1),
                    "past the mark a target outside the worktree fails closed"
                );
                assert_eq!(lane.artifacts(), KEPT);
                assert!(fs::metadata(outside_dir.join("debug/deps/unit-9.rlib")).is_ok());
            }
        }
    }

    #[test]
    fn a_disk_read_that_fails_refuses_with_nothing_recorded() {
        for knob in ["DF_FAIL", "DF_JUNK"] {
            let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
            lane.lane_record("1-1");
            let out = lane.prune("dev", "80", &[(knob, "1")]);
            assert_eq!(
                refusal(&out),
                format!(
                    "orch-runtime: disk probe={}",
                    lane.wt.join("target").display()
                )
            );
            assert!(lane.read().get("round_prunes").is_none(), "{knob}");
            assert_eq!(lane.artifacts(), KEPT);
        }
    }

    #[test]
    fn past_the_mark_the_lanes_own_target_is_pruned_and_below_it_nothing() {
        for (used, action) in [("80", "pruned"), ("75", "pruned"), ("74", "below-mark")] {
            let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
            fill(&lane.wt.join("pkg/node_modules/left-pad/index.js"), 4096);
            lane.lane_record("1-1");
            let out = lane.prune("dev", used, &[]);
            let (got, pct, bytes) = answer(&lane, &out, "1-1");
            assert_eq!(
                (got.as_str(), pct.to_string(), bytes),
                (action, used.to_owned(), action == "pruned")
            );
            let left = if action == "pruned" {
                vec![".cargo-lock"]
            } else {
                KEPT.to_vec()
            };
            assert_eq!(lane.artifacts(), left, "{used}");
            assert!(
                fs::metadata(lane.wt.join("pkg/node_modules/left-pad/index.js")).is_ok(),
                "node_modules survives"
            );
            assert_eq!(exit(&out), Some(0));
        }
        let foreign = Lane::new("KEN-1", "ken-1", Some("KEN-9"));
        foreign.lane_record("1-1");
        let out = foreign.prune("dev", "80", &[]);
        assert_eq!(
            answer(&foreign, &out, "1-1"),
            ("failed".to_owned(), 80, false),
            "another session's lease"
        );
        assert_eq!(exit(&out), Some(1));
        assert_eq!(foreign.artifacts(), KEPT);
        let summary = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
        summary.lane_record("1-1");
        let cli = summary.root.join("summary-then-fail");
        write_executable(
            &cli,
            "#!/bin/sh\nprintf 'worktree-output-prune-summary: worktree=x mode=apply units=1 bytes=4096 uninspected-processes=0\\n'\nexit 1\n",
        );
        let out = summary.prune("dev", "80", &[("WORKTREE_CLI", cli.to_str().unwrap())]);
        assert_eq!(
            answer(&summary, &out, "1-1"),
            ("failed".to_owned(), 80, true),
            "a summary then a failure is failed"
        );
        assert_eq!(exit(&out), Some(1));
    }

    /// The runtime itself dies during the cleanup: a stand-in for the
    /// worktree skill that ends the process that started it, the one way a
    /// row loses the answer across the runtime's own death.
    #[test]
    fn a_prune_whose_answer_is_lost_reads_unknown_on_the_next_call() {
        let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
        lane.lane_record("1-1");
        let cli = lane.root.join("ends-its-caller");
        write_executable(&cli, "#!/bin/sh\nkill -KILL $PPID\nsleep 1\n");
        let out = lane.prune("dev", "80", &[("WORKTREE_CLI", cli.to_str().unwrap())]);
        assert_eq!(
            out.status.code(),
            None,
            "the runtime died with the cleanup's answer unread"
        );
        assert_eq!(
            lane.read()["round_prunes"]["1-1"]["action"],
            "pruning",
            "the record written before the cleanup stands"
        );
        let out = lane.prune("dev", "80", &[]);
        assert_eq!(support::reply(&out)["result"]["previous"], "unknown");
        assert_eq!(answer(&lane, &out, "1-1").0, "pruned");
    }

    /// A prune whose worktree program is gone refuses `unready` naming the
    /// package's install before it writes its round's `pruning` mark.
    #[test]
    fn a_prune_with_no_worktree_program_refuses_before_its_mark() {
        let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
        lane.lane_record("1-1");
        let gone = lane.root.join("gone/worktree");
        let out = lane.prune("dev", "80", &[("WORKTREE_CLI", gone.to_str().unwrap())]);
        assert_eq!(exit(&out), Some(1), "{}", stderr(&out));
        assert_eq!(
            stderr(&out).lines().next(),
            Some("orch-runtime: unready duty=prune program=worktree cause=absent fix=kendex-apply")
        );
        assert!(
            lane.read()["round_prunes"].get("1-1").is_none(),
            "the round's mark was written before the prune asked"
        );
    }

    #[test]
    fn a_ci_round_records_under_its_own_token_and_keeps_the_dev_round() {
        let lane = Lane::new("KEN-1", "ken-1", Some("KEN-1"));
        lane.record(json!({"worktree": lane.wt, "branch": "ken-1", "dev_round_id": "1-1", "ci_round_id": "2-2",
            "round_prunes": {"1-1": {"action": "below-mark", "used_pct": 74, "mark_pct": 75, "bytes": 0}},
            "stages": []}));
        let out = lane.prune("ci", "80", &[]);
        assert_eq!(answer(&lane, &out, "2-2").0, "pruned");
        let record = lane.read();
        assert_eq!(record["dev_round_id"], "1-1");
        assert_eq!(
            record["round_prunes"]["1-1"]["action"], "below-mark",
            "the dev round's record stands"
        );
        assert_eq!(record["stages"], json!([]));
    }
}

mod qa {
    use super::*;

    /// A repository on `item` over `main` whose one commit writes each of
    /// `files`, and the item's record carrying `labels`.
    struct Change {
        _dir: tempfile::TempDir,
        root: PathBuf,
        repo: PathBuf,
        state: PathBuf,
    }

    impl Change {
        fn new(files: &[(&str, &str)], labels: Option<Value>) -> Change {
            let dir = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(dir.path()).unwrap();
            let repo = root.join("repo");
            fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            for (k, v) in [
                ("gc.auto", "0"),
                ("maintenance.auto", "false"),
                ("commit.gpgsign", "false"),
            ] {
                git(&repo, &["config", k, v]);
            }
            fs::write(repo.join(".gitignore"), "tmp/\n").unwrap();
            git(&repo, &["add", ".gitignore"]);
            git(&repo, &["commit", "-qm", "base"]);
            git(&repo, &["checkout", "-qb", "item"]);
            for (path, text) in files {
                let file = repo.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, format!("{text}\n")).unwrap();
                git(&repo, &["add", path]);
            }
            git(&repo, &["commit", "-qm", "change"]);
            let state = root.join("state");
            fs::create_dir_all(&state).unwrap();
            if let Some(labels) = labels {
                fs::write(
                    support::item_record(&state, "ISSUE-1"),
                    json!({"issue_id": "ISSUE-1", "worktree": repo, "branch": "item", "qa_labels": labels}).to_string(),
                )
                .unwrap();
            }
            Change {
                _dir: dir,
                root,
                repo,
                state,
            }
        }

        fn op(&self, request: Value, env: &[(&str, &str)]) -> Output {
            let file = self.root.join("request.json");
            fs::write(&file, request.to_string()).unwrap();
            let mut command = isolated();
            command
                .args(["--state-dir", self.state.to_str().unwrap()])
                .args([
                    "op",
                    "--item",
                    "ISSUE-1",
                    "--request",
                    file.to_str().unwrap(),
                ])
                .current_dir(&self.repo);
            for (k, v) in env {
                command.env(k, v);
            }
            command.output().unwrap()
        }

        fn scan(&self, base: &str, judgments: Value, env: &[(&str, &str)]) -> Output {
            self.op(
                json!({"op": "record-qa-decision", "step": "scan", "worktree": self.repo, "base": base, "judgments": judgments}),
                env,
            )
        }

        fn decision(&self) -> Value {
            let doc: Value = serde_json::from_str(
                &fs::read_to_string(support::item_record(&self.state, "ISSUE-1")).unwrap(),
            )
            .unwrap();
            doc["qa_decision"].clone()
        }
    }

    fn signals(decision: &Value) -> Vec<String> {
        decision["signals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_signal_outside_the_four_refuses() {
        let change = Change::new(&[("a.rs", "x")], Some(json!([])));
        let out = change.scan(
            "main",
            json!([{"judge": "add", "signal": "needs-coffee", "reason": "r"}]),
            &[],
        );
        assert!(
            refusal(&out).starts_with("orch-runtime: request-invalid"),
            "{}",
            stderr(&out)
        );
        let labelled = Change::new(&[("a.rs", "x")], Some(json!(["needs-coffee"])));
        let out = labelled.scan("main", json!([]), &[]);
        assert_eq!(
            refusal(&out),
            "orch-runtime: unknown-signal signal=needs-coffee source=dev"
        );
        assert_eq!(
            labelled.decision(),
            Value::Null,
            "a refusal records nothing"
        );
    }

    #[test]
    fn a_judgment_without_its_reason_refuses() {
        let change = Change::new(&[("a.rs", "x")], Some(json!([])));
        let out = change.scan(
            "main",
            json!([{"judge": "drop", "signal": "needs-ui-review", "reason": " "}]),
            &[],
        );
        assert_eq!(
            refusal(&out),
            "orch-runtime: judgment-reason signal=needs-ui-review"
        );
        let out = change.scan(
            "main",
            json!([{"judge": "drop", "signal": "needs-ui-review"}]),
            &[],
        );
        assert!(
            refusal(&out).starts_with("orch-runtime: request-invalid"),
            "{}",
            stderr(&out)
        );
        assert_eq!(change.decision(), Value::Null);
    }

    #[test]
    fn a_signal_judged_twice_refuses() {
        let change = Change::new(&[("a.rs", "x")], Some(json!([])));
        let out = change.scan(
            "main",
            json!([{"judge": "add", "signal": "needs-ui-review", "reason": "a"}, {"judge": "drop", "signal": "needs-ui-review", "reason": "b"}]),
            &[],
        );
        assert_eq!(
            refusal(&out),
            "orch-runtime: judgment-conflict signal=needs-ui-review"
        );
    }

    #[test]
    fn a_missing_record_refuses_and_records_nothing() {
        let change = Change::new(&[("a.rs", "x")], None);
        let out = change.scan("main", json!([]), &[]);
        assert!(
            refusal(&out).starts_with("orch-runtime: record-missing"),
            "{}",
            stderr(&out)
        );
        assert!(fs::metadata(orch_runtime::state::item_path(&change.state, "ISSUE-1")).is_err());
        let held = Change::new(&[("a.rs", "x")], Some(json!([])));
        let mode = |m: u32| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                support::item_record(&held.state, "ISSUE-1")
                    .parent()
                    .unwrap(),
                fs::Permissions::from_mode(m),
            )
            .unwrap();
        };
        mode(0o555);
        let out = held.scan("main", json!([]), &[]);
        mode(0o755);
        assert!(
            refusal(&out).starts_with("orch-runtime: "),
            "a write that does not land refuses"
        );
        assert_eq!(held.decision(), Value::Null, "and records nothing");
    }

    #[test]
    fn the_scan_records_each_signal_with_its_cause() {
        let change = Change::new(
            &[
                ("crates/core/lib.rs", "unsafe { x() }"),
                ("ui/src/a.tsx", "view"),
            ],
            Some(json!(["needs-review"])),
        );
        let out = change.scan("main", json!([]), &[("QA_UI_PATHS", "ui/src/*")]);
        let reply = result(&out);
        assert_eq!(reply, change.decision(), "the reply is the record");
        assert_eq!(
            signals(&reply),
            ["needs-review", "needs-safety-audit", "needs-ui-review"]
        );
        assert_eq!(
            reply["agents"],
            json!({"needs-review": "reviewer-correctness", "needs-safety-audit": "reviewer-safety", "needs-ui-review": "reviewer-quality"})
        );
        assert_eq!(
            reply["rationale"],
            "dev needs-review; safety-scan match; QA_UI_PATHS path=ui/src/a.tsx glob=ui/src/*"
        );
        let out = change.scan("no-such-ref", json!([]), &[("QA_UI_PATHS", "ui/src/*")]);
        let reply = result(&out);
        assert_eq!(
            signals(&reply),
            ["needs-review", "needs-safety-audit", "needs-ui-review"],
            "a failed read never reads as no signal"
        );
        assert!(
            reply["rationale"]
                .as_str()
                .unwrap()
                .contains("safety-scan exit=128"),
            "{reply}"
        );
        assert!(
            reply["rationale"]
                .as_str()
                .unwrap()
                .contains("QA_UI_PATHS paths-unread exit=128"),
            "{reply}"
        );
        let quiet = Change::new(&[("README", "docs")], Some(json!([])));
        let reply = result(&quiet.scan("main", json!([]), &[("QA_UI_PATHS", "ui/src/*")]));
        assert_eq!(
            (signals(&reply), reply["rationale"].clone()),
            (Vec::<String>::new(), json!("scan: no signal"))
        );
    }

    #[test]
    fn extended_qa_globs_route_review_as_unread() {
        let change = Change::new(&[("app/View.tsx", "view")], Some(json!([])));
        for (key, glob, signal) in [
            ("QA_UI_PATHS", "app/!(*.test).tsx", "needs-ui-review"),
            ("QA_PERF_PATHS", "app/!(*.test).tsx", "needs-perf-test"),
            ("QA_UI_PATHS", "app/?(View).tsx", "needs-ui-review"),
            ("QA_UI_PATHS", "app/*(View).tsx", "needs-ui-review"),
            ("QA_UI_PATHS", "app/+(View).tsx", "needs-ui-review"),
            ("QA_UI_PATHS", "app/@(View).tsx", "needs-ui-review"),
        ] {
            let reply = result(&change.scan(
                "main",
                json!([]),
                &[
                    (key, glob),
                    ("QA_PERF_RUNNER", "bench"),
                    ("QA_PERF_WORKLOAD", "w"),
                    ("QA_PERF_BASELINE", "main"),
                ],
            ));
            assert_eq!(change.decision(), reply);
            assert_eq!(signals(&reply), [signal], "{key} {glob}: {reply}");
            let rationale = reply["rationale"].as_str().unwrap();
            let mut fields = rationale.split_whitespace();
            assert_eq!(fields.next(), Some(key), "{reply}");
            assert!(
                fields.any(|field| field.strip_prefix("glob=") == Some(glob)),
                "{reply}"
            );
            assert!(!rationale.contains("path="), "{reply}");
        }
    }

    #[test]
    fn a_plain_qa_glob_routes_review_only_for_a_matching_path() {
        for (path, expected) in [("app/View.tsx", Some("app/View.tsx")), ("README.md", None)] {
            let change = Change::new(&[(path, "text")], Some(json!([])));
            let reply = result(&change.scan("main", json!([]), &[("QA_UI_PATHS", "app/*.tsx")]));
            let expected_signals: &[_] = if expected.is_some() {
                &["needs-ui-review"]
            } else {
                &[]
            };
            assert_eq!(signals(&reply), expected_signals, "{reply}");
            let rationale = reply["rationale"].as_str().unwrap();
            assert_eq!(
                rationale
                    .split_whitespace()
                    .find_map(|field| field.strip_prefix("path=")),
                expected,
                "{reply}"
            );
        }
    }

    #[test]
    fn path_globs_match_as_the_bash_pattern_did() {
        use orch_runtime::ops::qa::glob_matches;
        for (glob, path, hit) in [
            ("ui/src/*", "ui/src/view/Panel.tsx", true),
            ("ui/src/*", "crates/core/lib.rs", false),
            ("docs/*", "ui/src/a.css", false),
            ("ui/src/**/*.tsx", "ui/src/Root.tsx", true),
            ("ui/src/**/*.tsx", "ui/src/view/a/Panel.tsx", true),
            ("ui/src/**/*.tsx", "ui/src/App.ts", false),
            ("ui/src", "ui/src/view/Panel.tsx", true),
            ("ui/src/", "ui/src/view/Panel.tsx", true),
            ("ui/src", "ui/srcx/Panel.tsx", false),
            ("ui/index.html", "ui/index.html", true),
            ("ui/[ab].css", "ui/b.css", true),
            ("ui/?.css", "ui/ab.css", false),
        ] {
            assert_eq!(glob_matches(glob, path), hit, "{glob} against {path}");
        }
    }

    #[test]
    fn judgments_apply_in_order_and_keep_their_reasons() {
        let change = Change::new(&[("ui/src/a.tsx", "view")], Some(json!(["needs-review"])));
        let env = [("QA_UI_PATHS", "ui/src/*")];
        let reply = result(&change.scan(
            "main",
            json!([{"judge": "drop", "signal": "needs-review", "reason": "small-tier"}, {"judge": "drop", "signal": "needs-ui-review", "reason": "test-only"}]),
            &env,
        ));
        assert_eq!(signals(&reply), Vec::<String>::new());
        let rationale = reply["rationale"].as_str().unwrap();
        assert!(
            rationale.ends_with("judgment drop=needs-review reason=small-tier; judgment drop=needs-ui-review reason=test-only"),
            "{rationale}"
        );
        let reply = result(&change.scan(
            "main",
            json!([{"judge": "drop", "signal": "needs-ui-review", "reason": "test-only"}, {"judge": "add", "signal": "needs-safety-audit", "reason": "risky"}]),
            &env,
        ));
        assert_eq!(signals(&reply), ["needs-review", "needs-safety-audit"]);
    }

    #[test]
    fn a_perf_signal_with_no_declared_runner_is_recorded_advisory() {
        let change = Change::new(&[("crates/core/lib.rs", "fast")], Some(json!([])));
        let perf = ("QA_PERF_PATHS", "crates/*");
        let reply = result(&change.scan("main", json!([]), &[perf]));
        assert_eq!(
            signals(&reply),
            Vec::<String>::new(),
            "no runner, no gating signal"
        );
        assert_eq!(
            reply["advisory"],
            json!([{"signal": "needs-perf-test", "agent": "reviewer-perf", "cause": "review-unproducible key=QA_PERF_RUNNER"}])
        );
        let reply = result(&change.scan(
            "main",
            json!([]),
            &[perf, ("QA_PERF_RUNNER", "bench"), ("QA_PERF_WORKLOAD", "w")],
        ));
        assert_eq!(
            reply["advisory"][0]["cause"],
            "review-unproducible key=QA_PERF_BASELINE"
        );
        let reply = result(&change.scan(
            "main",
            json!([]),
            &[
                perf,
                ("QA_PERF_RUNNER", "bench"),
                ("QA_PERF_WORKLOAD", "w"),
                ("QA_PERF_BASELINE", "main"),
            ],
        ));
        assert_eq!(
            signals(&reply),
            ["needs-perf-test"],
            "a declared review gates"
        );
        assert_eq!(reply["agents"]["needs-perf-test"], "reviewer-perf");
        assert!(reply.get("advisory").is_none());
    }

    /// The user's skip replaces the scanned routing with one that names no
    /// signal, the record the review's QA step reads as nothing to run.
    #[test]
    fn a_user_skip_replaces_the_routing_with_one_naming_no_signal() {
        let change = Change::new(&[("a.rs", "x")], Some(json!(["needs-review"])));
        result(&change.scan("main", json!([]), &[]));
        assert_eq!(signals(&change.decision()), ["needs-review"]);
        let skipped = result(&change.op(json!({"op": "record-qa-decision", "step": "skip"}), &[]));
        let routing = json!({"signals": [], "agents": {}, "rationale": "user skip"});
        assert_eq!(change.decision(), routing);
        assert_eq!(skipped, routing);
    }
}
