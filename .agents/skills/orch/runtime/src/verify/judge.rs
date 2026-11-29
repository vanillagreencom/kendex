//! The classification stage: the verdict over the selected members.
//! `judge` is the judgement's one entry: it takes a validated, complete
//! `Evidence` by value and the caller and nothing else, runs the selection
//! stage and classifies its members. The state machine is in `classify`'s
//! doc comment.

use crate::ops::Verdict;

use super::evidence::{Association, Evidence, RunEvidence};
use super::selection::{
    AbsenceFacts, Member, Scope, Selection, by_workflow, current_execution, select,
};
use super::wire::{Outcome, RunConclusion};
use super::{Bucket, Caller, CheckReport, Source};

/// What one read set establishes.
pub(super) enum Judgement {
    Final {
        verdict: Verdict,
        reason: String,
        checks: Vec<CheckReport>,
    },
    Pending {
        reason: String,
        checks: Vec<CheckReport>,
    },
}

/// The judgement with the checks the selection set aside, which it
/// reports and never judges.
pub(super) struct Judged {
    pub(super) judgement: Judgement,
    pub(super) non_required: Vec<CheckReport>,
}

/// The judgement's entry: `Evidence → Selection → Classification`.
pub(super) fn judge(evidence: Evidence, caller: Caller) -> Judged {
    if let Some(required) = evidence
        .required()
        .filter(|req| caller == Caller::VerifyPr && !req.names_anything())
    {
        let facts = AbsenceFacts::of(&evidence, required);
        let judgement = if facts.no_ci()
            && evidence.check_runs().is_empty()
            && evidence.statuses().is_empty()
        {
            absent(facts)
        } else {
            Judgement::Final {
                verdict: Verdict::Pass,
                reason: "no required checks".to_owned(),
                checks: Vec::new(),
            }
        };
        return Judged {
            judgement,
            non_required: Vec::new(),
        };
    }
    let (selection, non_required) = select(&evidence, caller);
    Judged {
        judgement: classify(selection),
        non_required,
    }
}

/// The dispatches that make current-head work: only a substantive run
/// holds a settled failure open or supersedes it. The pull-request and
/// merge-queue events, plus the events of a head pushed to the base, whose
/// runs are `push` and `workflow_dispatch`: a repeated `workflow_dispatch`,
/// or a push of the same sha to another ref, makes a second run on the
/// pinned head.
const SUBSTANTIVE_EVENTS: [&str; 6] = [
    "pull_request",
    "pull_request_review",
    "pull_request_review_comment",
    "merge_group",
    "push",
    "workflow_dispatch",
];

fn substantive(run: &RunEvidence) -> bool {
    SUBSTANTIVE_EVENTS.contains(&run.event())
}

fn report(run: &RunEvidence, bucket: Bucket) -> CheckReport {
    CheckReport {
        name: run.file().to_owned(),
        source: Source::WorkflowRun,
        state: run.outcome().word().to_owned(),
        bucket,
    }
}

/// What the head's Actions runs say about a settled failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Correlation {
    /// A failing member's own run is unfinished, or a substantive run on
    /// the head is (of its own run's workflow, for a commit status); the
    /// failure is provisional.
    Active,
    /// No failure is a commit status, and every failure's workflow has a
    /// newer substantive execution that ended in success; the frozen
    /// failures will never update.
    Superseded,
    /// No such newer execution, the newest one did not succeed, or a
    /// failure cannot be attributed to a run.
    Terminal,
}

