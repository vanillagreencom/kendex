//! Validation proof coverage under the project declaration.

use serde::{Deserialize, Serialize};

use crate::settings::ValidateSettings;
use crate::state::{Exception, Proof, Stage, StageKind, StageOutcome, ValidateMode};
use crate::validate::files::is_ci_only;
use crate::validate::{ci_declined, selector_inputs};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Need {
    Round,
    Submit,
    Restack,
    Recovery,
}

impl Need {
    /// The need's word.
    pub fn word(self) -> &'static str {
        match self {
            Need::Round => "round",
            Need::Submit => "submit",
            Need::Restack => "restack",
            Need::Recovery => "recovery",
        }
    }
}

/// The project's declaration as the reader admits rows by it: the whole
/// battery's command, the range command where declared, whether a CI
/// context is declared, and the finding prefix every row must have run
/// with. A row that ran another command text than the declaration's for
/// its mode proves nothing under this declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub cmd: String,
    pub range_cmd: Option<String>,
    pub docs_cmd: Option<String>,
    selector_cmd: Option<String>,
    pub ci_declared: bool,
    pub finding_prefix: String,
}

impl Declaration {
    /// The declaration the settings reader holds.
    pub fn of(settings: &ValidateSettings) -> Declaration {
        Declaration {
            cmd: settings.cmd.clone().unwrap_or_default(),
            range_cmd: settings.range_cmd.clone(),
            docs_cmd: settings
                .selection_cmd
                .clone()
                .or_else(|| crate::validate::text_cmd(settings)),
            selector_cmd: settings.selection_cmd.clone(),
            ci_declared: settings.ci_context.is_some(),
            finding_prefix: settings.finding_prefix.clone().unwrap_or_default(),
        }
    }

    /// The declared local command that can prove this need from this row,
    /// reached as `reach`.
    fn admitted(&self, need: Need, proof: &Proof, reach: Reach) -> Option<&str> {
        match proof.mode {
            ValidateMode::Full => Some(self.cmd.as_str()),
            ValidateMode::Docs => self.docs_cmd.as_deref(),
            ValidateMode::Range => {
                // Under a declared CI context, publication waits for required
                // CI. A range row stands in only at the snapshot its own run
                // validated, where that run recorded that required CI
                // declined the snapshot; the decline says nothing about a
                // tree the row reaches across a restack.
                let local = match need {
                    Need::Round | Need::Recovery => true,
                    Need::Submit | Need::Restack => {
                        !self.ci_declared
                            || (reach == Reach::Own
                                && proof.ci_fallback.as_deref().is_some_and(ci_declined))
                    }
                };
                self.range_cmd.as_deref().filter(|_| local)
            }
            ValidateMode::Ci => None,
        }
    }

    /// Whether the stage is a pass of its own command that this declaration
    /// admits as proof for `need`, reached as `reach`: the one admission the
    /// reader and the restack check read.
    fn proves(&self, stage: &Stage, need: Need, reach: Reach, excused: &[&Stage]) -> bool {
        own_pass(stage, self, excused)
            && stage
                .proof
                .as_ref()
                .is_some_and(|p| self.admitted(need, p, reach) == Some(p.cmd.as_str()))
    }

    pub(super) fn admits_conflict(&self, proof: &Proof, coverage: ConflictCoverage) -> bool {
        let command = match (coverage, proof.mode) {
            (ConflictCoverage::QueuedRange, _) => self.range_cmd.as_deref().filter(|_| {
                is_conflict_range(proof) && self.ci_declared && self.selector_cmd.is_none()
            }),
            (_, ValidateMode::Ci) => self
                .selector_cmd
                .as_deref()
                .filter(|_| self.ci_declared && !is_conflict_range(proof)),
            (ConflictCoverage::Exact, _) if self.gates_publication() => {
                self.admitted(Need::Submit, proof, Reach::Own)
            }
            (ConflictCoverage::Exact, _) => self.admitted(Need::Round, proof, Reach::Own),
            (ConflictCoverage::Restacked, _) => self.admitted(Need::Restack, proof, Reach::Carried),
        };
        command == Some(proof.cmd.as_str()) && proof.finding_prefix == self.finding_prefix
    }

    /// Whether a branch publication under this declaration sends only a
    /// tree the admitted worker's result or a complete proof authorizes:
    /// both a selector and a CI context are declared.
    pub fn gates_publication(&self) -> bool {
        self.ci_declared && self.selector_cmd.is_some()
    }

    fn selected_comparison<'a>(&self, proof: &'a Proof) -> Option<&'a str> {
        proof.class_base.as_deref().filter(|from| {
            proof.scoped
                && self.selector_cmd.as_deref() == Some(proof.cmd.as_str())
                && proof.finding_prefix == self.finding_prefix
                && (proof.base.is_empty() || proof.base == *from)
        })
    }

    /// A conflict selector proves only the candidate it compared with its pinned base.
    pub(super) fn exact_conflict_selection(
        &self,
        stage: &Stage,
        stages: &[Stage],
        (head, tree, base): (&str, &str, &str),
    ) -> bool {
        self.gates_publication()
            && admitted_worker_pass(stage).is_some_and(|proof| {
                proof.head == head
                    && proof.tree == tree
                    && proof.base == base
                    && self.selected_comparison(proof) == Some(base)
            })
            && !contrary_conflict_run(stages, tree, stage.start)
    }

    /// An unread selector can leave a complete local proof under the ordinary rules.
    pub(super) fn complete_conflict_fallback(
        &self,
        stage: &Stage,
        stages: &[Stage],
        (head, tree, base): (&str, &str, &str),
    ) -> bool {
        self.gates_publication()
            && admitted_worker_pass(stage).is_some()
            && self.proves(stage, Need::Submit, Reach::Own, &[])
            && row_of((0, stage)).is_some_and(|row| {
                row.head == head
                    && row.tree == tree
                    && (whole(&row) || partial_base(&row) == Some(base))
                    && !voided(stages, tree, &row, &[])
            })
    }

    /// The narrowest mode the declaration names: what a `missing` answer
    /// lacks.
    fn narrowest(&self) -> ValidateMode {
        if self.ci_declared {
            ValidateMode::Ci
        } else if self.range_cmd.is_some() {
            ValidateMode::Range
        } else {
            ValidateMode::Full
        }
    }
}

/// How a row reaches the tree a need asks about: at the snapshot its own run
/// validated, or carried there across a recorded restack skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Own,
    Carried,
}

/// The read: the need, the tree it asks about, the head that tree is
/// committed at (a restack reads its recorded skip by it), the base the
/// need judges from (a row over exactly that base covers it without a
/// further read), and the round whose rows alone a recovery reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadProof {
    pub need: Need,
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<String>,
    /// Publication requires a round closed `pass-excused`. A round read
    /// naming its open round admits only its selected ended run at HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception: Option<Exception>,
}

/// A recorded restack skip binds the restacked head to the run's head.
/// Conflict reuse also binds the published base and the run directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestackSkip {
    pub head: String,
    pub validated_head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<ConflictSkip>,
}

impl RestackSkip {
    pub(crate) fn serves(&self, need: Need) -> bool {
        need == Need::Restack || (need == Need::Submit && self.conflict.is_some())
    }
}

/// The candidate publication proved this exact base and bound a real run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConflictSkip {
    pub base: String,
    pub run_dir: String,
}

pub struct RestackEvidence<'a> {
    pub skip: RestackSkip,
    /// The validated head's unique merge base with the landing base.
    pub previous_base: &'a dyn Fn() -> Option<String>,
    pub matches_tree: &'a dyn Fn(&str) -> bool,
}

/// The reader's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Complete,
    Pending,
    Missing,
}

/// One row of the answer: the stage's identity and the proof facts the
/// verdict rests on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    pub run_dir: String,
    pub tree: String,
    pub head: String,
    pub mode: ValidateMode,
    /// Written only on a publication answer that rests on the admitted
    /// worker's result (`worker_result`): what lets a pending answer
    /// authorize publication (`ProofRead::authorizes_publication`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_pass: bool,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_base: Option<String>,
    pub selection: String,
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    /// The exception a failed run proves its tree under, printed on its row
    /// as `by`, `id` and `excused`.
    #[serde(flatten)]
    pub exception: Option<Exception>,
    /// The stage's place in `stages[]`: the order of two rows started in
    /// the same second.
    #[serde(skip)]
    pub index: usize,
}

/// What a `missing` answer lacks: a pass at the tree in the mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lacks {
    pub tree: String,
    pub mode: ValidateMode,
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRead {
    pub need: Need,
    pub tree: String,
    pub proof: Verdict,
    /// The rows the verdict rests on: the chain that proves the tree, the
    /// pending `ci` row, or none.
    pub rows: Vec<ProofRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacks: Option<Lacks>,
    /// The recorded skip the rows were read through, where the restack's
    /// head has one and the proof is its validated run's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<RestackSkip>,
}

impl ProofRead {
    /// Whether the answer lets a declaration that gates publication send
    /// its tree: a complete proof, or the admitted worker's result. A
    /// CI-only row leaves required CI pending and authorizes nothing.
    pub fn authorizes_publication(&self) -> bool {
        match self.proof {
            Verdict::Complete => true,
            Verdict::Pending => self.rows.first().is_some_and(|row| row.worker_pass),
            Verdict::Missing => false,
        }
    }
}

/// A row's proof facts, or `None` where the stage is not a proof row at
/// all: not a validate stage, or one with no proof recorded.
fn row_of((index, stage): (usize, &Stage)) -> Option<ProofRow> {
    let proof = stage.proof.as_ref()?;
    if stage.kind != StageKind::Validate {
        return None;
    }
    Some(ProofRow {
        round_id: stage.round_id.clone(),
        run_dir: stage.run_dir.clone().unwrap_or_default(),
        tree: proof.tree.clone(),
        head: proof.head.clone(),
        mode: proof.mode,
        worker_pass: false,
        base: proof.base.clone(),
        class_base: proof.class_base.clone(),
        selection: proof.selection.clone(),
        start: stage.start,
        end: stage.end,
        exception: None,
        index,
    })
}

