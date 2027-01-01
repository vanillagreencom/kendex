//! The `read-proof` verb: one item's validate stages
//! and recorded restack skips read through `ops::proof`, the one reader,
//! under the judged declaration of the candidate commit in the item's
//! worktree, with the publisher's own programs
//! (`validate::candidate_settings`). The read records
//! nothing. It reads committed bases and an open round's current HEAD tree
//! with `git rev-parse`, and judges a docs pass under a read with a base by
//! the validation start's docs reader. An unreadable tree or docs verdict
//! supplies no coverage.
use agent_runtime::record;
use std::cell::{OnceCell, RefCell};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host::{self, Place};

use crate::error::{Error, Result};
use crate::ops::proof::{
    self, Declaration, ProofRead, ReadProof, RestackEvidence, RestackSkip, RestackTrees, Verdict,
};
use crate::settings::Settings;
use crate::state::{self, ItemState};
use crate::validate;

/// The bound on one tree read.
const READ_TIMEOUT: Duration = Duration::from_secs(120);

/// Read the proof of `item` for `request`, in the worktree the item's
/// record names.
pub fn run(settings: &Settings, item: &str, request: &ReadProof) -> Result<ProofRead> {
    let (path, snapshot) = item_record(settings, item)?;
    let worktree: Option<String> = record::field(&path, &snapshot.doc, "worktree")?;
    let worktree = worktree.as_deref().filter(|w| !w.is_empty()).map(Path::new);
    // The candidate's own declaration: a candidate that changes its
    // selector or commands in a commit is judged by what its rows ran. The
    // rows, the state directory and every program the read runs stay the
    // publisher's.
    let judged = worktree
        .map(|worktree| {
            validate::candidate_settings(
                settings,
                worktree,
                request.head.as_deref().unwrap_or("HEAD"),
            )
        })
        .transpose()?;
    read(
        judged.as_ref().unwrap_or(settings),
        &path,
        &snapshot,
        request,
        worktree,
        true,
    )
}

/// The publication gate's read of `item` for `request` in `worktree`,
/// under the gate's own judged declaration, so the gate and its read
/// cannot judge the candidate apart.
pub(crate) fn run_at(
    judged: &Settings,
    item: &str,
    request: &ReadProof,
    worktree: &Path,
) -> Result<ProofRead> {
    let (path, snapshot) = item_record(judged, item)?;
    // A plain proof read can report pending CI. A publication relying on
    // a queue deferral must use the separate live-admission route.
    read(judged, &path, &snapshot, request, Some(worktree), false)
}

fn item_record(settings: &Settings, item: &str) -> Result<(PathBuf, state::Snapshot)> {
    let path = state::item_path(&settings.state_dir, item);
    let snapshot = validate::load(&path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing { path: path.clone() })
    })?;
    Ok((path, snapshot))
}

