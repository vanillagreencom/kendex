//! The review gate's reads for one pull request: the view the verdict is
//! judged over, the gate mode a base's rules set, the pull request object
//! the refresh route compares, Copilot's reviews bound to the head by the
//! timeline's arrival time, the unresolved-thread walk, and the gate's
//! Copilot request, request removal and ready mark through `gh`.
//! Every read answers a closed wire type or a refusal with its cause; a
//! failed read is never a verdict, a count or an empty requirement.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;
use std::time::{Duration, Instant};

use agent_runtime::host;
use serde::Deserialize;
use serde_json::Value;

pub(crate) use super::Acted;
use super::evidence;
pub(crate) use super::evidence::{Flight, Work};
use super::wire::{
    Branch, ClassicProtection, GraphReply, LatestReview, Nullable, Optional, Protection, Pull,
    PullRequestParameters, PullRequestState, Review, ReviewView, Rule, RuleKind, ThreadsData,
    TimelineEvent,
};
use super::{Cause, Endpoint, Gh, Read, Reader, head_form, refused_by_github, segment};

/// The GitHub login of the Copilot reviewer, as REST spells it with its
/// `[bot]` suffix and as GraphQL actors spell it bare.
pub const COPILOT_REVIEWER: &str = "copilot-pull-request-reviewer";

/// The sentence Copilot's review carries when it could not review.
const COPILOT_ERROR_SENTENCE: &str =
    "Copilot encountered an error and was unable to review this pull request.";

/// The sentence Copilot's review carries when it found no file to review,
/// its apostrophe left out of the match.
const COPILOT_NO_FILES_SENTENCE: &str = "able to review any files in this pull request";

/// The fields the review gate asks `pr view` for, in gh's own names.
const VIEW_FIELDS: &str =
    "headRefOid,baseRefName,state,isDraft,reviewDecision,latestReviews,author";

/// A thread walk past this many pages cannot be verified in one read and
/// refuses rather than reporting the pages it managed.
const THREAD_PAGE_MAX: usize = 20;

const THREADS_QUERY: &str = "query=query($owner: String!, $name: String!, $number: Int!, $cursor: String) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviewThreads(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } nodes { isResolved } } } } }";

/// The gate mode a base sets: `approval` where a review is required,
/// `off` where none is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateMode {
    Approval,
    Off,
}

impl GateMode {
    pub fn word(self) -> &'static str {
        match self {
            GateMode::Approval => "approval",
            GateMode::Off => "off",
        }
    }

    pub fn parse(word: &str) -> Option<GateMode> {
        match word {
            "approval" => Some(GateMode::Approval),
            "off" => Some(GateMode::Off),
            _ => None,
        }
    }
}

/// The pull request as the verdict reads it: the head and base, whether it
/// is open and a draft, the aggregate decision (`""` where the base
/// requires no review), the latest review per reviewer and the author's
/// bare login (gh spells an App `app/<slug>`; the reviews spell it bare).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub head: String,
    pub base: String,
    pub state: PullRequestState,
    pub draft: bool,
    pub decision: String,
    pub latest: Vec<LatestReview>,
    pub author: String,
}

pub(crate) fn view(gh: &Gh, repo: &str, pr: u64) -> Read<View> {
    let endpoint = Endpoint::PullRequest;
    let number = pr.to_string();
    let bytes = gh
        .call(
            endpoint,
            &["pr", "view", &number, "--repo", repo, "--json", VIEW_FIELDS],
        )?
        .printed(endpoint)?;
    let view: ReviewView =
        serde_json::from_slice(&bytes).map_err(|_| Cause::ResponseInvalid(endpoint))?;
    if !head_form(&view.pull.head) || view.pull.base.is_empty() || view.author.login.is_empty() {
        return Err(Cause::ResponseInvalid(endpoint));
    }
    let decision = match view.decision {
        Nullable::Absent => return Err(Cause::ResponseInvalid(endpoint)),
        Nullable::Null => String::new(),
        Nullable::Present(word) => word,
    };
    let author = view
        .author
        .login
        .strip_prefix("app/")
        .unwrap_or(&view.author.login)
        .to_owned();
    Ok(View {
        head: view.pull.head,
        base: view.pull.base,
        state: view.pull.state,
        draft: view.draft,
        decision,
        latest: view.latest,
        author,
    })
}