/// An open round admits only its selected ended failure, under the begun
/// exception and at the current committed tree. Publication still needs
/// the round's recorded close.
fn excused_runs<'a>(stages: &'a [Stage], r: &ReadProof, current: Option<&str>) -> Vec<&'a Stage> {
    let Some(exception) = r.exception.as_ref() else {
        return Vec::new();
    };
    let rounds: Vec<_> = stages
        .iter()
        .filter(|s| {
            s.kind != StageKind::Validate
                && s.outcome == Some(StageOutcome::PassExcused)
                && s.exception.as_ref() == Some(exception)
        })
        .filter_map(|s| s.round_id.as_deref())
        .collect();
    let begun = (r.need == Need::Round && current == Some(r.tree.as_str()))
        .then_some(r.round.as_deref())
        .flatten()
        .filter(|round| {
            stages.iter().any(|s| {
                s.kind != StageKind::Validate
                    && s.round_id.as_deref() == Some(round)
                    && s.end.is_none()
                    && s.exception.as_ref() == Some(exception)
            })
        });
    let selected = begun.and_then(|round| {
        stages
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.kind == StageKind::Validate
                    && s.round_id.as_deref() == Some(round)
                    && s.run_dir.is_some()
            })
            .max_by_key(|(index, s)| (s.start, *index))
            .map(|(_, s)| s)
    });
    stages
        .iter()
        .filter(|s| {
            s.kind == StageKind::Validate
                && s.end.is_some()
                && s.outcome == Some(StageOutcome::Fail)
                && (s.round_id.as_deref().is_some_and(|r| rounds.contains(&r))
                    || (selected.is_some_and(|selected| std::ptr::eq(selected, *s))
                        && s.proof.as_ref().is_some_and(|p| p.tree == r.tree)))
        })
        .collect()
}

fn excused(s: &Stage, runs: &[&Stage]) -> bool {
    runs.iter().any(|run| std::ptr::eq(*run, s))
}

/// A failed or unfinished local command, including a scoped CI run,
/// provides contrary evidence for the tree.
pub(super) fn unpassed_at(tree: &str, s: &Stage, excused_rounds: &[&Stage]) -> bool {
    s.kind == StageKind::Validate
        && s.proof
            .as_ref()
            .is_some_and(|p| p.tree == tree && !is_ci_only(p.mode, p.scoped) && p.reused.is_none())
        && (s.end.is_none() || s.outcome != Some(StageOutcome::Pass))
        && !excused(s, excused_rounds)
}

/// A later start must rerun the same inputs to settle contrary evidence.
/// Starts in the same second do not establish which run came first.
pub(super) fn contrary_conflict_run(stages: &[Stage], tree: &str, start: u64) -> bool {
    stages.iter().any(|run| {
        starts_at_or_after(run.start, start)
            && unpassed_at(tree, run, &[])
            && run.proof.as_ref().is_some_and(|inputs| {
                !stages.iter().any(|retry| {
                    retry.start > run.start
                        && retry.kind == StageKind::Validate
                        && retry.end.is_some()
                        && retry.outcome == Some(StageOutcome::Pass)
                        && retry.proof.as_ref().is_some_and(|proof| {
                            proof.reused.is_none()
                                && proof.tree == inputs.tree
                                && proof.mode == inputs.mode
                                && proof.scoped == inputs.scoped
                                && proof.ci_event == inputs.ci_event
                                && proof.paths_hash == inputs.paths_hash
                                && selector_inputs(
                                    proof,
                                    (&inputs.base, inputs.class_base.as_deref()),
                                    (&inputs.class, inputs.docs_only),
                                    (&inputs.cmd, &inputs.finding_prefix),
                                )
                        })
                })
            })
    })
}

/// A row at the tree that did not pass and started no earlier than the
/// pass voids it: within one start second the records cannot prove which
/// came first.
fn voided(stages: &[Stage], tree: &str, pass: &ProofRow, excused_rounds: &[&Stage]) -> bool {
    stages
        .iter()
        .any(|s| unpassed_at(tree, s, excused_rounds) && starts_at_or_after(s.start, pass.start))
}

/// Find the worker's previous exact-tree selector pass for matching inputs.
pub(crate) fn scoped_pass(
    stages: &[Stage],
    tree: &str,
    eligible: impl Fn(&Stage) -> bool,
) -> Option<String> {
    stages
        .iter()
        .enumerate()
        .filter(|(_, stage)| {
            stage.kind == StageKind::Validate
                && stage.end.is_some()
                && stage.outcome == Some(StageOutcome::Pass)
                && stage.run_dir.is_some()
                && stage.proof.as_ref().is_some_and(|proof| {
                    proof.mode == ValidateMode::Ci
                        && proof.scoped
                        && proof.tree == tree
                        && proof.reused.is_none()
                })
                && eligible(stage)
        })
        .filter_map(row_of)
        .filter(|row| !voided(stages, tree, row, &[]))
        .max_by_key(|row| (row.start, row.index))
        .map(|row| row.run_dir)
}

pub(super) fn starts_at_or_after(start: u64, pass_start: u64) -> bool {
    start >= pass_start
}

fn admitted_worker_pass(stage: &Stage) -> Option<&Proof> {
    let proof = stage.proof.as_ref()?;
    (stage.kind == StageKind::Validate
        && stage.round_id.is_some()
        && stage.end.is_some()
        && stage.outcome == Some(StageOutcome::Pass)
        && proof.reused.is_none()
        && proof.caller != crate::validate::FINAL_PUBLICATION)
        .then_some(proof)
}

/// An admitted worker deferred its checks to the required merge group.
pub(crate) fn queue_deferral(stage: &Stage) -> Option<(&Proof, &str)> {
    let proof = admitted_worker_pass(stage)?;
    let base = proof.queue_deferred.as_deref()?;
    (proof.mode == ValidateMode::Ci
        && !proof.scoped
        && proof.ci_event.as_deref() == Some("merge_group"))
    .then_some((proof, base))
}

/// Read the run that deferred this branch delta, unless a later local
/// failure or unfinished run superseded it at either snapshot.
pub(crate) fn queue_deferral_run(
    stages: &[Stage],
    tree: &str,
    mut matches: impl FnMut(&Proof, &str) -> crate::error::Result<bool>,
) -> crate::error::Result<Option<String>> {
    for (index, stage) in stages.iter().enumerate().rev() {
        let Some((proof, base)) = queue_deferral(stage) else {
            continue;
        };
        if let Some(row) = row_of((index, stage))
            && !voided(stages, &row.tree, &row, &[])
            && !voided(stages, tree, &row, &[])
            && matches(proof, base)?
        {
            return Ok(Some(row.run_dir));
        }
    }
    Ok(None)
}

/// The admitted worker's result that authorizes publishing `tree` judged
/// from `base`. A narrower comparison needs earlier proof of its tree.
///
/// Only the controller's admission records a round on a validate stage: a
/// run imported from its directory records none, and the worker can write
/// that directory.
fn worker_result(reader: &mut Reader<'_, '_>, request: &ReadProof) -> Option<Vec<ProofRow>> {
    let base = request.base.as_deref().filter(|base| !base.is_empty())?;
    if request.tree.is_empty() {
        return None;
    }
    let stages = reader.stages;
    let mut rows: Vec<_> = stages
        .iter()
        .enumerate()
        .filter_map(|(index, stage)| {
            let proof = admitted_worker_pass(stage)?;
            let selected = reader.declaration.selected_comparison(proof);
            let comparisons = [selected, proof.queue_deferred.as_deref()];
            let mut row = row_of((index, stage))?;
            row.worker_pass = true;
            (comparisons != [None, None]).then_some((row, comparisons))
        })
        .collect();
    rows.sort_unstable_by_key(|(row, comparisons)| {
        std::cmp::Reverse((comparisons.contains(&Some(base)), row.start, row.index))
    });

    fn chain(
        reader: &mut Reader<'_, '_>,
        rows: &[(ProofRow, [Option<&str>; 2])],
        (tree, head): (&str, Option<&str>),
        base: &str,
        before: Option<(u64, usize)>,
    ) -> Option<Vec<ProofRow>> {
        for (row, comparisons) in rows {
            if row.tree != tree || !earlier(row, before) || voided(reader.stages, tree, row, &[]) {
                continue;
            }
            if comparisons.contains(&Some(base)) {
                return Some(vec![row.clone()]);
            }
            for from in comparisons.iter().copied().flatten() {
                let Some(tree) = reader.compared_tree(from, head) else {
                    continue;
                };
                let before = Some((row.start, row.index));
                let coverage = Coverage::Direct(before);
                let mut seen = vec![tree.clone()];
                let complete = reader.covers(&tree, Some(from), Some(base), coverage, &mut seen);
                if let Some(mut prior) = complete.or_else(|| {
                    let snapshot = (tree.as_str(), Some(from));
                    chain(reader, rows, snapshot, base, before)
                }) {
                    prior.insert(0, row.clone());
                    return Some(prior);
                }
            }
        }
        None
    }

    let snapshot = (request.tree.as_str(), request.head.as_deref());
    chain(reader, &rows, snapshot, base, None)
}

fn earlier(row: &ProofRow, before: Option<(u64, usize)>) -> bool {
    before.is_none_or(|bound| {
        (row.start, row.index) < bound && row.end.is_some_and(|end| end <= bound.0)
    })
}

/// Whether the row is a pass that ran its own command: closed `pass` or an
/// excused failure, not a reuse of an earlier row, scoped only for a
/// docs-only snapshot, and run with the declared finding prefix.
fn own_pass(stage: &Stage, declaration: &Declaration, excused_rounds: &[&Stage]) -> bool {
    stage.end.is_some()
        && (stage.outcome == Some(StageOutcome::Pass) || excused(stage, excused_rounds))
        && stage.proof.as_ref().is_some_and(|p| {
            local_pass_scope(p)
                && p.reused.is_none()
                && p.finding_prefix == declaration.finding_prefix
        })
}