fn read(
    settings: &Settings,
    path: &Path,
    snapshot: &state::Snapshot,
    request: &ReadProof,
    worktree: Option<&Path>,
    include_queue_deferrals: bool,
) -> Result<ProofRead> {
    let mut stages = snapshot.view::<ItemState>(path)?.stages;
    if !include_queue_deferrals {
        stages.retain(|stage| {
            stage
                .proof
                .as_ref()
                .is_none_or(|p| p.queue_deferred.is_none())
        });
    }
    let skips: Vec<RestackSkip> =
        record::field(path, &snapshot.doc, "restack_skips")?.unwrap_or_default();
    let skip = skips
        .iter()
        .rev()
        .find(|skip| request.head.as_ref() == Some(&skip.head) && skip.serves(request.need));
    let declaration = Declaration::of(&settings.validate);
    let comparison_error = RefCell::new(None);
    let tree_of = |commit: &str| {
        observe(
            named_object(git_at(worktree?), commit, "tree"),
            &comparison_error,
        )?
    };
    let base = request.base.as_deref();
    let mut docs_only = |head: &str| {
        observe(
            validate::docs_proof(settings, worktree?, (head, base?)),
            &comparison_error,
        )
    };
    let context = skip.zip(worktree).zip(request.base.as_deref());
    let diagnostic = RefCell::new(None);
    let cached_base = OnceCell::new();
    let branch_base = || {
        let ((skip, worktree), base) = context?;
        cached_base
            .get_or_init(|| {
                observe(
                    previous_base(worktree, &skip.validated_head, base),
                    &diagnostic,
                )
            })
            .as_ref()
    };
    let previous_base = || match branch_base()? {
        PriorBase::Unique(base) => Some(base.clone()),
        PriorBase::Unrelated | PriorBase::Ambiguous => None,
    };
    let named_commits = OnceCell::new();
    let matches_tree = |tree: &str| {
        let Some(((skip, worktree), base)) = context else {
            // Legacy reads without a landing base can carry the sole
            // recorded snapshot at the validated head.
            return request.base.is_none()
                && skip.is_some_and(|skip| {
                    skip.conflict.is_none()
                        && stages
                            .iter()
                            .filter_map(|stage| stage.proof.as_ref())
                            .filter(|proof| proof.head == skip.validated_head)
                            .all(|proof| proof.tree == tree)
                });
        };
        let check = || -> Result<bool> {
            let named = named_commits.get_or_init(|| {
                observe(
                    (|| -> Result<bool> {
                        let place = git_at(worktree);
                        Ok(named_object(place, &skip.head, "tree")?.as_deref()
                            == Some(&request.tree)
                            && named_object(place, &skip.validated_head, "commit")?.is_some()
                            && named_object(place, base, "commit")?.is_some())
                    })(),
                    &diagnostic,
                )
                .unwrap_or(false)
            });
            if !named || named_object(git_at(worktree), tree, "tree")?.as_deref() != Some(tree) {
                return Ok(false);
            }
            let trees = RestackTrees {
                base,
                head: &skip.head,
                validated_head: &skip.validated_head,
                validated_tree: tree,
            };
            let comparison = if skip.conflict.is_some() {
                proof::matches_clean_restack(worktree, &trees)
            } else {
                proof::matches_restack(worktree, &trees)
            };
            if comparison.is_err() && matches!(branch_base(), Some(PriorBase::Unrelated)) {
                return Ok(false);
            }
            comparison
        };
        observe(check(), &diagnostic).unwrap_or(false)
    };
    let restack = skip.map(|skip| RestackEvidence {
        skip: skip.clone(),
        previous_base: &previous_base,
        matches_tree: &matches_tree,
    });
    let mut comparison_tree = |comparison: &str, head: &str| {
        let worktree = worktree?;
        let base = request.base.as_deref()?;
        for (older, newer) in [(base, comparison), (comparison, head)] {
            if older == newer
                || !matches!(
                    observe(self::previous_base(worktree, older, newer), &comparison_error)?,
                    PriorBase::Unique(merge_base) if merge_base == older
                )
            {
                return None;
            }
        }
        tree_of(comparison)
    };
    let (read, _) = proof::read_with_bound_run(
        &stages,
        restack.as_slice(),
        request,
        &declaration,
        &mut { tree_of },
        &mut docs_only,
        proof::ReadContext(None, Some(&mut comparison_tree)),
    );
    if declaration.gates_publication()
        && matches!(request.need, proof::Need::Submit | proof::Need::Restack)
        && !read.authorizes_publication()
        && let Some(error) = comparison_error.into_inner()
    {
        return Err(error);
    }
    if read.proof == Verdict::Missing
        && let Some(error) = diagnostic.into_inner()
    {
        return Err(error);
    }
    Ok(read)
}

fn observe<T>(result: Result<T>, diagnostic: &RefCell<Option<Error>>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            diagnostic.borrow_mut().get_or_insert(error);
            None
        }
    }
}

enum PriorBase {
    Unique(String),
    Unrelated,
    Ambiguous,
}

/// A range may start at a fix head within the prior branch. The common
/// ancestor with the landing base supplies a boundary independent of its run.
fn previous_base(worktree: &Path, validated_head: &str, landing_base: &str) -> Result<PriorBase> {
    let Some(bases) = git_proof(
        git_at(worktree),
        "restack prior merge base",
        &["merge-base", "--all", "--", validated_head, landing_base],
    )?
    else {
        return Ok(PriorBase::Unrelated);
    };
    let mut bases = bases.lines();
    match (bases.next(), bases.next()) {
        (Some(base), None) => Ok(PriorBase::Unique(base.to_owned())),
        _ => Ok(PriorBase::Ambiguous),
    }
}

fn git_at(worktree: &Path) -> Place<'_> {
    Place {
        cwd: Some(worktree),
        env: &[],
    }
}