/// The gate mode the base's rules set under an `enforce` policy: a
/// `pull_request` rule requiring an approval (a general count, code-owner
/// review, last-push approval or a team minimum) is `approval`; else the
/// branch's classic protection, where an enabled protection with a
/// `required_pull_request_reviews` object is `approval`, even at a zero
/// count, and a disabled protection or a null object is `off`. Each read
/// is validated: a failed or malformed one refuses, never `off`.
pub(crate) fn gate_mode(gh: &Gh, repo: &str, base: &str) -> Read<GateMode> {
    let reader = Reader { gh };
    let segment = segment(base);
    let rules: Vec<Rule> = reader.array(
        Endpoint::Rules,
        &format!("repos/{repo}/rules/branches/{segment}"),
    )?;
    if rules.iter().any(|rule| rule.kind == RuleKind::Other) {
        return Err(Cause::ResponseInvalid(Endpoint::Rules));
    }
    for rule in rules {
        if rule.kind != RuleKind::PullRequest {
            continue;
        }
        let parameters = match rule.parameters {
            Optional::Absent => return Err(Cause::ResponseInvalid(Endpoint::Rules)),
            Optional::Present(object) => object,
        };
        let p: PullRequestParameters = serde_json::from_value(Value::Object(parameters))
            .map_err(|_| Cause::ResponseInvalid(Endpoint::Rules))?;
        let flag = |value: Optional<bool>| matches!(value, Optional::Present(true));
        let teams = match p.required_reviewers {
            Optional::Absent => false,
            Optional::Present(teams) => teams.iter().any(|team| team.minimum_approvals >= 1),
        };
        if p.required_approving_review_count >= 1
            || flag(p.require_code_owner_review)
            || flag(p.require_last_push_approval)
            || teams
        {
            return Ok(GateMode::Approval);
        }
    }
    let branch: Branch = reader.object(
        Endpoint::Protection,
        &format!("repos/{repo}/branches/{segment}"),
    )?;
    let enabled = match branch.protection {
        Optional::Present(Protection {
            enabled: Optional::Present(enabled),
            ..
        }) => enabled,
        Optional::Present(_) | Optional::Absent => {
            return Err(Cause::ResponseInvalid(Endpoint::Protection));
        }
    };
    if !enabled {
        return Ok(GateMode::Off);
    }
    let classic: ClassicProtection = reader.object(
        Endpoint::ClassicProtection,
        &format!("repos/{repo}/branches/{segment}/protection"),
    )?;
    Ok(match classic.required_pull_request_reviews {
        Nullable::Absent | Nullable::Null => GateMode::Off,
        Nullable::Present(_) => GateMode::Approval,
    })
}

/// The pull request object, for request eligibility. The gate judges the
/// draft flag, so an object without it is unreadable.
pub(crate) fn pull(gh: &Gh, repo: &str, pr: u64) -> Read<Pull> {
    let pull: Pull = Reader { gh }.object(Endpoint::Pull, &format!("repos/{repo}/pulls/{pr}"))?;
    if !head_form(&pull.head.sha) || pull.draft.present().is_none() {
        return Err(Cause::ResponseInvalid(Endpoint::Pull));
    }
    Ok(pull)
}

/// GitHub's Git database returns the test-merge commit and its ordered
/// parents. On an open PR, GitHub documents `merge_commit_sha` as the test
/// merge; its second parent is the pull request head, as observed on #7278.
#[derive(Deserialize)]
struct TestMerge {
    sha: String,
    parents: Vec<CommitId>,
}

#[derive(Deserialize)]
struct CommitId {
    sha: String,
}

/// Why a quick range went unproved: the failed read's key, that read's own
/// words, and what the classifier found of the range's blobs.
/// It prints as its key alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuickUnread {
    pub reason: String,
    pub detail: Option<String>,
    /// `None` where the class line names no blob finding.
    pub blobs: Option<Blobs>,
    pub recoverable: bool,
    pub blob_fetch: Option<String>,
}

impl From<&str> for QuickUnread {
    fn from(reason: &str) -> QuickUnread {
        QuickUnread::from(reason.to_owned())
    }
}

impl From<String> for QuickUnread {
    fn from(reason: String) -> QuickUnread {
        QuickUnread {
            reason,
            detail: None,
            blobs: None,
            recoverable: false,
            blob_fetch: None,
        }
    }
}

impl std::fmt::Display for QuickUnread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

/// What change-scope found of the range's changed blobs when it could not
/// read the range: the tail of its class line's detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Blobs {
    /// `absent=ID,ID`: the ids the clone lacks, in the classifier's order.
    Absent(Vec<String>),
    /// `blob-probe=CAUSE`: the probe could not tell, and claims no blob absent.
    Unread(String),
}

/// The notice's base is usable only with the pull request and full head the
/// gate wrote. An older notice ended at `cause=quick` and carries no proof.
pub(crate) fn quick_notice_base<'a>(notice: &'a str, pr: u64, head: &str) -> Option<&'a str> {
    let prefix = format!("copilot-fallback PR #{pr} head {head} cause=quick base=");
    notice.strip_prefix(&prefix).filter(|base| head_form(base))
}

const QUICK_GIT_FENCE: [(&str, &str); 3] = [
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
    // Older Git can start a promisor fetch even with the native fence set.
    ("GIT_ALLOW_PROTOCOL", ""),
];