fn local_pass_scope(proof: &Proof) -> bool {
    match proof.mode {
        ValidateMode::Docs => proof.docs_only,
        _ => !proof.scoped,
    }
}

/// A docs selector can run different checks for different changed paths.
pub(super) fn docs_scope_reaches(proof: &Proof, candidate: &str) -> bool {
    !proof.scoped || proof.head == candidate
}

pub(super) enum ConflictCoverage {
    Exact,
    Restacked,
    QueuedRange,
}

fn is_conflict_range(proof: &Proof) -> bool {
    proof.mode == ValidateMode::Ci
        && proof.scoped
        && proof.ci_fallback.as_deref() == Some(crate::validate::RANGE_WORKER)
}

pub(super) fn is_conflict_local_selection(stage: &Stage) -> bool {
    stage.proof.as_ref().is_some_and(|proof| {
        matches!(proof.mode, ValidateMode::Full | ValidateMode::Range)
            && proof.scoped
            && proof.ci_fallback.as_deref() == Some("class-uncovered")
    })
}

pub(super) fn conflict_attempt(stage: &Stage) -> Option<&Proof> {
    let proof = stage.proof.as_ref()?;
    (stage.kind == StageKind::Validate
        && stage.end.is_some()
        && stage.outcome == Some(StageOutcome::Pass)
        && stage.run_dir.as_deref().is_some_and(|dir| !dir.is_empty())
        && !proof.head.is_empty()
        && !proof.tree.is_empty()
        && !proof.cmd.is_empty()
        && proof.reused.is_none())
    .then_some(proof)
}

pub(super) fn conflict_pass(stage: &Stage) -> Option<&Proof> {
    conflict_attempt(stage).filter(|proof| {
        if proof.mode == ValidateMode::Ci {
            proof.scoped
        } else {
            local_pass_scope(proof)
        }
    })
}

/// Admit the original run for a conflict reuse. Git equivalence and newer
/// contrary runs are checked by the caller against both committed snapshots.
pub(super) fn conflict_reuse(
    stage: &Stage,
    declaration: &Declaration,
    candidate: &str,
    previous_base_matches: impl FnOnce(&str) -> bool,
    candidate_is_docs: impl FnOnce() -> bool,
) -> Option<Verdict> {
    let proof = conflict_pass(stage)?;
    if !declaration.admits_conflict(proof, ConflictCoverage::Restacked) {
        return None;
    }
    if proof.mode == ValidateMode::Ci {
        return Some(Verdict::Pending);
    }
    let covers = match proof.mode {
        ValidateMode::Full => {
            let row = row_of((0, stage))?;
            whole(&row) || partial_base(&row).is_some_and(previous_base_matches)
        }
        ValidateMode::Range => {
            !proof.base.is_empty()
                && proof.class_base.as_deref() == Some(proof.base.as_str())
                && previous_base_matches(&proof.base)
        }
        ValidateMode::Docs => docs_scope_reaches(proof, candidate) && candidate_is_docs(),
        ValidateMode::Ci => unreachable!("scoped CI admission returns its own verdict"),
    };
    covers.then_some(Verdict::Complete)
}

/// A `full` row that covers its tree whole: its command reported the whole
/// battery, or its class was read over the whole branch.
fn whole(row: &ProofRow) -> bool {
    row.mode == ValidateMode::Full && (row.selection == "battery" || row.class_base.is_none())
}

/// The base a partial row covers from: a range row's base, a full row's
/// class base. Empty is no base, which covers nothing.
fn partial_base(row: &ProofRow) -> Option<&str> {
    let base = match row.mode {
        ValidateMode::Range => row.base.as_str(),
        ValidateMode::Full => row.class_base.as_deref().unwrap_or_default(),
        ValidateMode::Ci | ValidateMode::Docs => "",
    };
    (!base.is_empty()).then_some(base)
}

/// Whether a commit's committed tree is docs-only against the base the
/// need lands on, the base a docs run classifies against; `None` where that
/// cannot be read. The caller names that base: a read's own base can be one
/// that partial rows chain to and no docs run ever classified against, such
/// as a fix round's head at delegation.
pub type DocsOnly<'a> = dyn FnMut(&str) -> Option<bool> + 'a;

/// The committed tree of a comparison strictly between the base and head.
pub type ComparisonTree<'a> = dyn FnMut(&str, &str) -> Option<String> + 'a;

pub(crate) struct ReadContext<'a>(pub Option<usize>, pub Option<&'a mut ComparisonTree<'a>>);

impl From<Option<usize>> for ReadContext<'_> {
    fn from(bound_run: Option<usize>) -> Self {
        Self(bound_run, None)
    }
}