fn named_object(place: Place<'_>, name: &str, kind: &str) -> Result<Option<String>> {
    let spec = format!("{name}^{{{kind}}}");
    git_proof(
        place,
        "restack object",
        &["rev-parse", "--verify", "-q", "--end-of-options", &spec],
    )
}

/// Compare the whole branch at its old and current forks. Raw tree diffs
/// bind paths, object IDs and modes on both sides, including renames as
/// a deletion and addition and paths Git cannot represent as text.
pub(crate) fn queue_deferral_run(
    stages: &[state::Stage],
    worktree: &Path,
    head: &str,
    tree: &str,
    base: &str,
    tip: &str,
) -> Result<Option<String>> {
    if !matches!(previous_base(worktree, head, tip)?, PriorBase::Unique(merge_base) if merge_base == base)
    {
        return Ok(None);
    }
    let delta = |base: &str, head: &str| {
        git_proof_bytes(
            git_at(worktree),
            "queue-deferred branch delta",
            &[
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "--ignore-submodules=none",
                "-z",
                "--end-of-options",
                base,
                head,
                "--",
            ],
        )
    };
    // Skipping a historical run after a quiet miss never supplies proof for the new head.
    // Do not ask a promisor remote; older Git can ignore GIT_NO_LAZY_FETCH.
    let local = Place {
        env: &[
            ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
            ("GIT_ALLOW_PROTOCOL", OsStr::new("")),
        ],
        ..git_at(worktree)
    };
    let current = OnceCell::new();
    proof::queue_deferral_run(stages, tree, |old, old_base| {
        if !crate::mailbox::publication_oid(old_base)
            || !crate::mailbox::publication_oid(&old.head)
            || !crate::mailbox::publication_oid(&old.tree)
            || named_object(local, &old.head, "commit")?.as_deref() != Some(&old.head)
            || named_object(local, &old.tree, "tree")?.as_deref() != Some(&old.tree)
            || !matches!(previous_base(worktree, old_base, &old.head)?, PriorBase::Unique(merge_base) if merge_base == old_base)
        {
            return Ok(false);
        }
        if old.tree == tree && old_base == base {
            return Ok(true);
        }
        let current = current.get_or_init(|| delta(base, head));
        let Ok(Some(current)) = current else {
            return Ok(false);
        };
        // The admitted run can precede the commit. The run's head pins the
        // comparison ancestry, and its immutable tree contains the edits.
        Ok(delta(old_base, &old.tree)?.as_ref() == Some(current))
    })
}

fn git_proof(place: Place<'_>, read: &'static str, args: &[&str]) -> Result<Option<String>> {
    Ok(git_proof_bytes(place, read, args)?.and_then(|bytes| {
        let value = String::from_utf8_lossy(&bytes);
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }))
}