/// The correlation of settled failures with the head's runs: per
/// failure, over the scoped runs its `Replacements` admits, no run of its
/// own is `terminal`; its own run unfinished is `active`; any substantive
/// run in flight is `active`; else the newest substantive execution of its
/// workflow (a newer id, or a later attempt of an older run whose activity
/// postdates the failing run's) decides: none or not a success is
/// `terminal`, a success is `superseded`. Any `terminal` makes the set
/// terminal, else any `active` makes it active.
///
/// A failure's own run is the run its association names: the linked run
/// of a resolved association, or the held run an unresolved one links. An
/// unresolved association with no such run is `active` while a substantive
/// run is in flight, since a run the read could not find is no proof of an
/// external failure, and `terminal` otherwise. A member with no association
/// is `terminal`.
///
/// A commit status with its own run is replaced by no run: the combined
/// status already carries GitHub's latest status for its context, so a
/// newer run that published none leaves GitHub blocking on the failure.
/// It is `active` while its own run or a substantive run of its own run's
/// workflow, the one that can publish the context again, is unfinished,
/// and `terminal` otherwise; another workflow's run holds it nowhere.
fn correlate(failed: &[&Member], scoped: &[&RunEvidence]) -> Correlation {
    let mut active = false;
    for member in failed {
        let runs: Vec<&RunEvidence> = scoped
            .iter()
            .filter(|r| member.replacements.admits(r.event()))
            .copied()
            .collect();
        let head_in_flight = runs
            .iter()
            .any(|r| substantive(r) && r.outcome().unfinished());
        let (own_id, unresolved) = match member.association {
            Association::Run(id) => (Some(id), false),
            Association::Unresolved { linked } => (linked, true),
            Association::None => (None, false),
        };
        let Some(own) = own_id.and_then(|id| runs.iter().find(|r| r.id() == id)) else {
            if unresolved && head_in_flight {
                active = true;
                continue;
            }
            return Correlation::Terminal;
        };
        if member.report.source == Source::CommitStatus {
            let publisher_in_flight = runs.iter().any(|r| {
                substantive(r) && r.workflow_id() == own.workflow_id() && r.outcome().unfinished()
            });
            if own.outcome().unfinished() || publisher_in_flight {
                active = true;
                continue;
            }
            return Correlation::Terminal;
        }
        if own.outcome().unfinished() || head_in_flight {
            active = true;
            continue;
        }
        let newer: Vec<&RunEvidence> = runs
            .iter()
            .filter(|r| {
                substantive(r)
                    && r.workflow_id() == own.workflow_id()
                    && (r.id() > own.id() || (r.attempt() > 1 && r.updated_at() > own.updated_at()))
            })
            .copied()
            .collect();
        match current_execution(&newer).map(|r| r.outcome()) {
            Some(Outcome::Concluded(RunConclusion::Success)) => {}
            Some(Outcome::Concluded(_) | Outcome::Unfinished(_)) | None => {
                return Correlation::Terminal;
            }
        }
    }
    if active {
        Correlation::Active
    } else {
        Correlation::Superseded
    }
}