/// The reader. `tree_of` reads a base commit's committed tree, the one
/// read a chain across rounds needs; `None` is a base that cannot be read,
/// which is never coverage. `docs_only` judges a docs pass under a read
/// with a base.
pub fn read(
    stages: &[Stage],
    restacks: &[RestackEvidence<'_>],
    r: &ReadProof,
    declaration: &Declaration,
    tree_of: &mut dyn FnMut(&str) -> Option<String>,
    docs_only: &mut DocsOnly,
) -> ProofRead {
    read_with_bound_run(stages, restacks, r, declaration, tree_of, docs_only, None).0
}

/// Also report an uncovered range base for the bound stage when it passed
/// admission and was not voided, but the round's tree remains unproved.
pub(crate) fn read_with_bound_run<'a>(
    stages: &[Stage],
    restacks: &[RestackEvidence<'_>],
    r: &ReadProof,
    declaration: &Declaration,
    tree_of: &mut dyn FnMut(&str) -> Option<String>,
    docs_only: &mut DocsOnly,
    context: impl Into<ReadContext<'a>>,
) -> (ProofRead, Option<String>) {
    let ReadContext(bound_run, comparison_tree) = context.into();
    let publication =
        matches!(r.need, Need::Submit | Need::Restack) && declaration.gates_publication();
    let current = if r.need == Need::Round && r.round.is_some() && r.exception.is_some() {
        tree_of("HEAD")
    } else {
        None
    };
    let restack = restacks.iter().rev().find(|evidence| {
        r.head.as_ref() == Some(&evidence.skip.head) && evidence.skip.serves(r.need)
    });
    let conflict_run = restack
        .and_then(|evidence| evidence.skip.conflict.as_ref())
        .map(|conflict| conflict.run_dir.as_str());
    let mut reader = Reader {
        stages,
        round: match r.need {
            Need::Recovery => r.round.as_deref(),
            Need::Round | Need::Submit | Need::Restack => None,
        },
        need: r.need,
        conflict_run,
        declaration,
        excused: excused_runs(stages, r, current.as_deref()),
        exception: r.exception.as_ref(),
        tree_of,
        comparison_tree: comparison_tree.filter(|_| publication),
        docs_only,
        bound_run,
        unproved_range_base: None,
    };
    let answer = |proof: Verdict, rows: Vec<ProofRow>, skip: Option<RestackSkip>| ProofRead {
        need: r.need,
        tree: r.tree.clone(),
        proof,
        rows,
        lacks: match proof {
            Verdict::Missing => Some(Lacks {
                tree: r.tree.clone(),
                mode: declaration.narrowest(),
            }),
            Verdict::Complete | Verdict::Pending => None,
        },
        skip,
    };
    if let Some(rows) = reader.covers(
        &r.tree,
        r.head.as_deref(),
        r.base.as_deref(),
        Coverage::Direct(None),
        &mut vec![r.tree.clone()],
    ) {
        return (answer(Verdict::Complete, rows, None), None);
    }
    // Under a declaration that gates publication, the admitted worker's
    // result answers before a restack skip's carried rows: a reused
    // conflict pass leaves required CI pending and authorizes nothing.
    if publication && let Some(rows) = worker_result(&mut reader, r) {
        return (answer(Verdict::Pending, rows, None), None);
    }
    if let Some(RestackEvidence {
        skip,
        previous_base,
        matches_tree,
    }) = restack
        && let Some(conflict) = &skip.conflict
        && r.base.as_ref() == Some(&conflict.base)
    {
        for (index, stage) in stages.iter().enumerate().rev() {
            if stage.run_dir.as_ref() != Some(&conflict.run_dir) {
                continue;
            }
            if let Some(row) = row_of((index, stage))
                && row.head == skip.validated_head
                && !voided(stages, &row.tree, &row, &reader.excused)
                && !voided(stages, &r.tree, &row, &reader.excused)
                && let Some(verdict) = conflict_reuse(
                    stage,
                    declaration,
                    &skip.head,
                    |base| previous_base().as_deref() == Some(base),
                    || (reader.docs_only)(&skip.head) == Some(true),
                )
                && matches_tree(&row.tree)
            {
                return (answer(verdict, vec![row], Some(skip.clone())), None);
            }
        }
    }
    if let Some(RestackEvidence {
        skip,
        previous_base,
        matches_tree,
    }) = restack
        && skip.conflict.is_none()
        && !stages
            .iter()
            .any(|s| unpassed_at(&r.tree, s, &reader.excused))
    {
        let mut trees = Vec::new();
        for row in reader.rows(Reach::Carried).filter(|row| {
            row.head == skip.validated_head
                && !row.tree.is_empty()
                && !voided(stages, &row.tree, row, &reader.excused)
        }) {
            if !trees.contains(&row.tree) {
                trees.push(row.tree);
            }
        }
        for tree in trees {
            if !matches_tree(&tree) {
                continue;
            }
            // Partial passes cover the prior branch from its own base.
            let mut covers = |base: Option<&str>| {
                reader.covers(
                    &tree,
                    Some(&skip.head),
                    base,
                    Coverage::OrdinarySkip,
                    &mut vec![tree.clone()],
                )
            };
            if let Some(rows) = covers(None) {
                return (answer(Verdict::Complete, rows, Some(skip.clone())), None);
            }
            if let Some(base) = previous_base()
                && let Some(rows) = covers(Some(&base))
            {
                return (answer(Verdict::Complete, rows, Some(skip.clone())), None);
            }
        }
    }
    if let Some(row) = reader.pending(r) {
        return (answer(Verdict::Pending, vec![row], None), None);
    }
    (
        answer(Verdict::Missing, Vec::new(), None),
        reader.unproved_range_base,
    )
}

/// One read's rows, admission and the tree read it chains through.
struct Reader<'a, 'comparison> {
    stages: &'a [Stage],
    /// A recovery reads the round's own rows alone.
    round: Option<&'a str>,
    need: Need,
    /// The bound run reaches this candidate through conflict admission alone,
    /// even when the rewrite kept the same tree.
    conflict_run: Option<&'a str>,
    declaration: &'a Declaration,
    /// The failed runs read as passes under the read's
    /// exception, and that exception, printed on each such row.
    excused: Vec<&'a Stage>,
    exception: Option<&'a Exception>,
    tree_of: &'a mut dyn FnMut(&str) -> Option<String>,
    comparison_tree: Option<&'comparison mut ComparisonTree<'comparison>>,
    docs_only: &'a mut DocsOnly<'a>,
    bound_run: Option<usize>,
    unproved_range_base: Option<String>,
}

#[derive(Clone, Copy)]
enum Coverage {
    Direct(Option<(u64, usize)>),
    OrdinarySkip,
}

impl Reader<'_, '_> {
    fn compared_tree(&mut self, from: &str, head: Option<&str>) -> Option<String> {
        self.comparison_tree.as_deref_mut()?(from, head?)
    }

    /// The item's own passes under the admission, newest first: closed
    /// `pass`, their own command, in an admitted mode running that mode's
    /// declared command, of the recovery's round where one is named.
    fn rows(&self, reach: Reach) -> impl Iterator<Item = ProofRow> + '_ {
        let mut rows: Vec<ProofRow> = self
            .stages
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                self.conflict_run
                    .is_none_or(|dir| s.run_dir.as_deref() != Some(dir))
            })
            .filter(|(_, s)| self.declaration.proves(s, self.need, reach, &self.excused))
            .filter(|(_, s)| {
                self.round
                    .is_none_or(|round| s.round_id.as_deref() == Some(round))
            })
            .filter_map(|(index, s)| {
                row_of((index, s)).map(|mut row| {
                    if excused(s, &self.excused) {
                        row.exception = self.exception.cloned();
                    }
                    row
                })
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse((row.start, row.index)));
        rows.into_iter()
    }

    /// The rows that prove `tree`, committed at `commit`, for a need judged
    /// from `base`: a whole row at the tree, a docs row while the tree is
    /// still docs-only against that base, a partial row over the need's
    /// base, or a partial row whose base's committed tree is itself proven.
    /// Legacy tree reads use `visited` to stop cycles. `None` where nothing
    /// proves the tree.
    fn covers(
        &mut self,
        tree: &str,
        commit: Option<&str>,
        base: Option<&str>,
        coverage: Coverage,
        visited: &mut Vec<String>,
    ) -> Option<Vec<ProofRow>> {
        if tree.is_empty() {
            return None;
        }
        // Strict ancestry prevents cycles while allowing equal trees at
        // distinct comparison commits.
        let checks_ancestry =
            matches!(coverage, Coverage::Direct(_)) && self.comparison_tree.is_some();
        let reach = match coverage {
            Coverage::Direct(_) => Reach::Own,
            Coverage::OrdinarySkip => Reach::Carried,
        };
        let rows: Vec<ProofRow> = self.rows(reach).filter(|row| row.tree == tree).collect();
        for row in rows {
            if matches!(coverage, Coverage::Direct(Some(bound))
                if row.round_id.is_none() || !earlier(&row, Some(bound)))
                || voided(self.stages, tree, &row, &self.excused)
            {
                continue;
            }
            if row.mode == ValidateMode::Docs {
                let still_docs = match coverage {
                    Coverage::OrdinarySkip => true,
                    Coverage::Direct(_) => {
                        let proof = self.stages[row.index].proof.as_ref()?;
                        // The conflict worker pins its docs classification
                        // base. An ordinary docs round instead records its
                        // staged tree before the commit has a name.
                        let conflict = matches!(self.need, Need::Submit | Need::Restack)
                            && (self.conflict_run.is_some() || proof.class_base.is_some());
                        (!conflict || commit.is_some_and(|head| docs_scope_reaches(proof, head)))
                            && (base.is_none()
                                || commit.is_some_and(|head| (self.docs_only)(head) == Some(true)))
                    }
                };
                if still_docs {
                    return Some(vec![row]);
                }
                continue;
            }
            if whole(&row) {
                return Some(vec![row]);
            }
            let Some(from) = partial_base(&row) else {
                continue;
            };
            if base == Some(from) {
                return Some(vec![row]);
            }
            let (next, coverage) = match coverage {
                Coverage::Direct(before) if checks_ancestry => (
                    self.compared_tree(from, commit),
                    Coverage::Direct(before.map(|_| (row.start, row.index))),
                ),
                // Carried skips read the prior branch, whose base can differ
                // from the base pinned by the publication comparison.
                _ => ((self.tree_of)(from), coverage),
            };
            if let Some(next) = next
                && !next.is_empty()
                && (checks_ancestry || !visited.contains(&next))
            {
                if !checks_ancestry {
                    visited.push(next.clone());
                }
                if let Some(mut chain) = self.covers(&next, Some(from), base, coverage, visited) {
                    chain.insert(0, row);
                    return Some(chain);
                }
            }
            if self.bound_run == Some(row.index) && row.mode == ValidateMode::Range {
                self.unproved_range_base = Some(row.base);
            }
        }
        None
    }

    /// A `ci` row at `tree` closed `pass`, CI pending on the published
    /// head, not voided by a later local row that did not pass.
    fn pending(&self, request: &ReadProof) -> Option<ProofRow> {
        let tree = request.tree.as_str();
        self.stages
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.kind == StageKind::Validate
                    && self
                        .conflict_run
                        .is_none_or(|dir| s.run_dir.as_deref() != Some(dir))
                    && s.end.is_some()
                    && s.outcome == Some(StageOutcome::Pass)
                    && self
                        .round
                        .is_none_or(|round| s.round_id.as_deref() == Some(round))
                    && s.proof.as_ref().is_some_and(|p| {
                        p.mode == ValidateMode::Ci
                            && p.tree == tree
                            && !tree.is_empty()
                            && (!is_conflict_range(p)
                                || (matches!(self.need, Need::Submit | Need::Restack)
                                    && request.head.as_ref() == Some(&p.head)
                                    && request.base.as_ref() == Some(&p.base)
                                    && request.base == p.class_base))
                    })
            })
            .filter_map(row_of)
            .filter(|row| !voided(self.stages, &row.tree, row, &self.excused))
            .max_by_key(|row| (row.start, row.index))
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "restack equivalence reads git in a private object store and the project's changelog classifier"
)]
pub fn restack(
    worktree: &std::path::Path,
    base: &str,
    declaration: &Declaration,
    env: &agent_runtime::journal::Env,
) -> crate::error::Result<(String, i32)> {
    use crate::validate::files;
    use std::path::Path;
    let retest = |cause: &str, path: Option<&str>, dir: Option<&Path>| {
        (
            format!(
                "restack=retest cause={cause}{}{}",
                path.map(|p| format!(" path={p}")).unwrap_or_default(),
                dir.map(|d| format!(" run-dir={}", d.display()))
                    .unwrap_or_default()
            ),
            1,
        )
    };
    let run = match files::last_pass(worktree)? {
        files::LastPass::Pass(run) => run,
        files::LastPass::Red { dir, cause } => return Ok(retest(cause, None, Some(&dir))),
        files::LastPass::None => return Ok(retest("no-passing-run", None, None)),
    };
    let dir = Some(run.dir.as_path());
    // A skip is worth recording only where the proof read carries this pass
    // across it.
    if !declaration.proves(&run.stage()?, Need::Restack, Reach::Carried, &[]) {
        return Ok(retest("pass-unadmitted", None, dir));
    }
    let git_read = |args: &[&str]| {
        crate::validate::git(worktree, "restack", args, &mut String::new())
            .ok()
            .flatten()
            .map(|s| s.trim().to_owned())
    };
    let Some(new_base) = git_read(&["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")])
    else {
        return Ok(retest("base-unreadable", None, dir));
    };
    let Some(head) = git_read(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]) else {
        return Ok(retest("head-unreadable", None, dir));
    };
    let validated = RestackTrees {
        base: &new_base,
        head: &head,
        validated_head: run.get("head"),
        validated_tree: run.get("tree"),
    };
    match compare_restack(worktree, &validated, env, false)? {
        RestackComparison::Equivalent(paths) => {
            let (condition, paths) = if paths.is_empty() {
                ("no-conflict", "none".to_owned())
            } else {
                ("version-only", paths.join(","))
            };
            Ok((
                format!(
                    "restack=skip condition={condition} run-dir={} validated-head={} head={head} paths={paths}",
                    run.dir.display(),
                    validated.validated_head,
                ),
                0,
            ))
        }
        RestackComparison::Different { cause, path, .. } => Ok(retest(cause, path.as_deref(), dir)),
    }
}

pub(crate) struct RestackTrees<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub validated_head: &'a str,
    pub validated_tree: &'a str,
}

enum RestackComparison {
    Equivalent(Vec<String>),
    Different {
        cause: &'static str,
        path: Option<String>,
        diagnostic: Option<String>,
    },
}