#[allow(
    clippy::disallowed_methods,
    reason = "the review gate bounds the installed classifier and its Git descendants as one process group"
)]
fn run_quick_classifier(
    script: &Path,
    checkout: &Path,
    args: &[&str],
    path: &OsStr,
    deadline: Instant,
) -> Result<std::process::Output, QuickUnread> {
    let path = path.to_str().ok_or("classifier-path-encoding")?;
    let script = script.to_str().ok_or("classifier-path-encoding")?;
    let scratch = tempfile::Builder::new()
        .prefix("orch-quick-proof-")
        .tempdir()
        .map_err(|e| format!("classifier-scratch-create-{}", e.kind()))?;
    let tmp = scratch
        .path()
        .to_str()
        .ok_or("classifier-scratch-encoding")?;
    let path_env = format!("PATH={path}");
    let scratch_env = format!("TMPDIR={tmp}");
    let fence = QUICK_GIT_FENCE.map(|(key, value)| format!("{key}={value}"));
    let command: Vec<_> = ["-i", &path_env, &scratch_env, "CHANGE_SCOPE_QUICK_PROOF=1"]
        .into_iter()
        .chain(fence.iter().map(String::as_str))
        .chain([script])
        .chain(args.iter().copied())
        .collect();
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("classifier-deadline".into());
    }
    // The group bound stops Git and Bash descendants. Bash cannot run its
    // EXIT trap under forced cancellation, so the caller owns their TMPDIR.
    let answer = host::run_tagged_in_own_group(
        "verify-review",
        "change-scope",
        Path::new("/usr/bin/env"),
        "class",
        &command,
        host::Place {
            cwd: Some(checkout),
            env: &[],
        },
        remaining,
    );
    scratch
        .close()
        .map_err(|e| format!("classifier-scratch-cleanup-{}", e.kind()))?;
    answer.map_err(|e| {
        if host::reached_deadline(&e) {
            "classifier-deadline".into()
        } else {
            format!("classifier-{}", e.key()).into()
        }
    })
}

/// Read the installed classifier's proof for exact Git endpoints.
#[allow(
    clippy::disallowed_methods,
    reason = "both classifier invocations spend one monotonic process deadline"
)]
pub(crate) fn quick_range(
    checkout: &Path,
    base: &str,
    head: &str,
    review: Option<(&OsStr, Instant)>,
) -> Result<Option<String>, QuickUnread> {
    // Keep the executable argument independent of checkout names containing '='.
    let script = Path::new("./.agents/skills/change-scope/scripts/change-scope");
    let repo = checkout.to_string_lossy();
    let mut args = [
        "--event",
        "pull_request",
        "--base",
        base,
        "--head",
        head,
        "--repo",
        &repo,
    ]
    .to_vec();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let (path, deadline) =
        review.unwrap_or_else(|| (&path, Instant::now() + Duration::from_secs(120)));
    if review.is_none() {
        args.push("--needs-render-verifier");
        let probe = run_quick_classifier(script, checkout, &args, path, deadline)?;
        if !probe.status.success() {
            return quick_verdict(&probe, base);
        }
        if host::stdout_text(&probe) != "needs_render_verifier=false" {
            return Err("render-verifier-not-excluded".into());
        }
        args.pop();
    }
    quick_verdict(
        &run_quick_classifier(script, checkout, &args, path, deadline)?,
        base,
    )
}