#[allow(
    clippy::disallowed_methods,
    reason = "proof reads immutable objects in the item's worktree"
)]
fn git_proof_bytes(place: Place<'_>, read: &'static str, args: &[&str]) -> Result<Option<Vec<u8>>> {
    let unreadable = |cause| Error::ValidateUnreadable {
        read,
        cause: format!("git {}: {cause}", args.join(" ")),
    };
    let out = host::run_tagged_in(
        "proof",
        "git",
        Path::new("git"),
        read,
        args,
        place,
        READ_TIMEOUT,
    )
    .map_err(|error| unreadable(error.to_string()))?;
    if out.status.success() {
        return Ok((!out.stdout.is_empty()).then_some(out.stdout));
    }
    let stderr = host::stderr_text(&out);
    if out.status.code() == Some(1) && stderr.trim().is_empty() {
        return Ok(None);
    }
    Err(unreadable(format!("exit {}: {stderr}", out.status)))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the test owns its local Git and workflow record"
)]
mod tests {
    use super::*;
    use crate::ops::proof::Need;
    use agent_runtime::settings::Roots;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            host::stderr_text(&out)
        );
        host::stdout_text(&out).trim().into()
    }

    fn stage(root: &Path, name: &str) {
        fs::write(root.join(name), name).unwrap();
        git(root, &["add", name]);
    }

    fn pass(start: u64, head: &str, tree: &str, base: &str) -> Value {
        json!({
            "kind": "validate", "start": start, "end": start + 1, "outcome": "pass",
            "run_dir": format!("/fixture/tmp/dev-validate-{start}"),
            "proof": {
                "head": head, "tree": tree, "mode": "range", "base": base, "class_base": base,
                "caller": "dev", "cmd": "echo range", "class": "standard", "docs_only": false,
                "paths_hash": "", "scoped": false, "selection": "all", "finding_prefix": "",
                "poll_secs": 1,
            }
        })
    }

    #[test]
    fn a_recorded_restack_skip_requires_the_matching_snapshot_and_prior_branch_coverage() {
        const CHILD_ROOT: &str = "ORCH_RESTACK_PROOF_TEST_ROOT";
        const ROW: &str = "proof::tests::a_recorded_restack_skip_requires_the_matching_snapshot_and_prior_branch_coverage";
        let Some(root) = std::env::var_os(CHILD_ROOT).map(PathBuf::from) else {
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path().canonicalize().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", ROW])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("HOME", &root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("DEV_VALIDATE_RANGE_CMD", "echo range")
                .env(CHILD_ROOT, &root)
                .output()
                .unwrap();
            let stdout = host::stdout_text(&out);
            assert!(
                out.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "{ROW} in its isolated child:\n{stdout}\n{}",
                host::stderr_text(&out)
            );
            return;
        };
        git(&root, &["init", "-q", "-b", "topic"]);
        git(&root, &["config", "gc.auto", "0"]);
        git(&root, &["config", "maintenance.auto", "false"]);
        git(&root, &["commit", "--allow-empty", "-qm", "old main"]);
        let old_main = git(&root, &["rev-parse", "HEAD"]);
        stage(&root, "probe.txt");
        git(&root, &["commit", "-qm", "probe"]);
        let probe = git(&root, &["rev-parse", "HEAD"]);
        let probe_tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
        stage(&root, "fix.txt");
        git(&root, &["commit", "-qm", "fix"]);
        let validated = git(&root, &["rev-parse", "HEAD"]);
        let alternate_tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
        stage(&root, "staged.txt");
        let validated_tree = git(&root, &["write-tree"]);
        git(&root, &["commit", "-qm", "commit validated snapshot"]);
        git(&root, &["checkout", "-qb", "main", &old_main]);
        stage(&root, "unrelated.txt");
        git(&root, &["commit", "-qm", "advance main"]);
        let base = git(&root, &["rev-parse", "HEAD"]);
        git(&root, &["checkout", "-q", "topic"]);
        git(&root, &["rebase", "-q", &base]);
        let prepared_head = git(&root, &["rev-parse", "HEAD"]);
        let prepared_tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
        git(&root, &["checkout", "-q", "main"]);

        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            // The caller's environment, which the judged declaration reads
            // too, declares the range command.
            &std::env::vars_os().collect::<Vec<_>>(),
            &crate::settings::Flags {
                state_dir: Some(root.join("state")),
                private_env: false,
            },
        )
        .unwrap();
        let item = "KEN-1";
        let path = state::item_path(&settings.state_dir, item);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let skip = json!({
            "head": prepared_head, "validated_head": validated, "condition": "no-conflict", "paths": [],
        });
        let request = ReadProof {
            need: Need::Restack,
            tree: prepared_tree,
            head: Some(prepared_head.clone()),
            base: Some(base),
            round: None,
            exception: None,
        };
        let narrow = pass(30, &validated, &validated_tree, &probe);
        let earlier = pass(10, &probe, &probe_tree, &old_main);
        let alternate = pass(20, &validated, &alternate_tree, &old_main);
        for (name, stages, expected) in [
            (
                "proven chain",
                vec![earlier, alternate.clone(), narrow.clone()],
                Verdict::Complete,
            ),
            ("narrow only", vec![narrow.clone()], Verdict::Missing),
            (
                "unrelated snapshot at the validated head",
                vec![alternate, narrow],
                Verdict::Missing,
            ),
        ] {
            fs::write(
                &path,
                json!({
                    "issue_id": item, "worktree": root, "stages": stages, "restack_skips": [skip],
                })
                .to_string(),
            )
            .unwrap();
            let read = run(&settings, item, &request).unwrap();
            assert_eq!(read.proof, expected, "{name}");
            if expected == Verdict::Complete {
                assert_eq!(read.skip.unwrap().head, prepared_head);
                assert_eq!(
                    read.rows
                        .iter()
                        .map(|row| row.tree.as_str())
                        .collect::<Vec<_>>(),
                    [validated_tree.as_str(), &probe_tree],
                );
            } else {
                assert_eq!(read.lacks.unwrap().mode, crate::state::ValidateMode::Range);
                assert_eq!(read.skip, None, "{name}");
            }
        }
    }
}