pub(crate) fn matches_restack(
    worktree: &std::path::Path,
    trees: &RestackTrees<'_>,
) -> crate::error::Result<bool> {
    matches_restack_tree(worktree, trees, false)
}

pub(crate) fn matches_clean_restack(
    worktree: &std::path::Path,
    trees: &RestackTrees<'_>,
) -> crate::error::Result<bool> {
    matches_restack_tree(worktree, trees, true)
}

fn matches_restack_tree(
    worktree: &std::path::Path,
    trees: &RestackTrees<'_>,
    clean_only: bool,
) -> crate::error::Result<bool> {
    let env = agent_runtime::journal::Env::system()?;
    match compare_restack(worktree, trees, &env, clean_only)? {
        RestackComparison::Equivalent(_) => Ok(true),
        RestackComparison::Different {
            cause,
            diagnostic: Some(diagnostic),
            ..
        } => Err(crate::error::Error::ValidateUnreadable {
            read: "restack snapshot comparison",
            cause: format!(
                "{cause} for validated tree {} at {} and prepared head {} on {}: {diagnostic}",
                trees.validated_tree, trees.validated_head, trees.head, trees.base,
            ),
        }),
        RestackComparison::Different { .. } => Ok(false),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "restack equivalence reads git in a private object store and the project's changelog classifier"
)]
fn compare_restack(
    worktree: &std::path::Path,
    trees: &RestackTrees<'_>,
    env: &agent_runtime::journal::Env,
    clean_only: bool,
) -> crate::error::Result<RestackComparison> {
    use crate::validate::files;
    use agent_runtime::host::{self, Place};
    use std::ffi::OsStr;
    use std::path::Path;
    use std::time::Duration;

    let RestackTrees {
        base,
        head,
        validated_head,
        validated_tree,
    } = *trees;
    let different = |cause, path: Option<&str>| RestackComparison::Different {
        cause,
        path: path.map(str::to_owned),
        diagnostic: None,
    };
    let unreadable = |cause, path: Option<&str>, diagnostic| RestackComparison::Different {
        cause,
        path: path.map(str::to_owned),
        diagnostic: Some(diagnostic),
    };
    let scratch = crate::validate::Scratch::new(env)?;
    let mut log = String::new();
    let objects = match crate::validate::git(
        worktree,
        "restack object store",
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        &mut log,
    ) {
        Ok(Some(objects)) => objects,
        Ok(None) => return Ok(unreadable("object-missing", None, log)),
        Err(error) => return Ok(unreadable("object-missing", None, error.to_string())),
    };
    let private = scratch.0.join("objects");
    std::fs::create_dir(&private).map_err(|e| files::unreadable("objects", e))?;
    let store = [
        ("GIT_OBJECT_DIRECTORY", private.as_os_str()),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            OsStr::new(objects.trim()),
        ),
        ("GIT_AUTHOR_NAME", OsStr::new("restack-skip")),
        ("GIT_AUTHOR_EMAIL", OsStr::new("restack-skip@localhost")),
        ("GIT_COMMITTER_NAME", OsStr::new("restack-skip")),
        ("GIT_COMMITTER_EMAIL", OsStr::new("restack-skip@localhost")),
    ];
    let call = |program, executable: &Path, args: &[&str], input: Option<&[u8]>| {
        let place = Place {
            cwd: Some(worktree),
            env: &store,
        };
        match input {
            Some(bytes) => host::run_tagged_fed(
                "proof",
                program,
                executable,
                "restack",
                args,
                place,
                bytes,
                Duration::from_secs(120),
            ),
            None => host::run_tagged_in(
                "proof",
                program,
                executable,
                "restack",
                args,
                place,
                Duration::from_secs(120),
            ),
        }
    };
    let checked = |program,
                   args: &[&str],
                   result: agent_runtime::Result<std::process::Output>,
                   allow_conflicts| {
        let out = result.map_err(|error| format!("{program} {}: {error}", args.join(" ")))?;
        if out.status.success() || (allow_conflicts && out.status.code() == Some(1)) {
            Ok(out)
        } else {
            Err(format!(
                "{program} {}: {}: {}",
                args.join(" "),
                out.status,
                host::stderr_text(&out),
            ))
        }
    };
    let git = |args: &[&str], allow_conflicts| {
        checked(
            "git",
            args,
            call("git", Path::new("git"), args, None),
            allow_conflicts,
        )
    };
    let validated = match git(
        &[
            "commit-tree",
            validated_tree,
            "-p",
            validated_head,
            "-m",
            "restack: validated",
        ],
        false,
    ) {
        Ok(out) => host::stdout_text(&out),
        Err(diagnostic) => return Ok(unreadable("object-missing", None, diagnostic)),
    };
    let merged = match git(
        &[
            "-c",
            "merge.conflictStyle=merge",
            "merge-tree",
            "--write-tree",
            "-z",
            "--",
            base,
            &validated,
        ],
        true,
    ) {
        Ok(out) => out,
        Err(diagnostic) => return Ok(unreadable("merge-failed", None, diagnostic)),
    };
    // The conflict worker's verdict covers an earlier resolution. A new
    // conflict cannot inherit it through the clean-restack exception.
    if clean_only && !merged.status.success() {
        return Ok(different("merge-conflict", None));
    }
    let (tree, conflicts) = match merge_output(&merged.stdout) {
        Ok(out) => out,
        Err((cause, path)) => return Ok(different(cause, path.as_deref())),
    };
    let diff = match git(
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            &tree,
            &format!("{head}^{{tree}}"),
        ],
        false,
    ) {
        Ok(out) => out,
        Err(diagnostic) => return Ok(unreadable("diff-failed", None, diagnostic)),
    };
    let tokens: Vec<_> = diff
        .stdout
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .collect();
    if !tokens.len().is_multiple_of(2) {
        return Ok(different("diff-failed", None));
    }
    for pair in tokens.chunks(2) {
        let Ok(meta) = std::str::from_utf8(pair[0]) else {
            return Ok(different("path-shape", None));
        };
        let Ok(path) = std::str::from_utf8(pair[1]) else {
            return Ok(different("path-shape", None));
        };
        let words: Vec<_> = meta.trim_start_matches(':').split_whitespace().collect();
        if words.len() != 5
            || words[4] != "M"
            || words[0] != words[1]
            || !matches!(words[0], "100644" | "100755")
        {
            return Ok(different("path-shape", Some(path)));
        }
        if !conflicts.iter().any(|(p, _)| p == path) {
            return Ok(different("path-unconflicted", Some(path)));
        }
    }
    if conflicts.is_empty() {
        return Ok(RestackComparison::Equivalent(Vec::new()));
    }
    let classifier = worktree.join(".agents/skills/commit-guards/scripts/changelog-entries");
    let classify = |args: &[&str], input: Option<&[u8]>, path: Option<&str>| {
        let result = call("changelog-entries", &classifier, args, input);
        let cause =
            if input.is_none() && matches!(&result, Err(agent_runtime::Error::NotStarted { .. })) {
                "classifier-missing"
            } else {
                "classifier-failed"
            };
        checked("changelog-entries", args, result, false)
            .map_err(|diagnostic| unreadable(cause, path, diagnostic))
    };
    let mut args = vec!["--classify"];
    args.extend(conflicts.iter().map(|(p, _)| p.as_str()));
    let kinds = match classify(&args, None, None) {
        Ok(out) => host::stdout_text(&out),
        Err(refusal) => return Ok(refusal),
    };
    let kinds: Vec<_> = kinds.lines().collect();
    if kinds.len() != conflicts.len() {
        return Ok(different("classifier-failed", None));
    }
    for ((path, mode), kind) in conflicts.iter().zip(kinds) {
        let Some((kind, named)) = kind.split_once('\t') else {
            return Ok(different("classifier-failed", None));
        };
        if named != path {
            return Ok(different("classifier-failed", None));
        }
        if !matches!(kind, "record" | "fragment" | "version") {
            return Ok(different("unclassified", Some(path)));
        }
        let entry = match git(&["ls-tree", "--full-tree", head, "--", path], false) {
            Ok(out) => out,
            Err(diagnostic) => return Ok(unreadable("path-shape", Some(path), diagnostic)),
        };
        if host::stdout_text(&entry).split_whitespace().next() != Some(mode.as_str()) {
            return Ok(different("path-shape", Some(path)));
        }
        let merged = git(&["cat-file", "blob", &format!("{tree}:{path}")], false);
        let current = git(&["cat-file", "blob", &format!("{head}:{path}")], false);
        let (merged, current) = match (merged, current) {
            (Ok(merged), Ok(current)) => (merged, current),
            (Err(diagnostic), _) | (_, Err(diagnostic)) => {
                return Ok(unreadable("object-missing", Some(path), diagnostic));
            }
        };
        if kind == "version" {
            let unversion = |bytes: &[u8]| {
                classify(&["--unversion"], Some(bytes), Some(path)).map(|out| out.stdout)
            };
            let current = match unversion(&current.stdout) {
                Ok(current) => current,
                Err(refusal) => return Ok(refusal),
            };
            for side in [1, 2] {
                let Some(merged) = merged_side(&merged.stdout, side) else {
                    return Ok(different("hunk", Some(path)));
                };
                let merged = match unversion(&merged) {
                    Ok(merged) => merged,
                    Err(refusal) => return Ok(refusal),
                };
                if merged != current {
                    return Ok(different("hunk", Some(path)));
                }
            }
        } else if changelog_rest(&merged.stdout, true)
            .zip(changelog_rest(&current.stdout, false))
            .is_none_or(|(a, b)| a != b)
        {
            return Ok(different("hunk", Some(path)));
        }
    }
    Ok(RestackComparison::Equivalent(
        conflicts.into_iter().map(|(path, _)| path).collect(),
    ))
}