/// The base of a current, proved quick range. `None` is a negative proof
/// and an error retains the cause without withholding the ordinary request.
/// The installed producer in the main checkout reads both endpoints as Git
/// data. The target checkout can be an unmerged lower branch in a stack.
#[allow(
    clippy::disallowed_methods,
    reason = "the review gate reads the pinned range through the installed classifier and retrieves exact missing objects through the GitHub helper"
)]
pub(crate) fn quick(
    gh: &Gh,
    checkout: &Path,
    repository: &str,
    pull: &Pull,
) -> Result<Option<String>, QuickUnread> {
    let Nullable::Present(merge) = &pull.merge_commit_sha else {
        return Err("test-merge-missing".into());
    };
    if !head_form(merge) || pull.state != "open" {
        return Err("test-merge-unusable".into());
    }
    let commit: TestMerge = Reader { gh }
        .object(
            Endpoint::TestMerge,
            &format!("repos/{repository}/git/commits/{merge}"),
        )
        .map_err(|cause| cause.key())?;
    let [base, head] = commit.parents.as_slice() else {
        return Err("test-merge-parents".into());
    };
    if commit.sha != *merge
        || head.sha != pull.head.sha
        || base.sha == head.sha
        || !head_form(&base.sha)
    {
        return Err("test-merge-range".into());
    }
    // Keep both utility arguments independent of checkout names containing
    // '=', which env parses as assignments.
    let git_auth = "./.agents/skills/github/scripts/git-https-auth";
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut range_env = QUICK_GIT_FENCE
        .map(|(key, value)| (key, OsStr::new(value)))
        .to_vec();
    range_env.push(("PATH", path.as_os_str()));
    let place = host::Place {
        cwd: Some(checkout),
        env: &range_env,
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let have_range = || {
        host::run_tagged_alone(
            "verify-review",
            "git",
            Path::new("git"),
            "rev-list",
            &[
                "rev-list",
                "--no-walk",
                "--quiet",
                &base.sha,
                &head.sha,
                "--",
            ],
            place,
            remaining(),
        )
        .is_ok_and(|out| out.status.success())
    };
    let fetch = |ids: &[&str]| {
        // Fetch by object id so a moving pull ref cannot change the range.
        // Keep the checkout, refs and FETCH_HEAD as they stood.
        let remaining = remaining();
        if remaining.is_zero() {
            return Err("deadline".to_owned());
        }
        let mut args = vec![
            "-u",
            "GIT_DIR",
            "-u",
            "GIT_COMMON_DIR",
            "-u",
            "GIT_WORK_TREE",
            "-u",
            "GIT_INDEX_FILE",
            git_auth,
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--no-write-commit-graph",
            "--refmap=",
            "origin",
        ];
        args.extend_from_slice(ids);
        let fetched = host::run_tagged_in_own_group(
            "verify-review",
            "git-https-auth",
            Path::new("env"),
            "fetch",
            &args,
            host::Place {
                cwd: Some(checkout),
                env: &[
                    ("GIT_TERMINAL_PROMPT", OsStr::new("0")),
                    ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
                ],
            },
            remaining,
        )
        .map_err(|e| {
            if host::reached_deadline(&e) {
                "deadline"
            } else {
                e.key()
            }
            .to_owned()
        })?;
        if !fetched.status.success() {
            return Err(fetched
                .status
                .code()
                .map_or_else(|| "signalled".to_owned(), |code| format!("exit-{code}")));
        }
        Ok(())
    };
    if !have_range() {
        fetch(&[merge]).map_err(|cause| format!("test-merge-fetch-{cause}"))?;
        if !have_range() {
            return Err("test-merge-objects-missing".into());
        }
    }
    let classify = || quick_range(checkout, &base.sha, &head.sha, Some((&path, deadline)));
    // Some reads depend on policy and cannot name their inputs until the
    // previous proof phase is readable. Every batch spends the same budget
    // and requests each object at most once.
    let mut requested = BTreeSet::new();
    loop {
        let mut unread = match classify() {
            Ok(answer) => return Ok(answer),
            Err(unread) => unread,
        };
        let Some(Blobs::Absent(ids)) = &unread.blobs else {
            return Err(unread);
        };
        if !unread.recoverable {
            return Err(unread);
        }
        let ids: Vec<_> = ids
            .iter()
            .filter(|id| requested.insert((*id).clone()))
            .map(String::as_str)
            .collect();
        if ids.is_empty() {
            return Err(unread);
        }
        if let Err(cause) = fetch(&ids) {
            unread.blob_fetch = Some(cause);
            return Err(unread);
        }
    }
}

// See change-scope's script header, "Internal orch approval protocol".
fn quick_verdict(answer: &std::process::Output, base: &str) -> Result<Option<String>, QuickUnread> {
    let log = String::from_utf8_lossy(&answer.stderr);
    if !answer.status.success() {
        return Err(format!("classifier-exit-{}", answer.status.code().unwrap_or(1)).into());
    }
    let mut proofs = log
        .split('\n')
        .filter_map(|line| line.strip_prefix("quick-proof: proved="));
    match (proofs.next(), proofs.next()) {
        (Some("true"), None) => Ok(Some(base.to_owned())),
        (Some("false"), None) => {
            let Some(mut unread) = unmeasured(&log) else {
                return Ok(None);
            };
            let mut recoveries = log
                .lines()
                .filter_map(|line| line.strip_prefix("quick-recovery: "));
            if let (Some(line), None) = (recoveries.next(), recoveries.next())
                && let ("", Some(blobs @ Blobs::Absent(_))) = blob_finding(line)
            {
                unread.blobs = Some(blobs);
                unread.recoverable = true;
            }
            Err(unread)
        }
        _ => Err("quick-proof-unreadable".into()),
    }
}

/// The classifier's `measured=false` class line: its cause token, and the
/// rest of that line as the classifier's own account of it, less the blob
/// finding the classifier ends that account with.
fn unmeasured(log: &str) -> Option<QuickUnread> {
    log.split('\n').find_map(|line| {
        let (kind, rest) = line.split_once(" measured=false cause=")?;
        if !kind.starts_with("class: class=") {
            return None;
        }
        let rest = rest.trim();
        let (cause, detail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if cause.is_empty() {
            return None;
        }
        let (detail, blobs) = blob_finding(detail.trim());
        Some(QuickUnread {
            reason: cause.to_owned(),
            detail: (!detail.is_empty()).then(|| detail.to_owned()),
            blobs,
            recoverable: false,
            blob_fetch: None,
        })
    })
}

/// The detail's last word as a blob finding, and the detail before it. A
/// last word of neither form stays in the detail.
fn blob_finding(detail: &str) -> (&str, Option<Blobs>) {
    let (before, last) = detail.rsplit_once(' ').unwrap_or(("", detail));
    let object_id = |id: &str| {
        matches!(id.len(), 40 | 64) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let blobs = if let Some(ids) = last.strip_prefix("absent=") {
        let ids: Vec<&str> = ids.split(',').collect();
        ids.iter()
            .all(|id| object_id(id))
            .then(|| Blobs::Absent(ids.iter().map(|id| (*id).to_owned()).collect()))
    } else {
        last.strip_prefix("blob-probe=")
            .filter(|cause| !cause.is_empty())
            .map(|cause| Blobs::Unread(cause.to_owned()))
    };
    match blobs {
        Some(blobs) => (before.trim_end(), Some(blobs)),
        None => (detail, None),
    }
}

/// Copilot's reviews bound to the head: the arrival time the timeline
/// gives the head (its latest matching force push, else its committed
/// event) binds a review to the delivered head, since GitHub can re-point
/// an older review's commit to a force-pushed commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopilotReviews {
    /// The latest non-dismissed Copilot review submitted on this head
    /// after it arrived.
    pub latest: Option<CopilotReview>,
    /// Whether any Copilot review on this head after its arrival is not an
    /// error answer: the standing work a request need not repeat.
    pub any_non_error: bool,
    /// When Copilot was last asked for a review of this head: the latest
    /// `review_requested` event naming Copilot at or after the head's
    /// arrival, GitHub's own record that a request landed.
    pub requested_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopilotReview {
    pub id: u64,
    pub state: String,
    pub submitted_at: String,
    pub error: bool,
    pub no_files: bool,
}

pub(crate) fn copilot_reviews(gh: &Gh, repo: &str, pr: u64, head: &str) -> Read<CopilotReviews> {
    let reader = Reader { gh };
    let reviews: Vec<Review> = reader.array(
        Endpoint::Reviews,
        &format!("repos/{repo}/pulls/{pr}/reviews"),
    )?;
    let events: Vec<TimelineEvent> = reader.array(
        Endpoint::Timeline,
        &format!("repos/{repo}/issues/{pr}/timeline"),
    )?;
    let arrival = arrival(&events, head)?;
    let reviewer = format!("{COPILOT_REVIEWER}[bot]");
    let mut at_head = Vec::new();
    for review in &reviews {
        let by_copilot = match &review.user {
            Nullable::Present(user) => user.login == reviewer,
            Nullable::Absent | Nullable::Null => false,
        };
        let on_head = review.commit_id == Nullable::Present(head.to_owned());
        let formal = matches!(
            review.state.as_str(),
            "APPROVED" | "COMMENTED" | "CHANGES_REQUESTED" | "DISMISSED"
        );
        if !by_copilot || !on_head || !formal {
            continue;
        }
        if !arrival.is_empty() {
            match &review.submitted_at {
                Optional::Present(submitted) if submitted.as_str() > arrival.as_str() => {}
                Optional::Present(_) => continue,
                Optional::Absent => return Err(Cause::ResponseInvalid(Endpoint::Reviews)),
            }
        }
        at_head.push(review);
    }
    let body = |review: &Review| match &review.body {
        Nullable::Present(text) => text.clone(),
        Nullable::Absent | Nullable::Null => String::new(),
    };
    let any_non_error = at_head
        .iter()
        .any(|review| !body(review).contains(COPILOT_ERROR_SENTENCE));
    let latest = at_head
        .iter()
        .rev()
        .find(|review| review.state != "DISMISSED")
        .map(|review| {
            let text = body(review);
            CopilotReview {
                id: review.id,
                state: review.state.clone(),
                submitted_at: match &review.submitted_at {
                    Optional::Present(at) => at.clone(),
                    Optional::Absent => String::new(),
                },
                error: review.state == "COMMENTED" && text.contains(COPILOT_ERROR_SENTENCE),
                no_files: review.state == "COMMENTED" && text.contains(COPILOT_NO_FILES_SENTENCE),
            }
        });
    let mut requested_at: Option<String> = None;
    for event in &events {
        if event.event != "review_requested"
            || !evidence::copilot_actor(event.fields.get("requested_reviewer"))
        {
            continue;
        }
        let created = event
            .fields
            .get("created_at")
            .and_then(Value::as_str)
            .ok_or(Cause::ResponseInvalid(Endpoint::Timeline))?;
        if created >= arrival.as_str() && requested_at.as_deref().is_none_or(|at| created > at) {
            requested_at = Some(created.to_owned());
        }
    }
    Ok(CopilotReviews {
        latest,
        any_non_error,
        requested_at,
    })
}

/// When the head arrived on the pull request: the latest force push that
/// delivered it, else its committed event's committer date, else `""`
/// where the timeline names no arrival.
fn arrival(events: &[TimelineEvent], head: &str) -> Read<String> {
    let invalid = || Cause::ResponseInvalid(Endpoint::Timeline);
    let text = |event: &TimelineEvent, key: &str| -> Read<String> {
        event
            .fields
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let mut pushes = Vec::new();
    let mut commits = Vec::new();
    for event in events {
        let names = |key: &str| event.fields.get(key).and_then(Value::as_str) == Some(head);
        if event.event == "head_ref_force_pushed" && names("commit_id") {
            pushes.push(text(event, "created_at")?);
        } else if event.event == "committed" && names("sha") {
            let date = event
                .fields
                .get("committer")
                .and_then(|c| c.get("date"))
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            commits.push(date.to_owned());
        }
    }
    let latest = if pushes.is_empty() { commits } else { pushes };
    Ok(latest.into_iter().max().unwrap_or_default())
}

/// Copilot's work in flight on the head: a queued or in-progress Copilot
/// check its submitted review of the head has not answered, else a pending
/// timeline request no later Copilot review or removal answered.
pub(crate) fn copilot_work(gh: &Gh, repo: &str, pr: u64, head: &str) -> Read<Option<Work>> {
    evidence::copilot_work(&Reader { gh }, repo, pr, head)
}

/// Copilot's flight on the head as the work reader judges it, for the
/// current-head wait, which reports a settled check apart from no work.
pub(crate) fn copilot_flight(gh: &Gh, repo: &str, pr: u64, head: &str) -> Read<Flight> {
    evidence::copilot_flight(&Reader { gh }, repo, pr, head)
}

/// The unresolved review threads over every page. A partial reply, a
/// malformed page, a non-advancing cursor or a walk past the page bound
/// refuses: an unverifiable read is never "no threads".
pub(crate) fn unresolved_threads(gh: &Gh, repo: &str, pr: u64) -> Read<usize> {
    let endpoint = Endpoint::Threads;
    let invalid = || Cause::ResponseInvalid(endpoint);
    let (owner, name) = repo.split_once('/').ok_or_else(invalid)?;
    let owner = format!("owner={owner}");
    let name = format!("name={name}");
    let number = format!("number={pr}");
    let mut cursor = String::new();
    let mut total = 0;
    for _ in 0..THREAD_PAGE_MAX {
        let after = format!("cursor={cursor}");
        let mut args = vec![
            "api",
            "graphql",
            "-f",
            THREADS_QUERY,
            "-f",
            &owner,
            "-f",
            &name,
            "-F",
            &number,
        ];
        if !cursor.is_empty() {
            args.extend(["-f", after.as_str()]);
        }
        let bytes = gh.call(endpoint, &args)?.printed(endpoint)?;
        let reply: GraphReply<ThreadsData> =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if matches!(reply.errors, Optional::Present(ref errors) if !errors.is_empty()) {
            return Err(invalid());
        }
        let threads = match reply.data {
            Nullable::Present(data) => match data.repository {
                Nullable::Present(repository) => match repository.pull_request {
                    Nullable::Present(pull) => match pull.review_threads {
                        Nullable::Present(threads) => threads,
                        Nullable::Absent | Nullable::Null => return Err(invalid()),
                    },
                    Nullable::Absent | Nullable::Null => return Err(invalid()),
                },
                Nullable::Absent | Nullable::Null => return Err(invalid()),
            },
            Nullable::Absent | Nullable::Null => return Err(invalid()),
        };
        total += threads.nodes.iter().filter(|t| !t.is_resolved).count();
        if !threads.page_info.has_next_page {
            return Ok(total);
        }
        let next = match threads.page_info.end_cursor {
            Nullable::Present(next) if !next.is_empty() && next != cursor => next,
            Nullable::Present(_) | Nullable::Absent | Nullable::Null => return Err(invalid()),
        };
        cursor = next;
    }
    Err(invalid())
}

/// Ask Copilot for a review of the pull request: the one POST the gate
/// makes. A refusal is GitHub's own: a failed call whose stderr carries
/// gh's status line for a 4xx reply (`refused_by_github`). Any other
/// failure, a transport failure (`error connecting to <host>`, recorded
/// from gh 2.103.3), a 5xx or a call that could not be made, may or may
/// not have reached GitHub, so it is the read's failure and the request's
/// claim stands for the confirmation.
pub(crate) fn request_review(gh: &Gh, repo: &str, pr: u64) -> Read<Acted> {
    let path = format!("repos/{repo}/pulls/{pr}/requested_reviewers");
    let reviewer = format!("reviewers[]={COPILOT_REVIEWER}[bot]");
    match gh.act(
        Endpoint::RequestReview,
        &["api", &path, "--method", "POST", "-f", &reviewer],
    )? {
        Acted::Refused { detail, .. } if !refused_by_github(&detail) => Err(Cause::ReadFailed {
            endpoint: Endpoint::RequestReview,
            detail,
        }),
        acted => Ok(acted),
    }
}

/// GitHub exposes the standing Copilot request as a GraphQL Bot. The REST
/// reviewer list hides it, and REST DELETE refuses its login. Use GitHub
/// CLI's documented `--remove-reviewer @copilot` to clear only that request.
pub(crate) fn remove_standing_request(gh: &Gh, repo: &str, pr: u64) -> Read<Option<Acted>> {
    let endpoint = Endpoint::ReviewRequests;
    let invalid = || Cause::ResponseInvalid(endpoint);
    let (owner, name) = repo.split_once('/').ok_or_else(invalid)?;
    let args = [
        "api",
        "graphql",
        "-f",
        "query=query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviewRequests(first: 100) { nodes { requestedReviewer { __typename ... on Bot { login } } } } } } }",
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
        "-F",
        &format!("number={pr}"),
    ];
    let bytes = gh.call(endpoint, &args)?.printed(endpoint)?;
    let reply: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let requests = reply
        .pointer("/data/repository/pullRequest/reviewRequests/nodes")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if !requests.iter().any(|request| {
        let reviewer = &request["requestedReviewer"];
        reviewer["__typename"] == "Bot" && reviewer["login"] == COPILOT_REVIEWER
    }) {
        return Ok(None);
    }
    gh.act(
        Endpoint::RemoveReviewRequest,
        &[
            "pr",
            "edit",
            &pr.to_string(),
            "--repo",
            repo,
            "--remove-reviewer",
            "@copilot",
        ],
    )
    .map(Some)
}

/// Mark an open draft ready for review: GitHub exposes the transition
/// through GraphQL alone, which `gh pr ready` sends.
pub(crate) fn mark_ready(gh: &Gh, repo: &str, pr: u64) -> Read<Acted> {
    let number = pr.to_string();
    gh.act(Endpoint::Ready, &["pr", "ready", &number, "--repo", repo])
}

/// The verdict rule over the view, with Copilot's latest review on the head
/// put in place of its `latestReviews` row: an approval is the aggregate
/// `APPROVED`, or, with no aggregate, an approving latest review and no
/// standing `CHANGES_REQUESTED`; an aggregate verdict a re-pointed Copilot
/// review carried falls to `REVIEW_REQUIRED`. A reviewer is engaged by any
/// formal latest review that is not the author's, so a reviewer who
/// commented is never read as silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub decision: String,
    pub approvals: usize,
    pub changes_requested: usize,
    /// Non-author reviewers whose latest review is a formal state.
    pub engaged: usize,
    pub approved: bool,
}

pub(crate) fn judge(view: &View, copilot: Option<&CopilotReviews>) -> Judged {
    let mut decision = view.decision.clone();
    let mut latest: Vec<(String, String)> = view
        .latest
        .iter()
        .map(|row| (row.author.login.clone(), row.state.clone()))
        .collect();
    if let Some(copilot) = copilot {
        let current = copilot
            .latest
            .as_ref()
            .map_or("COMMENTED", |review| review.state.as_str());
        let removed = matches!(decision.as_str(), "APPROVED" | "CHANGES_REQUESTED")
            && latest.iter().any(|(login, state)| {
                login == COPILOT_REVIEWER && *state == decision && state != current
            });
        for (login, state) in &mut latest {
            if login == COPILOT_REVIEWER {
                *state = current.to_owned();
            }
        }
        if removed {
            decision = "REVIEW_REQUIRED".to_owned();
        }
    }
    let count = |word: &str| latest.iter().filter(|(_, state)| state == word).count();
    let approvals = count("APPROVED");
    let changes_requested = count("CHANGES_REQUESTED");
    let engaged = latest
        .iter()
        .filter(|(login, state)| {
            *login != view.author
                && matches!(
                    state.as_str(),
                    "APPROVED" | "CHANGES_REQUESTED" | "COMMENTED"
                )
        })
        .count();
    let approved =
        decision == "APPROVED" || (decision.is_empty() && approvals > 0 && changes_requested == 0);
    Judged {
        decision,
        approvals,
        changes_requested,
        engaged,
        approved,
    }
}

/// Whether the view's `latestReviews` carries a Copilot row in a formal
/// state: the condition under which the reviews and timeline are read for
/// the head rule.
pub(crate) fn copilot_reviewed(view: &View) -> bool {
    view.latest.iter().any(|row| {
        row.author.login == COPILOT_REVIEWER
            && matches!(
                row.state.as_str(),
                "APPROVED" | "CHANGES_REQUESTED" | "COMMENTED"
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::wire::{Actor, Object};

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "this test exercises the host runner's real deadline with a blocked descendant"
    )]
    fn quick_classifier_deadline_stops_descendants_and_removes_scratch() {
        use std::io::{BufRead, BufReader, Read};
        use std::os::unix::net::UnixListener;

        use agent_runtime::clock::{Clock, SystemClock};

        let fixture = tempfile::tempdir().unwrap();
        let socket = fixture.path().join("ready");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        // The child reports that it has reached the blocked read. A closed
        // socket after the deadline proves the descendant stopped.
        let child = r#"
import os, socket, sys
with socket.socket(socket.AF_UNIX) as peer:
    peer.settimeout(10)
    peer.connect(sys.argv[1])
    peer.sendall(os.fsencode(sys.argv[2]) + b"\n")
    peer.recv(1)
"#;
        let answer = run_quick_classifier(
            Path::new("/bin/sh"),
            fixture.path(),
            &[
                "-c",
                r#"scratch=$(mktemp -d "$TMPDIR/proof.XXXXXXXXXX") && python3 -I -c "$1" "$2" "$scratch"
exit $?"#,
                "quick-classifier-fixture",
                child,
                socket.to_str().unwrap(),
            ],
            &std::env::var_os("PATH").unwrap(),
            SystemClock.now() + Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(answer.reason, "classifier-deadline");

        let (peer, _) = listener
            .accept()
            .expect("descendant reached the blocked read");
        peer.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut peer = BufReader::new(peer);
        let mut scratch = String::new();
        assert!(peer.read_line(&mut scratch).unwrap() > 0);
        let stopped = matches!(peer.read(&mut [0]), Ok(0));
        let scratch = Path::new(scratch.trim_end()).parent().unwrap();
        let removed = matches!(
            std::fs::metadata(scratch),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        );
        drop(peer);
        assert_eq!((stopped, removed), (true, true));
    }

    fn event(kind: &str, fields: Value) -> TimelineEvent {
        let fields: Object = serde_json::from_value(fields).unwrap();
        TimelineEvent {
            event: kind.to_owned(),
            fields,
        }
    }

    /// The arrival time binds a review to the delivered head: the latest
    /// matching force push wins over the committed event, and a timeline
    /// naming neither gives no bound.
    #[test]
    fn the_head_arrives_by_its_latest_force_push_else_its_commit() {
        let head = "737bce791577e140436490e0fed5751bb5144a61";
        let events = vec![
            event(
                "committed",
                serde_json::json!({"sha": head, "committer": {"date": "2026-01-01T00:00:00Z"}}),
            ),
            event(
                "head_ref_force_pushed",
                serde_json::json!({"commit_id": head, "created_at": "2026-01-02T00:00:00Z"}),
            ),
            event(
                "head_ref_force_pushed",
                serde_json::json!({"commit_id": head, "created_at": "2026-01-03T00:00:00Z"}),
            ),
            event(
                "head_ref_force_pushed",
                serde_json::json!({"commit_id": "other", "created_at": "2026-01-09T00:00:00Z"}),
            ),
        ];
        assert_eq!(arrival(&events, head).unwrap(), "2026-01-03T00:00:00Z");
        assert_eq!(arrival(&events[..1], head).unwrap(), "2026-01-01T00:00:00Z");
        assert_eq!(arrival(&[], head).unwrap(), "");
        let bad = vec![event(
            "head_ref_force_pushed",
            serde_json::json!({"commit_id": head, "created_at": 7}),
        )];
        assert!(matches!(
            arrival(&bad, head),
            Err(Cause::ResponseInvalid(Endpoint::Timeline))
        ));
    }

    fn view_with(decision: &str, latest: &[(&str, &str)]) -> View {
        View {
            head: "737bce791577e140436490e0fed5751bb5144a61".into(),
            base: "main".into(),
            state: PullRequestState::Open,
            draft: false,
            decision: decision.into(),
            latest: latest
                .iter()
                .map(|(login, state)| LatestReview {
                    author: Actor {
                        login: (*login).to_owned(),
                    },
                    state: (*state).to_owned(),
                })
                .collect(),
            author: "lane-app".into(),
        }
    }

    /// A re-pointed Copilot approval loses its verdict and the aggregate it
    /// carried; a fresh one keeps both; the author's own comment is not
    /// engagement.
    #[test]
    fn a_repointed_copilot_review_carries_no_verdict() {
        let stale = CopilotReviews {
            latest: None,
            any_non_error: false,
            requested_at: None,
        };
        let judged = judge(
            &view_with("APPROVED", &[(COPILOT_REVIEWER, "APPROVED")]),
            Some(&stale),
        );
        assert_eq!(judged.decision, "REVIEW_REQUIRED");
        assert!(!judged.approved);
        assert_eq!(judged.engaged, 1);
        let fresh = CopilotReviews {
            latest: Some(CopilotReview {
                id: 1,
                state: "APPROVED".into(),
                submitted_at: "2026-01-01T00:00:00Z".into(),
                error: false,
                no_files: false,
            }),
            any_non_error: true,
            requested_at: None,
        };
        let judged = judge(
            &view_with("APPROVED", &[(COPILOT_REVIEWER, "APPROVED")]),
            Some(&fresh),
        );
        assert!(judged.approved);
        let judged = judge(&view_with("", &[("lane-app", "COMMENTED")]), None);
        assert_eq!(judged.engaged, 0);
        assert!(!judged.approved);
        let judged = judge(
            &view_with(
                "",
                &[("colleague", "APPROVED"), ("other", "CHANGES_REQUESTED")],
            ),
            None,
        );
        assert!(!judged.approved);
        assert_eq!(judged.changes_requested, 1);
    }

    /// The class line the classifier prints on an unmeasured range, read
    /// back as the refusal's reason, detail and blob finding.
    #[test]
    fn an_unmeasured_class_line_reads_its_cause_detail_and_blob_finding() {
        let (a, b) = ("a".repeat(40), "b".repeat(64));
        let compare = "detail=git could not compare 'x' with 'y' in '/c'";
        let line = |tail: &str| {
            format!(
                "class: class=standard measured=false cause=size-measurement-failed {compare}{tail}"
            )
        };
        let cases = [
            (String::new(), None),
            (
                "class: class=trivial measured=true cause=quick-files".into(),
                None,
            ),
            (
                "class: class=standard measured=false cause=unresolved-endpoint".into(),
                Some(("unresolved-endpoint", None, None)),
            ),
            (
                line(""),
                Some(("size-measurement-failed", Some(compare.to_owned()), None)),
            ),
            (
                line(&format!(" absent={a},{b}")),
                Some((
                    "size-measurement-failed",
                    Some(compare.to_owned()),
                    Some(Blobs::Absent(vec![a.clone(), b.clone()])),
                )),
            ),
            (
                line(" blob-probe=no-lazy-fetch-unsupported"),
                Some((
                    "size-measurement-failed",
                    Some(compare.to_owned()),
                    Some(Blobs::Unread("no-lazy-fetch-unsupported".into())),
                )),
            ),
            // A word that is not an object id leaves the detail whole.
            (
                line(" absent=HEAD"),
                Some((
                    "size-measurement-failed",
                    Some(format!("{compare} absent=HEAD")),
                    None,
                )),
            ),
        ];
        for (log, wanted) in cases {
            let wanted = wanted.map(|(reason, detail, blobs)| QuickUnread {
                reason: reason.into(),
                detail,
                blobs,
                recoverable: false,
                blob_fetch: None,
            });
            let log = format!("quick-proof: proved=false\n{log}\n");
            assert_eq!(unmeasured(&log), wanted, "{log}");
        }
    }
}