/// The verdict over the selected members of one read set; the first step
/// that holds decides:
///
/// 1. Nothing is considered: the absence probe under `required_only`
///    (`none` or `checks-unregistered`), else `checks-unregistered`.
/// 2. Any considered member is unfinished (queued, in flight, a stale
///    aggregate held `expected`, or a required context or workflow no
///    member reports): `pending checks-pending`.
/// 3. Any considered member failed: the failures are correlated with the
///    selected runs (`correlate`). `active`: `pending failed-run-active`,
///    the failures reported `expected`, pending. `superseded`: the
///    failures are removed and the survivors go on. `terminal`: `complete
///    fail`.
/// 4. No survivor counts as passed: a skipped check counts only under the
///    `required_only` flag, so a skipped-only result is `pending
///    skipped-only` and one whose every member was superseded `pending
///    checks-superseded`: neither is a pass, and the wait times out.
/// 5. With every check counting, a selected run still in flight is
///    `pending actions-run-active`, and the current execution of
///    any workflow, non-skipped runs preferred, concluded outside
///    `success`, `neutral` and `skipped` is `complete fail`. A known
///    required set names every blocking context, so an optional workflow
///    never postpones its pass.
/// 6. `complete pass`.
pub(super) fn classify(selection: Selection<'_>) -> Judgement {
    let Selection {
        members,
        runs,
        scope,
        required_only,
        absence,
        ..
    } = selection;
    if members.is_empty() {
        return match absence {
            Some(facts) => absent(facts),
            None => Judgement::Pending {
                reason: "checks-unregistered".to_owned(),
                checks: Vec::new(),
            },
        };
    }

    let reports = |members: &[&Member]| -> Vec<CheckReport> {
        members.iter().map(|m| m.report.clone()).collect()
    };
    let named = |members: &[&Member]| {
        members
            .iter()
            .map(|m| format!("{}={}", m.report.name, m.report.state))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let of = |bucket: Bucket| -> Vec<&Member> {
        members.iter().filter(|m| m.bucket() == bucket).collect()
    };
    let all: Vec<&Member> = members.iter().collect();

    let pending = of(Bucket::Pending);
    if !pending.is_empty() {
        return Judgement::Pending {
            reason: format!("checks-pending {}", named(&pending)),
            checks: reports(&all),
        };
    }
    let failed = of(Bucket::Fail);
    let mut survivors = all.clone();
    if !failed.is_empty() {
        match correlate(&failed, &runs) {
            Correlation::Active => {
                let held: Vec<CheckReport> = all
                    .iter()
                    .map(|m| {
                        if m.bucket() == Bucket::Fail {
                            CheckReport {
                                state: "expected".to_owned(),
                                bucket: Bucket::Pending,
                                ..m.report.clone()
                            }
                        } else {
                            m.report.clone()
                        }
                    })
                    .collect();
                return Judgement::Pending {
                    reason: format!("failed-run-active {}", named(&failed)),
                    checks: held,
                };
            }
            Correlation::Superseded => {
                survivors.retain(|m| m.bucket() != Bucket::Fail);
            }
            Correlation::Terminal => {
                return Judgement::Final {
                    verdict: Verdict::Fail,
                    reason: format!("fail: {}", named(&failed)),
                    checks: reports(&all),
                };
            }
        }
    }
    let counted: Vec<&Member> = survivors
        .iter()
        .filter(|m| m.bucket().counts_as_passed(required_only))
        .copied()
        .collect();
    if counted.is_empty() {
        return if survivors.is_empty() {
            Judgement::Pending {
                reason: format!("checks-superseded {}", named(&failed)),
                checks: Vec::new(),
            }
        } else {
            Judgement::Pending {
                reason: format!("skipped-only {}", named(&survivors)),
                checks: reports(&survivors),
            }
        };
    }
    let mut checks = reports(&survivors);
    match scope {
        Scope::RequiredSet => {}
        Scope::AllChecks => {
            if let Some(active) = runs.iter().find(|r| r.outcome().unfinished()) {
                return Judgement::Pending {
                    reason: format!("actions-run-active id={}", active.id()),
                    checks,
                };
            }
            let failed_runs: Vec<CheckReport> = by_workflow(&runs)
                .values()
                .filter_map(|group| {
                    // A workflow that ran once skipped and once for real is
                    // judged by its real runs.
                    let ran: Vec<&RunEvidence> = group
                        .iter()
                        .filter(|r| r.outcome() != Outcome::Concluded(RunConclusion::Skipped))
                        .copied()
                        .collect();
                    current_execution(if ran.is_empty() { group } else { &ran })
                })
                .filter(|r| r.outcome().run_bucket() == Bucket::Fail)
                .map(|r| report(r, Bucket::Fail))
                .collect();
            if !failed_runs.is_empty() {
                let reason = failed_runs
                    .iter()
                    .map(|c| format!("{}={}", c.name, c.state))
                    .collect::<Vec<_>>()
                    .join(" ");
                checks.extend(failed_runs);
                return Judgement::Final {
                    verdict: Verdict::Fail,
                    reason: format!("fail: {reason}"),
                    checks,
                };
            }
        }
    }
    Judgement::Final {
        verdict: Verdict::Pass,
        reason: format!("pass: {}", named(&counted)),
        checks,
    }
}

/// No check on the head and no required set: `none` needs every probe
/// affirmative, the workflows read to its last page. Anything else says CI
/// exists and has not registered, which is not final.
fn absent(facts: AbsenceFacts) -> Judgement {
    let AbsenceFacts {
        active_workflows,
        gating_rules,
        protected,
        runs,
    } = facts;
    let described = format!(
        "active_workflows={active_workflows} gating_rules={gating_rules} protected={protected} runs={runs} checks=0"
    );
    if facts.no_ci() {
        return Judgement::Final {
            verdict: Verdict::None,
            reason: format!("no CI configured: {described}"),
            checks: Vec::new(),
        };
    }
    Judgement::Pending {
        reason: format!("checks-unregistered {described}"),
        checks: Vec::new(),
    }
}