type MergeOutput = (String, Vec<(String, String)>);
fn merge_output(bytes: &[u8]) -> std::result::Result<MergeOutput, (&'static str, Option<String>)> {
    let bad = || ("merge-failed", None);
    let tokens: Vec<_> = bytes.split(|b| *b == 0).collect();
    let tree = std::str::from_utf8(tokens.first().ok_or_else(bad)?)
        .map_err(|_| bad())?
        .to_owned();
    if tree.is_empty() {
        return Err(bad());
    }
    let mut conflicts: Vec<(String, String)> = Vec::new();
    let mut index = 1;
    while index < tokens.len() && !tokens[index].is_empty() {
        let token = std::str::from_utf8(tokens[index]).map_err(|_| bad())?;
        let (meta, path) = token.split_once('\t').ok_or_else(bad)?;
        let mode = meta.split_whitespace().next().ok_or_else(bad)?;
        let conflict = || ("conflict-kind", Some(path.to_owned()));
        if !matches!(mode, "100644" | "100755") {
            return Err(conflict());
        }
        if let Some((_, old)) = conflicts.iter().find(|(p, _)| p == path) {
            if old != mode {
                return Err(conflict());
            }
        } else {
            conflicts.push((path.into(), mode.into()));
        }
        index += 1;
    }
    index += 1;
    while index < tokens.len() && !tokens[index].is_empty() {
        let count = std::str::from_utf8(tokens[index])
            .map_err(|_| bad())?
            .parse::<usize>()
            .map_err(|_| bad())?;
        let first = tokens
            .get(index + 1)
            .and_then(|p| std::str::from_utf8(p).ok())
            .map(str::to_owned);
        index = index.checked_add(count + 1).ok_or_else(bad)?;
        let kind = std::str::from_utf8(tokens.get(index).ok_or_else(bad)?).map_err(|_| bad())?;
        if kind.starts_with("CONFLICT") && kind != "CONFLICT (contents)" {
            return Err(("conflict-kind", first));
        }
        tokens.get(index + 1).ok_or_else(bad)?;
        index += 2;
    }
    Ok((tree, conflicts))
}

fn changelog_rest(bytes: &[u8], markers: bool) -> Option<Vec<String>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut inside = false;
    let mut kept = Vec::new();
    for line in text.lines() {
        if markers && !inside && (line == "<<<<<<<" || line.starts_with("<<<<<<< ")) {
            inside = true;
            continue;
        }
        if inside && (line == "=======" || line.starts_with("|||||||")) {
            continue;
        }
        if inside && (line == ">>>>>>>" || line.starts_with(">>>>>>> ")) {
            inside = false;
            continue;
        }
        let allowed = line.trim().is_empty()
            || line.starts_with([' ', '\t'])
            || line.trim_start_matches('#').starts_with([' ', '\t']) && line.starts_with('#')
            || ["- ", "* ", "+ ", "-\t", "*\t", "+\t"]
                .iter()
                .any(|p| line.starts_with(p));
        if allowed {
            continue;
        }
        if inside {
            return None;
        }
        kept.push(line.to_owned());
    }
    (!inside).then_some(kept)
}

fn merged_side(bytes: &[u8], side: u8) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut region = 0;
    let mut out = String::new();
    for line in text.lines() {
        if region == 0 && (line == "<<<<<<<" || line.starts_with("<<<<<<< ")) {
            region = 1;
            continue;
        }
        if region == 1 && line == "=======" {
            region = 2;
            continue;
        }
        if region != 0 && (line == ">>>>>>>" || line.starts_with(">>>>>>> ")) {
            if region != 2 {
                return None;
            }
            region = 0;
            continue;
        }
        if region == 0 || region == side {
            out.push_str(line);
            out.push('\n')
        }
    }
    (region == 0).then(|| out.into_bytes())
}

/// One hop of a `kendex-rebase-map`: the rewrite's old commits to their new
/// ones (`dropped` where the patch was already upstream), in the order the
/// file lists them, a repeated old commit taking its last value in its first
/// place.
pub type Hop = Vec<(String, String)>;

/// Why a map cannot be read whole: the key the worktree skill's grammar
/// names and the line it stopped on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapUnreadable {
    pub cause: &'static str,
    pub line: usize,
}

/// The hops of a `kendex-rebase-map`, read whole before any is applied: a
/// `rebase-unmapped:` line anywhere refuses first, since no mapping repairs
/// that rewrite; then each `rebase-hop:` opens a hop whose `rebase-map: OLD
/// NEW` lines follow it, and anything else, a mapping before a boundary or a
/// hop with no mapping refuses.
pub fn hops(text: &str) -> std::result::Result<Vec<Hop>, MapUnreadable> {
    let refuse = |cause, line| Err(MapUnreadable { cause, line });
    if let Some(n) = text
        .lines()
        .position(|l| l.starts_with("rebase-unmapped: "))
    {
        return refuse("rebase-unmapped", n + 1);
    }
    let valid = |s: &str| {
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let mut hops: Vec<Hop> = Vec::new();
    let mut open: Option<usize> = None;
    let mut last = 0;
    for (index, line) in text.lines().enumerate() {
        let n = index + 1;
        last = n;
        if line == "rebase-hop:" {
            if let Some(at) = open
                && hops.last().is_some_and(Vec::is_empty)
            {
                return refuse("restack-map-grammar", at);
            }
            hops.push(Vec::new());
            open = Some(n);
        } else if let Some(rest) = line.strip_prefix("rebase-map: ") {
            let Some(hop) = hops.last_mut().filter(|_| open.is_some()) else {
                return refuse("restack-map-grammar", n);
            };
            let mut words = rest.split(' ');
            let old = words.next().unwrap_or("");
            let new = words.collect::<Vec<_>>().join(" ");
            if !valid(old) || !(valid(&new) || new == "dropped") {
                return refuse("map-sha", n);
            }
            match hop.iter_mut().find(|(o, _)| o == old) {
                Some(entry) => entry.1 = new,
                None => hop.push((old.to_owned(), new)),
            }
        } else {
            return refuse("restack-map-grammar", n);
        }
    }
    match (open, hops.last()) {
        (None, _) => refuse("restack-map-grammar", last.max(1)),
        (Some(at), Some(hop)) if hop.is_empty() => refuse("restack-map-grammar", at),
        _ => Ok(hops),
    }
}

/// A recorded commit through one hop: every mapping whose old commit the
/// recorded prefix starts is compared against the commit as the hop found
/// it, never another mapping's output, and the last one wins; a new commit
/// is cut to the recorded length, and a dropped one marked
/// `dropped:<recorded>` so no later hop reads it as live.
pub fn remap(recorded: &str, hop: &Hop) -> String {
    let mut out = recorded.to_owned();
    for (old, new) in hop {
        if old.starts_with(recorded) {
            out = if new == "dropped" {
                format!("dropped:{recorded}")
            } else {
                new[..recorded.len().min(new.len())].to_owned()
            };
        }
    }
    out
}

/// The commit `sha` became through every hop, and the image it had just
/// before the first hop that folded it ([`folds`]).
pub(crate) fn project_rebase(
    text: &str,
    sha: &str,
) -> crate::error::Result<(String, Option<String>)> {
    let hops = hops(text)
        .map_err(|e| crate::validate::files::unreadable("rebase-map-unreadable", e.cause))?;
    Ok(hops
        .iter()
        .fold((sha.to_owned(), None), |(sha, before), hop| {
            let entries = hop.iter().map(|(old, new)| (old.as_str(), new.as_str()));
            let before = before.or_else(|| folds(entries, &sha).then(|| sha.clone()));
            (remap(&sha, hop), before)
        }))
}

/// Whether one hop maps `image` and a commit listed after it to one commit.
/// Base preparation lists the commits it folds oldest first, so that commit
/// is branch work after `image`, and no commit marks where it began.
pub(crate) fn folds<'a>(mut hop: impl Iterator<Item = (&'a str, &'a str)>, image: &str) -> bool {
    let Some((_, target)) = hop.find(|(old, _)| old.starts_with(image)) else {
        return false;
    };
    target != "dropped" && hop.any(|(_, new)| new == target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Proof;

    type Inputs = &'static [(&'static str, &'static str)];

    fn proof(mode: ValidateMode, tree: &str, base: &str) -> Proof {
        Proof {
            tree: tree.into(),
            head: format!("head-{tree}"),
            base: base.into(),
            mode,
            cause: None,
            caller: "dev".into(),
            cmd: match mode {
                ValidateMode::Full => "full".into(),
                ValidateMode::Range => "range".into(),
                ValidateMode::Ci => "range".into(),
                ValidateMode::Docs => "docs".into(),
            },
            class: "standard".into(),
            docs_only: false,
            paths_hash: String::new(),
            scoped: false,
            selection: "all".into(),
            finding_prefix: String::new(),
            poll_secs: 1,
            expected_secs: None,
            class_base: (mode == ValidateMode::Range).then(|| base.to_owned()),
            ci_fallback: None,
            ci_event: None,
            queue_deferred: None,
            class_fallback: None,
            reused: None,
        }
    }

    /// A stage as the file holds it, read through the record's own
    /// deserializer, so the row names only the fields it plants.
    fn stage(start: u64, outcome: Option<StageOutcome>, proof: Proof) -> Stage {
        let mut row = serde_json::json!({
            "kind": "validate",
            "round_id": "r",
            "start": start,
            "end": outcome.map(|_| start + 1),
            "run_dir": format!("/w/tmp/dev-validate-{start}"),
            "proof": proof,
        });
        if let Some(outcome) = outcome {
            row["outcome"] = serde_json::json!(outcome);
        }
        serde_json::from_value(row).unwrap()
    }

    fn range_declared() -> Declaration {
        Declaration {
            cmd: "full".into(),
            range_cmd: Some("range".into()),
            docs_cmd: None,
            selector_cmd: None,
            ci_declared: false,
            finding_prefix: String::new(),
        }
    }

    #[test]
    fn conflict_retries_must_pass_later_with_the_same_inputs() {
        use StageOutcome::{Fail, Pass, Stopped};

        type Ending = (Option<&'static str>, Option<StageOutcome>);
        const FAILED: Ending = (Some("guard-exit=1"), Some(Fail));
        const CAPPED: Ending = (
            Some("guard-exit=0 cause=memory-cap limit=4096 peak=4096"),
            Some(Fail),
        );
        const STOPPED: Ending = (Some("guard-exit=143"), Some(Stopped));
        const OPEN: Ending = (None, None);
        const CI: Inputs = &[
            ("validate-mode", "ci"),
            ("scoped", "true"),
            ("ci-event", "merge_group"),
        ];
        const RANGE: Inputs = &[("validate-mode", "range")];
        const DOCS_RANGE: Inputs = &[("validate-mode", "range"), ("docs-only", "true")];
        const SAME: Inputs = &[];

        let mut declaration = range_declared();
        declaration.ci_declared = true;
        declaration.selector_cmd = Some("check".into());
        let mut inputs = proof(ValidateMode::Ci, "tree", "base");
        inputs.scoped = true;
        inputs.class_base = Some("base".into());
        inputs.cmd = "check".into();
        let conflict = stage(10, Some(Pass), inputs);

        for (name, ending, retry_start, inputs, change, contrary) in [
            ("failed", FAILED, 30, CI, SAME, false),
            ("memory cap", CAPPED, 30, CI, SAME, false),
            ("stopped", STOPPED, 30, CI, SAME, false),
            ("unfinished", OPEN, 30, CI, SAME, false),
            ("same second", FAILED, 20, CI, SAME, true),
            ("failure after pass", FAILED, 15, CI, SAME, true),
            ("command", FAILED, 30, CI, &[("cmd", "other")], true),
            ("base", FAILED, 30, CI, &[("validate-base", "b")], true),
            ("class base", FAILED, 30, CI, &[("class-base", "b")], true),
            ("paths", FAILED, 30, CI, &[("paths", "other.rs\n")], true),
            ("tree", FAILED, 30, CI, &[("tree", "other")], true),
            (
                "mode",
                FAILED,
                30,
                DOCS_RANGE,
                &[("validate-mode", "docs")],
                true,
            ),
            ("scope", FAILED, 30, RANGE, &[("scoped", "true")], true),
            ("reuse", FAILED, 30, CI, &[("pass-run", "older")], true),
            (
                "CI event",
                FAILED,
                30,
                CI,
                &[("ci-event", "pull_request")],
                true,
            ),
            ("class", FAILED, 30, CI, &[("class", "standard")], true),
            (
                "docs-only",
                FAILED,
                30,
                RANGE,
                &[("docs-only", "true")],
                true,
            ),
            (
                "finding prefix",
                FAILED,
                30,
                CI,
                &[("finding-prefix", "error: ")],
                true,
            ),
        ] {
            let read = |start, ending: Ending, change: Inputs| {
                let disk = conflict_run_file(start, ending.0, ending.1, inputs, change);
                assert_eq!(disk.outcome, ending.1, "{name}");
                let mut proof = disk.proof.clone().unwrap();
                // The admitted stage gets this field directly from the start's proof.
                proof.ci_event = change
                    .iter()
                    .chain(inputs)
                    .find_map(|&(key, value)| (key == "ci-event").then(|| value.to_owned()));
                let recorded = stage(start, ending.1, proof);
                (disk, recorded)
            };
            let (unpassed_disk, unpassed_recorded) = read(20, ending, SAME);
            let (retry_disk, retry_recorded) =
                read(retry_start, (Some("guard-exit=0"), Some(Pass)), change);
            let on_disk =
                contrary_conflict_run(&[unpassed_disk, retry_disk], "tree", conflict.start);
            let on_item = !declaration.exact_conflict_selection(
                &conflict,
                &[conflict.clone(), unpassed_recorded, retry_recorded],
                ("head-tree", "tree", "base"),
            );
            assert_eq!(
                (on_disk, on_item),
                (contrary, contrary),
                "{name}, on disk and on the item"
            );
        }
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "writes fixture validation run files"
    )]
    fn conflict_run_file(
        start: u64,
        sentinel: Option<&str>,
        outcome: Option<StageOutcome>,
        inputs: Inputs,
        change: Inputs,
    ) -> Stage {
        use crate::validate::files::RunFile;
        use std::{collections::BTreeMap, fs};

        let dir = tempfile::tempdir().unwrap();
        let mut fields = BTreeMap::from([
            ("tree", "tree"),
            ("head", "head-tree"),
            ("validate-base", "base"),
            ("class-base", "base"),
            ("class", "small"),
            ("cmd", "check"),
            ("paths", "changed.rs\n"),
        ]);
        fields.extend(inputs.iter().chain(change).copied());
        fs::write(dir.path().join("cmd"), fields.remove("cmd").unwrap()).unwrap();
        fs::write(dir.path().join("paths"), fields.remove("paths").unwrap()).unwrap();
        let mut record = format!("start={start}\n");
        for (key, value) in fields {
            record.push_str(&format!("{key}={value}\n"));
        }
        fs::write(dir.path().join("start"), record).unwrap();
        if let Some(sentinel) = sentinel {
            fs::write(
                dir.path().join("exit"),
                format!("{sentinel} at=1970-01-01T00:01:00Z\n"),
            )
            .unwrap();
        }
        if outcome == Some(StageOutcome::Stopped) {
            fs::write(dir.path().join("stop"), "stop-requested\n").unwrap();
        }
        RunFile::read(dir.path()).unwrap().stage().unwrap()
    }

    fn ask(need: Need, tree: &str, base: Option<&str>) -> ReadProof {
        ReadProof {
            need,
            tree: tree.into(),
            head: None,
            base: base.map(str::to_owned),
            round: Some("r".into()),
            exception: None,
        }
    }

    #[test]
    fn a_chain_that_returns_to_a_tree_already_read_ends_there() {
        let stages = [
            stage(
                10,
                Some(StageOutcome::Pass),
                proof(ValidateMode::Range, "t0", "h1"),
            ),
            stage(
                20,
                Some(StageOutcome::Pass),
                proof(ValidateMode::Range, "t1", "h0"),
            ),
        ];
        let mut tree_of = |commit: &str| match commit {
            "h0" => Some("t0".to_owned()),
            "h1" => Some("t1".to_owned()),
            _ => None,
        };
        let read = read(
            &stages,
            &[],
            &ask(Need::Submit, "t1", Some("mb")),
            &range_declared(),
            &mut tree_of,
            &mut |_| None,
        );
        assert_eq!(read.proof, Verdict::Missing);
    }

    #[test]
    fn a_docs_pass_proves_its_tree_under_a_base_only_where_the_tree_is_still_docs_only() {
        let mut docs = proof(ValidateMode::Docs, "t1", "");
        docs.docs_only = true;
        let stages = [
            stage(10, Some(StageOutcome::Pass), docs),
            stage(
                20,
                Some(StageOutcome::Pass),
                proof(ValidateMode::Range, "t2", "h1"),
            ),
        ];
        let declaration = Declaration {
            docs_cmd: Some("docs".into()),
            ..range_declared()
        };
        use Verdict::{Complete, Missing};
        // The tree, its head, the read's base, the judge's answer, the
        // verdict, and whether the judge was asked about `h1`, the commit
        // whose tree is the docs row's.
        let rows = [
            ("t1", Some("h1"), None, Some(false), Complete, false),
            ("t1", Some("h1"), Some("b"), Some(true), Complete, true),
            ("t1", Some("h1"), Some("b"), Some(false), Missing, true),
            ("t1", Some("h1"), Some("b"), None, Missing, true),
            ("t1", None, Some("b"), Some(true), Missing, false),
            ("t2", Some("h2"), Some("b"), Some(true), Complete, true),
            ("t2", Some("h2"), Some("b"), Some(false), Missing, true),
        ];
        for (tree, head, base, answer, verdict, judged) in rows {
            let mut asked = Vec::new();
            let mut docs_only = |commit: &str| {
                asked.push(commit.to_owned());
                answer
            };
            let mut tree_of = |commit: &str| (commit == "h1").then(|| "t1".to_owned());
            let read = read(
                &stages,
                &[],
                &ReadProof {
                    head: head.map(str::to_owned),
                    ..ask(Need::Submit, tree, base)
                },
                &declaration,
                &mut tree_of,
                &mut docs_only,
            );
            let row = (tree, head, base, answer);
            assert_eq!(read.proof, verdict, "{row:?}");
            let judged = if judged {
                vec!["h1".to_owned()]
            } else {
                Vec::new()
            };
            assert_eq!(asked, judged, "{row:?}");
        }
    }

    #[test]
    fn a_restack_skip_carries_only_covered_prior_branch_proof() {
        let range_pass = |start, tree, base| {
            stage(
                start,
                Some(StageOutcome::Pass),
                proof(ValidateMode::Range, tree, base),
            )
        };
        let direct = [range_pass(20, "validated", "old-main")];
        // A run that read CI admission and ran locally records why.
        let fell_back = |mut stage: Stage, cause: &str| {
            stage.proof.as_mut().unwrap().ci_fallback = Some(cause.into());
            stage
        };
        let direct_fallback = [fell_back(direct[0].clone(), "push-base")];
        let own = [range_pass(30, "restacked", "new-main")];
        let own_fallback = [fell_back(own[0].clone(), "push-base")];
        // Required CI takes the head; the worker's selection ran locally.
        let own_admitted = [fell_back(own[0].clone(), "selection-unread")];
        let own_unread = [fell_back(own[0].clone(), "rules-unread")];
        let red = |tree| {
            stage(
                30,
                Some(StageOutcome::Fail),
                proof(ValidateMode::Range, tree, "old-main"),
            )
        };
        let prior_red = [direct[0].clone(), red("validated")];
        let full = [stage(
            20,
            Some(StageOutcome::Pass),
            proof(ValidateMode::Full, "validated", ""),
        )];
        let mut docs_proof = proof(ValidateMode::Docs, "validated", "old-main");
        docs_proof.docs_only = true;
        let docs = [stage(20, Some(StageOutcome::Pass), docs_proof)];
        fn evidence<'a>(
            head: &str,
            validated_head: &str,
            previous_base: &'a dyn Fn() -> Option<String>,
        ) -> RestackEvidence<'a> {
            RestackEvidence {
                skip: RestackSkip {
                    head: head.into(),
                    validated_head: validated_head.into(),
                    conflict: None,
                },
                previous_base,
                matches_tree: &|_| true,
            }
        }
        let prior = || Some("old-main".into());
        let matching = [evidence("head-restacked", "head-validated", &prior)];
        let wrong_head = [evidence("other-head", "head-validated", &prior)];
        let wrong_prior_head = [evidence("head-restacked", "other-head", &prior)];
        let unknown_base = [evidence("head-restacked", "head-validated", &|| None)];
        let request = ReadProof {
            head: Some("head-restacked".into()),
            ..ask(Need::Restack, "restacked", Some("new-main"))
        };

        type Case<'a> = (
            &'a str,
            &'a [Stage],
            &'a [RestackEvidence<'a>],
            bool,
            &'a [u64],
        );
        let cases: &[Case<'_>] = &[
            ("prior branch pass", &direct, &matching, false, &[20]),
            ("no skip", &direct, &[], false, &[]),
            ("unmatched restacked head", &direct, &wrong_head, false, &[]),
            (
                "unmatched validated head",
                &direct,
                &wrong_prior_head,
                false,
                &[],
            ),
            ("no run", &[], &matching, false, &[]),
            ("prior base unreadable", &direct, &unknown_base, false, &[]),
            ("prior result superseded", &prior_red, &matching, false, &[]),
            ("range excluded under CI", &direct, &matching, true, &[]),
            (
                "range fallback carried under CI",
                &direct_fallback,
                &matching,
                true,
                &[],
            ),
            (
                "own range fallback under CI",
                &own_fallback,
                &[],
                true,
                &[30],
            ),
            ("own range without fallback under CI", &own, &[], true, &[]),
            (
                "own range under CI admission",
                &own_admitted,
                &[],
                true,
                &[],
            ),
            ("own range, admission unread", &own_unread, &[], true, &[]),
            ("full pass", &full, &unknown_base, true, &[20]),
            ("docs pass", &docs, &matching, true, &[20]),
        ];
        // Only a recorded skip separates the restack need from submit, so a
        // row with none reads the same for both.
        let submit = ReadProof {
            need: Need::Submit,
            ..request.clone()
        };
        for &(name, stages, evidence, ci_declared, expected) in cases {
            let needs: &[&ReadProof] = if evidence.is_empty() {
                &[&request, &submit]
            } else {
                &[&request]
            };
            for &request in needs {
                let name = format!("{name} ({})", request.need.word());
                let read = read(
                    stages,
                    evidence,
                    request,
                    &Declaration {
                        ci_declared,
                        docs_cmd: Some("docs".into()),
                        ..range_declared()
                    },
                    &mut |_| None,
                    &mut |_| Some(false),
                );
                let mode = if ci_declared {
                    ValidateMode::Ci
                } else {
                    ValidateMode::Range
                };
                if expected.is_empty() {
                    assert_eq!(read.proof, Verdict::Missing, "{name}");
                    assert_eq!(
                        read.lacks,
                        Some(Lacks {
                            tree: request.tree.clone(),
                            mode
                        }),
                        "{name}"
                    );
                    assert_eq!(read.skip, None, "{name}");
                } else {
                    assert_eq!(read.proof, Verdict::Complete, "{name}");
                    assert_eq!(read.lacks, None, "{name}");
                    assert_eq!(
                        read.skip.as_ref(),
                        evidence.first().map(|e| &e.skip),
                        "{name}"
                    );
                }
                assert_eq!(
                    read.rows.iter().map(|row| row.start).collect::<Vec<_>>(),
                    expected,
                    "{name}"
                );
            }
        }
    }

    /// The publication read of a declaration that gates publication: which
    /// recorded rows are the admitted worker's result for the tree over the
    /// read's base. Each row is the stage a shipped start records.
    #[test]
    fn a_publication_read_rests_only_on_the_admitted_workers_result_over_its_comparison() {
        let declaration = Declaration {
            selector_cmd: Some("sel".into()),
            ci_declared: true,
            ..range_declared()
        };
        // An admitted CI run under the selector: the selector ran on the
        // tree over the base it classified from.
        let selector_pass = || {
            let mut proof = proof(ValidateMode::Ci, "t1", "mb");
            proof.scoped = true;
            proof.cmd = "sel".into();
            proof.class_base = Some("mb".into());
            proof.ci_event = Some("pull_request".into());
            proof
        };
        // Required CI declined the class and the selector ran locally.
        let uncovered = || {
            let mut proof = selector_pass();
            proof.mode = ValidateMode::Range;
            proof.ci_event = None;
            proof.ci_fallback = Some("class-uncovered".into());
            proof
        };
        // A merge-group run that ran nothing: deferred by the queue policy,
        // or a CI-only row made while no selector was declared.
        let ci_only = |deferred: Option<&str>| {
            let mut proof = proof(ValidateMode::Ci, "t1", "mb");
            proof.cmd = String::new();
            proof.ci_event = Some("merge_group".into());
            proof.selection = "unreported".into();
            proof.queue_deferred = deferred.map(str::to_owned);
            proof
        };
        let imported = |proof| {
            let mut stage = stage(10, Some(StageOutcome::Pass), proof);
            stage.round_id = None;
            stage
        };
        let pass = |proof| stage(10, Some(StageOutcome::Pass), proof);
        let other_class = {
            let mut proof = selector_pass();
            proof.class_base = Some("other".into());
            pass(proof)
        };
        let voided = [
            pass(selector_pass()),
            stage(11, Some(StageOutcome::Fail), selector_pass()),
        ];
        for (name, stages, need, base, worker) in [
            (
                "admitted selector pass",
                vec![pass(selector_pass())],
                Need::Submit,
                "mb",
                true,
            ),
            (
                "restack read",
                vec![pass(selector_pass())],
                Need::Restack,
                "mb",
                true,
            ),
            (
                "class-uncovered local pass",
                vec![pass(uncovered())],
                Need::Submit,
                "mb",
                true,
            ),
            (
                "imported from its run directory",
                vec![imported(selector_pass())],
                Need::Submit,
                "mb",
                false,
            ),
            (
                "another comparison",
                vec![pass(selector_pass())],
                Need::Submit,
                "head",
                false,
            ),
            (
                "classified from another base",
                vec![other_class],
                Need::Submit,
                "mb",
                false,
            ),
            (
                "voided by a later failure",
                voided.to_vec(),
                Need::Submit,
                "mb",
                false,
            ),
            (
                "round need",
                vec![pass(selector_pass())],
                Need::Round,
                "mb",
                false,
            ),
            (
                "queue deferral",
                vec![pass(ci_only(Some("mb")))],
                Need::Submit,
                "mb",
                true,
            ),
            (
                "queue deferral over another base",
                vec![pass(ci_only(Some("mb")))],
                Need::Submit,
                "head",
                false,
            ),
            (
                "CI-only row never deferred",
                vec![pass(ci_only(None))],
                Need::Submit,
                "mb",
                false,
            ),
            (
                "imported queue deferral",
                vec![imported(ci_only(Some("mb")))],
                Need::Submit,
                "mb",
                false,
            ),
        ] {
            let read = read(
                &stages,
                &[],
                &ReadProof {
                    round: None,
                    ..ask(need, "t1", Some(base))
                },
                &declaration,
                &mut |_| None,
                &mut |_| None,
            );
            assert_eq!(read.authorizes_publication(), worker, "{name}: {read:?}");
            assert_eq!(
                read.rows.first().is_some_and(|row| row.worker_pass),
                worker,
                "{name}: {read:?}"
            );
        }
    }

    /// A reused conflict pass carries required CI pending for the restacked
    /// head; an admitted exact-tree selector pass at that head still answers.
    #[test]
    fn a_conflict_skip_gives_way_to_the_admitted_workers_exact_pass() {
        let declaration = Declaration {
            selector_cmd: Some("sel".into()),
            ci_declared: true,
            ..range_declared()
        };
        let selector_pass = |tree: &str, head: &str, base: &str, start| {
            let mut proof = proof(ValidateMode::Ci, tree, base);
            proof.head = head.into();
            proof.scoped = true;
            proof.cmd = "sel".into();
            proof.class_base = Some(base.into());
            stage(start, Some(StageOutcome::Pass), proof)
        };
        let conflict = selector_pass("validated", "head-validated", "old-main", 10);
        let exact = selector_pass("restacked", "head-restacked", "new-main", 20);
        let previous_base = || Some("old-main".to_owned());
        let evidence = [RestackEvidence {
            skip: RestackSkip {
                head: "head-restacked".into(),
                validated_head: "head-validated".into(),
                conflict: Some(ConflictSkip {
                    base: "new-main".into(),
                    run_dir: conflict.run_dir.clone().unwrap(),
                }),
            },
            previous_base: &previous_base,
            matches_tree: &|_| true,
        }];
        for (name, stages, worker) in [
            ("reused conflict pass alone", vec![conflict.clone()], false),
            (
                "with the exact pass",
                vec![conflict.clone(), exact.clone()],
                true,
            ),
        ] {
            let read = read(
                &stages,
                &evidence,
                &ReadProof {
                    head: Some("head-restacked".into()),
                    round: None,
                    ..ask(Need::Submit, "restacked", Some("new-main"))
                },
                &declaration,
                &mut |_| None,
                &mut |_| None,
            );
            assert_eq!(read.proof, Verdict::Pending, "{name}: {read:?}");
            assert_eq!(read.authorizes_publication(), worker, "{name}: {read:?}");
        }
    }
}
