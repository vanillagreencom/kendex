//! The lane transitions: a lane admitted against the fleet cap and opened
//! `preparing` with its launch intent, a close asked for on a ground that
//! authorizes it, a park, a reservation and its release, an effect's phase
//! written onto its open intent, and the arms of `record-outcome` that move
//! a lane when its launch or close ends.

use agent_runtime::record::{self, Document};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use agent_runtime::clock;
use agent_runtime::confine;
use agent_runtime::harness::{Harness, PermissionMeaning};
use agent_runtime::launch::Permission;
use agent_runtime::process::Identity;
use agent_runtime::protocol::Outcome;
use agent_runtime::reading::Reading;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

mod lane_obligations;

pub(super) use lane_obligations::record_lane_progress;
pub use lane_obligations::{
    LaneDischarged, LaneObligation, LaneObligationRecord, RecordLaneProgress, WORKTREE_KEPT,
    WORKTREE_MAIL_KEPT,
};

use super::accounts;
use super::admission::{self, Admission, ScopeRange};
use super::occupancy::{self, CLOUD_KIND, Host, Identities, Occupancy, Read};
use super::{
    Effect, Report, Standing, TargetMoved, lane_at, lane_doc_mut, lanes, open_intent,
    string_or_null,
};
use crate::error::{Error, Result, RetiredEnd, WalledWindow};
use crate::settings::{CLOUD_LANE_CAP_KEY, LANE_CAP_KEY, Settings};
use crate::state::{
    self, CloseGround, CloseKind, DoneSandbox, FleetState, Lane, LaneMembers, LaneStatus,
    ModelClass, Reservation, Selection, TerminalVerdict,
};
use crate::watch::heartbeat::{LAUNCH_PRIORITY, LAUNCH_PRIORITY_AT, launch_priority};
use agent_runtime::accounts::{Naming, PickAnswer, PickRequest, ReadTime};
use agent_runtime::intent::{EffectOp, Phase, PrincipalKeys, Role};
use agent_runtime::intent::{Intent, LaunchIdentity, TmuxOpened};
use agent_runtime::journal::{self, Env, RecordOutcome, intents};
use agent_runtime::journal::{new_intent, push_intent};

/// Open a lane for an item: judge the fleet cap, write its record as
/// `preparing` and the intent to launch it. On a relaunch every optional
/// field left out keeps the record's value, bar `host` and `kind`, which
/// are always the launch's own, and `permission`, which the confirm clears
/// where the confirmed harness cannot carry the kept word; `harness`,
/// `account`, `model` and `effort` reach the record only when the launch
/// confirms, since the session that runs is the one that confirmed; on a first
/// launch the record carries them from the start. `host` names where the
/// lane runs: nothing for a window on this machine, `claude-cloud` for a
/// cloud session, else a provider's path; `kind` left out follows it
/// (`local`, `claude-cloud`, `ssh`), and `surface` is `tmux`, the one
/// surface a lane has. `exclude_account` is the account a wall spent: a
/// launch whose `account` canonicalizes to it is refused. `over_cap` admits
/// the launch past the cap and is recorded. `judge_account` asks the
/// accounts judge for the named account's room before the admission, the
/// gate on a lane the caller named rather than one a pick answered; left
/// out, the account is taken as a pick's answer, judged already. `refresh`
/// marks a refresh lane, whose brief runs `kendex refresh` or `kendex
/// apply` with `--lane-refresh`: the launch writes the refresh record the
/// drift hooks read. `permission` is the harness's permission word the
/// lane runs under, spelled as agent-runtime's table spells it (one word,
/// or `FLAG VALUE` as two) and recorded on the lane; left out, the launch
/// runs the settings' posture, and a word the table lacks is refused
/// before any intent. `obligation` is the item's accepted lineage, written
/// onto a record that carries none; one that differs from the record's is
/// refused `obligation-conflict` before any intent. A first launch that
/// states none and names `repo` records the item as its own parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchLane {
    pub item: String,
    pub harness: String,
    pub mail_root: String,
    #[serde(default)]
    pub permission: Option<String>,
    #[serde(default)]
    pub tracker: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// The model class the assignment runs at, one of kendex's four class
    /// words, and the reason stated for it. A first launch names both and a
    /// relaunch both or neither; one naming neither runs at the record's.
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub class_reason: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub over_cap: Option<String>,
    #[serde(default)]
    pub exclude_account: Option<String>,
    #[serde(default)]
    pub judge_account: bool,
    #[serde(default)]
    pub refresh: bool,
    /// The overseer authorizes the owner's live display, which the brief
    /// declares the task needs. Recorded as `desktop` and kept by every
    /// later launch of the lane, a relaunch or a recovery that does not
    /// name it included.
    #[serde(default)]
    pub desktop: bool,
    /// A VM task may use the host's KVM device for the life of the lane.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kvm: bool,
    /// The lane ships no repository change, so its admission holds no path
    /// and reads no launch blocker of its item. On this machine its
    /// confinement binds the checkout read-only bar its `tmp` scratch; on
    /// an ssh host only `record-push` refuses its push, and a direct `git
    /// push` passes. A retained read-only record needs an explicit false
    /// and fresh writing admission to lift the hold. A cloud session, or
    /// a local harness this machine cannot confine, refuses
    /// `read-only-unconfined`.
    #[serde(
        default,
        deserialize_with = "LaunchLane::deserialize_read_only",
        skip_serializing_if = "Option::is_none"
    )]
    pub read_only: Option<bool>,
    /// The opening instruction, read by the harness at its start. Not a
    /// record field: the effect carries it to the launch, and the
    /// admission reads the paths it names.
    #[serde(default)]
    pub brief_file: Option<PathBuf>,
    /// The checkout the change-scope paths are read in, for `scope_range`.
    #[serde(default)]
    pub repo_dir: Option<PathBuf>,
    /// The diff range whose changed paths join the touched set.
    #[serde(default)]
    pub scope_range: Option<ScopeRange>,
    /// The paths the brief names in scope as append-only additions: a
    /// holder of one does not hold the launch. Recorded as `in_scope`.
    #[serde(default)]
    pub in_scope: Vec<String>,
    #[serde(default)]
    pub obligation: Option<Obligation>,
}

/// The item's original obligation as the overseer's accepted launch or
/// transfer mapping states it, or as a first launch naming none records it
/// for a fresh item, the item its own parent; recorded as
/// `lanes[].obligation` for the cycle reader: the four keys, each present,
/// the parent pair named together or null together. Nothing else maps it:
/// a tracker's current parent is no original mapping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ObligationKeys")]
pub struct Obligation {
    repo: String,
    item: String,
    parent_repo: Option<String>,
    parent_item: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObligationKeys {
    repo: String,
    item: String,
    // A nullable key the request must still name: serde's own reading
    // of an `Option` would take a missing key as null.
    #[serde(deserialize_with = "Option::deserialize")]
    parent_repo: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    parent_item: Option<String>,
}

impl TryFrom<ObligationKeys> for Obligation {
    type Error = &'static str;

    fn try_from(keys: ObligationKeys) -> std::result::Result<Self, Self::Error> {
        if keys.parent_repo.is_some() != keys.parent_item.is_some() {
            return Err("an obligation names parent_repo and parent_item together or neither");
        }
        Ok(Obligation {
            repo: keys.repo,
            item: keys.item,
            parent_repo: keys.parent_repo,
            parent_item: keys.parent_item,
        })
    }
}

impl LaunchLane {
    /// Where the lane runs, as the record spells it: `host` empty or
    /// `local` is a window on this machine, recorded as no host.
    pub(crate) fn host(&self) -> Option<&str> {
        self.host
            .as_deref()
            .filter(|h| !h.is_empty() && *h != "local")
    }

    pub(crate) fn hosted(&self) -> bool {
        self.host().is_some_and(|host| host != CLOUD_KIND)
    }

    pub(crate) fn local_copilot(&self) -> bool {
        self.host().is_none() && Harness::parse(&self.harness) == Some(Harness::Copilot)
    }

    /// Why the launch's harness runs outside this machine's confinement,
    /// `None` where it runs inside: a hosted or cloud lane runs under its
    /// host's, and a local one under the launch's answer for its harness
    /// here, with Copilot's capability read before the transition.
    pub(crate) fn unconfined_cause(
        &self,
        copilot: Option<&confine::CopilotLaunch>,
    ) -> Result<Option<String>> {
        if self.host().is_some() {
            return Ok(Some("hosted".to_owned()));
        }
        let harness = Harness::named(&self.harness)?;
        let answer = copilot.map_or_else(
            || confine::answer(confine::Host::this(), harness),
            confine::CopilotLaunch::confinement,
        );
        Ok(match answer {
            confine::Answer::Confined => None,
            confine::Answer::Unconfined { cause } => Some(
                serde_json::to_value(cause)?
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
        })
    }

    /// Why nothing holds a read-only launch to shipping no repository
    /// change, `None` where something does: a cloud session runs no orch
    /// runtime that could refuse its push, an ssh-hosted lane's
    /// `record-push` refuses its publishing modes, an advisory hold a
    /// direct `git push` passes, and a local one is held by this machine's
    /// confinement.
    fn read_only_unheld_cause(
        &self,
        copilot: Option<&confine::CopilotLaunch>,
    ) -> Result<Option<String>> {
        if self.kind() == CLOUD_KIND {
            return Ok(Some("cloud".to_owned()));
        }
        match self.host() {
            Some(_) => Ok(None),
            None => self.unconfined_cause(copilot),
        }
    }

    /// Keep omission distinct from false while requiring a boolean when
    /// the request names the field.
    fn deserialize_read_only<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Option<bool>, D::Error> {
        bool::deserialize(deserializer).map(Some)
    }

    /// A retained record can lift its hold only on an explicit request.
    pub(super) fn judged_read_only(
        &self,
        recorded: Option<&Lane>,
        copilot: Option<&confine::CopilotLaunch>,
    ) -> Result<bool> {
        let read_only = recorded
            .filter(|lane| lane.status != LaneStatus::Done)
            .map_or(self.read_only == Some(true), |lane| {
                lane.read_only && self.read_only != Some(false)
            });
        if read_only && let Some(cause) = self.read_only_unheld_cause(copilot)? {
            return Err(Error::from(agent_runtime::Error::refused(
                "read-only-unconfined",
                &[
                    ("item", &self.item),
                    ("harness", &self.harness),
                    ("cause", &cause),
                ],
            )));
        }
        Ok(read_only)
    }

    /// The host kind the record carries: the request's word, else the one
    /// its host implies.
    fn kind(&self) -> &str {
        match (self.kind.as_deref(), self.host()) {
            (Some(kind), _) => kind,
            (None, None) => "local",
            (None, Some(CLOUD_KIND)) => CLOUD_KIND,
            (None, Some(_)) => "ssh",
        }
    }

    /// The permission word as the launch line takes it, split at its
    /// blanks.
    pub fn permission_words(&self) -> Vec<String> {
        self.permission
            .as_deref()
            .map(|p| p.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// The permission choice as the record carries it: the line's words
    /// joined by one blank, so a relaunch composed from the record (the
    /// model-switch recovery) runs the replacement under the same choice;
    /// `None` where the launch runs the settings' posture.
    fn permission_recorded(&self) -> Option<String> {
        let words = self.permission_words();
        (!words.is_empty()).then(|| words.join(" "))
    }

    fn permission_meaning(&self) -> std::result::Result<Option<PermissionMeaning>, ()> {
        permission_meaning_on(&self.harness, &self.permission_words())
    }

    /// The record's `allow_all`: whether a Copilot lane's line grants the
    /// full allow-all mode, which a policy block can take away; `None` on
    /// every other harness, and where no posture is known to judge by.
    fn allow_all(&self, posture: Option<Permission>) -> Option<bool> {
        if Harness::parse(&self.harness) != Some(Harness::Copilot) {
            return None;
        }
        let narrower = matches!(
            self.permission_meaning(),
            Ok(Some(PermissionMeaning::Narrower))
        );
        posture.map(|posture| posture == Permission::Bypass && !narrower)
    }

    /// The optional fields a relaunch writes at `preparing`, in the lane
    /// record's order.
    fn prepared(&self) -> [(&'static str, &Option<String>); 4] {
        [
            ("tracker", &self.tracker),
            ("repo", &self.repo),
            ("surface", &self.surface),
            ("over_cap", &self.over_cap),
        ]
    }

    /// The lineage a first launch stating none records: a fresh item, its
    /// own parent, in the repository the record names, spelled in both
    /// places as a stated object's canonical slug is. A replacement states
    /// its predecessor's object at its launch, so one stating none is
    /// fresh. No `repo`, no lineage: none is read from a title, a parent or
    /// the checkout.
    fn own_obligation(&self) -> Option<Obligation> {
        self.repo.as_deref().map(|repo| {
            let repo = repo.to_ascii_lowercase();
            Obligation {
                repo: repo.clone(),
                item: self.item.clone(),
                parent_repo: Some(repo),
                parent_item: Some(self.item.clone()),
            }
        })
    }

    /// The fields the launch writes when it confirms, with the class it
    /// runs at, and whether the launch re-enters a standing record.
    fn selection(&self, relaunch: bool, (class, class_reason): (ModelClass, String)) -> Selection {
        Selection {
            harness: self.harness.clone(),
            account: self.account.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            permission: self.permission_recorded(),
            class,
            class_reason,
            relaunch,
        }
    }

    /// The class the launch runs at and its reason: the request's pair, or
    /// on a relaunch naming neither the record's. Anything else, a word that
    /// is no class word included, is refused `launch-class-missing`: no
    /// lane runs an assignment whose class nobody stated.
    fn class_stated(&self, record: Option<&Lane>) -> Result<(ModelClass, String)> {
        let stated = |word: &Option<String>| {
            word.as_deref()
                .filter(|w| !w.trim().is_empty())
                .map(str::to_owned)
        };
        let pair = match (stated(&self.class), stated(&self.class_reason)) {
            (Some(word), Some(reason)) => ModelClass::parse(&word).map(|class| (class, reason)),
            (None, None) => record.and_then(|lane| Some((lane.class?, lane.class_reason.clone()?))),
            (Some(_), None) | (None, Some(_)) => None,
        };
        pair.ok_or_else(|| {
            let accepted = [
                ModelClass::Top,
                ModelClass::Standard,
                ModelClass::Light,
                ModelClass::Fast,
            ]
            .map(ModelClass::word)
            .join(",");
            Error::from(agent_runtime::Error::refused(
                "launch-class-missing",
                &[
                    ("item", &self.item),
                    ("harness", &self.harness),
                    ("accepted", &accepted),
                ],
            ))
        })
    }

    /// A launch naming no model runs the harness's default, which shows no
    /// class: refused `class-unverified` naming the class and the harness.
    /// A named model stands as the class's: no harness's list of the models
    /// an account may run is read, and a Claude alias resolves in Claude
    /// Code itself, whose model switch the turn end catches.
    fn class_shown(&self, class: ModelClass) -> Result<()> {
        if self.model.as_deref().is_some_and(|m| !m.is_empty()) {
            return Ok(());
        }
        Err(Error::from(agent_runtime::Error::refused(
            "class-unverified",
            &[("class", class.word()), ("harness", &self.harness)],
        )))
    }

    /// A launch below `standard` of an item whose attempt below it missed is
    /// refused `launch-class-missed`, naming that miss: the work runs at
    /// `standard` or above until such a launch confirms.
    fn miss_held(&self, class: ModelClass, record: Option<&Lane>) -> Result<()> {
        match record.and_then(|lane| lane.class_missed.as_ref()) {
            Some(miss) if class.below_standard() => {
                Err(Error::from(agent_runtime::Error::refused(
                    "launch-class-missed",
                    &[
                        ("item", &self.item),
                        ("class", miss.class.word()),
                        ("cause", &miss.cause),
                    ],
                )))
            }
            Some(_) | None => Ok(()),
        }
    }
}

/// The tracker's terminal verdict on the lane's item, carried as evidence
/// by the package that read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Terminal {
    pub verdict: TerminalVerdict,
    pub source: String,
}

/// An explicit disposition that ends the attempt with no landing while the
/// item stays open. `interrupt` stops the harness mid-turn, its idle proof
/// not asked for: the session it runs is unusable, as after a model switch.
/// `park` is the judged park whose sandbox stop follows the close.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoLanding {
    pub reason: String,
    pub source: String,
    #[serde(default)]
    pub interrupt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park: Option<OwedPark>,
}

/// Ask for a lane's owned processes and window to be closed. Without a
/// ground the lane must read exited; `terminal` closes it whatever it reads;
/// `no_landing` retires the attempt on idle-or-gone proof and keeps the
/// item's work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseOwnedResources {
    pub item: String,
    #[serde(default)]
    pub terminal: Option<Terminal>,
    #[serde(default)]
    pub no_landing: Option<NoLanding>,
    /// The lane judged ended while its item stays open (`CloseGround::Ended`):
    /// it closes done with the item's files kept, whatever the harness reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
    /// The harness, tracker and repository a close names for a record that
    /// carries none: each fills only an empty field, and one that
    /// contradicts the record refuses `record-invalid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<CloseIdentity>,
    /// The merge cycle the close records on the lane when it confirms
    /// (`ops::cycle`), with the fleet-log rows it prints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<state::CycleRow>,
    /// The landing the close gave up, the fleet-log row it writes when it
    /// confirms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposed: Option<state::LandingDisposal>,
    /// The checklist gap to report even if a person confirms the close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_gap: Option<state::CloseBoxGap>,
    /// The named pull request that produced the gap, including a disposed
    /// attempt whose tracker update could not be confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_gap_delivery: Option<state::BoxDelivery>,
    /// The exact pull request of an admitted checklist. On a result
    /// request this attests a readable check for that delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_check_delivery: Option<state::BoxDelivery>,
}

impl CloseOwnedResources {
    fn recorded_box_delivery(&self) -> Option<state::BoxDelivery> {
        self.box_gap_delivery
            .as_ref()
            .or(self.box_check_delivery.as_ref())
            .cloned()
    }

    /// The kind the request asks: a no-landing disposition keeps the
    /// sandbox, for its park where it carries one; any other ground ends it.
    fn kind(&self) -> CloseKind {
        match &self.no_landing {
            Some(NoLanding { park: Some(_), .. }) => CloseKind::Park,
            Some(NoLanding { park: None, .. }) => CloseKind::Keep,
            None => CloseKind::Full,
        }
    }
}

/// A close of another kind can hand an eligible preservation refusal to a
/// keep. The transition repeats that check under the fleet lock.
pub(crate) fn preservation_keep_handoff<'a>(
    path: &Path,
    doc: &Document,
    intents: &'a [Intent],
    lane: &Lane,
    asked: CloseKind,
    env: &Env,
) -> Result<Option<&'a str>> {
    let Some(intent) = intents
        .iter()
        .find(|i| i.target == lane.item && i.open())
        .filter(|i| i.op == EffectOp::CloseResources)
    else {
        return Ok(None);
    };
    let open = CloseKind::of(LaneMembers::of(path, intent)?.close.as_ref());
    if open == asked {
        return Ok(None);
    }
    if can_replace_held_close(path, doc, lane, intent, open, asked, env)? {
        return Ok(Some(&intent.id));
    }
    Err(close_kind_differs(intent, open, asked))
}

fn can_replace_held_close(
    path: &Path,
    doc: &Document,
    lane: &Lane,
    intent: &Intent,
    open: CloseKind,
    asked: CloseKind,
    env: &Env,
) -> Result<bool> {
    Ok(open == CloseKind::Full
        && asked == CloseKind::Keep
        && lane.provider_hosted()
        && intent.outcome == Outcome::Unconfirmed
        && crate::effects::preservation_held(&intent.target, intent.observation.as_ref())?
        && LaneObligationRecord::of(path, intent)?.is_none_or(|owed| owed.mail_power.is_none())
        && (intent.owner == env.owner
            || matches!(agent_runtime::effects::owner(intent), Reading::Gone))
        && matches!(
            intent_lane(path, doc, intent, None)?,
            IntentTarget::Current { .. }
        ))
}

fn close_kind_differs(intent: &Intent, open: CloseKind, asked: CloseKind) -> Error {
    Error::CloseKindDiffers {
        item: intent.target.clone(),
        intent: intent.id.clone(),
        open: open.word(),
        asked: asked.word(),
    }
}

/// Retire the old preservation reply in the same write that claims the
/// retry. The dispatched close can outlive its caller, so only a fresh
/// refusal can prove the provider stopped before tearing down the sandbox.
fn own_close_retry(path: &Path, doc: &mut Document, intent: &mut Intent, env: &Env) -> Result<()> {
    let owner = env
        .owner
        .as_ref()
        .ok_or(agent_runtime::Error::OwnerUnreadable {
            op: EffectOp::CloseResources.word(),
        })?;
    let new_owner = intent.owner.as_ref() != Some(owner);
    if new_owner && !matches!(agent_runtime::effects::owner(intent), Reading::Gone) {
        return Err(agent_runtime::Error::IntentOpen {
            intent: intent.id.clone(),
            op: intent.op.word(),
            target: intent.target.clone(),
        }
        .into());
    }
    let changed = match intent.observation.as_mut() {
        Some(observation) => crate::effects::retire_preserve_refusal(&intent.target, observation)?,
        None => false,
    };
    if !new_owner && !changed {
        return Ok(());
    }
    let (index, _) = journal::find_intent(path, doc, &intent.id)?;
    let rows = record::array_mut(path, doc, "intents")?;
    let row = record::element_mut(path, rows, index, "intents")?;
    if new_owner {
        record::set(row, "owner", serde_json::to_value(owner)?);
        intent.owner = Some(owner.clone());
    }
    if changed && let Some(observation) = intent.observation.as_ref() {
        record::set(row, "observation", observation.clone());
    }
    Ok(())
}

/// The reading an ended close rests on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub source: String,
}

/// The identity fields a close supplies for a record that left them empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The done attempt seen by the close-lane preflight. Only an internal
    /// request can carry it into the transition.
    #[serde(skip)]
    pub(crate) done_sandbox: Option<DoneSandbox>,
    #[serde(skip)]
    pub(crate) mail_guard: bool,
    /// The attempt whose merge or exit the close read before acting.
    #[serde(skip)]
    pub(crate) close_attempt: Option<state::CloseAttempt>,
    #[serde(skip)]
    pub(crate) delivery_proof: Option<state::DeliveryProof>,
    #[serde(skip)]
    pub(crate) legacy_delivery_recovery: Option<state::CloseAttempt>,
    #[serde(skip)]
    pub(crate) close_completion: Option<TerminalVerdict>,
    #[serde(skip)]
    pub(crate) checklist_pending: Option<bool>,
    #[serde(skip)]
    pub(crate) box_gap_comment: Option<state::BoxGapComment>,
    #[serde(skip)]
    pub(crate) retry_close: Option<String>,
    /// The open close intent whose sandbox the fleet reconcile proved gone,
    /// named by the watch's resume: only that close may take the recorded
    /// `waits-for-watch` handoff (`effects::close_resumes`). Read from a
    /// `close-lane` request, never written into a record.
    #[serde(default, skip_serializing)]
    pub(crate) watch_resume: Option<String>,
    /// The preservation refusal observed before the keep took ownership.
    #[serde(skip)]
    pub(crate) replace_preservation: Option<String>,
}

/// The close verb (`effects::close`): one lane ended by what its record and
/// its host say, its harness stopped by its recorded identity and through
/// its provider, its item's files archived and removed where its tracker
/// ended it, its sandbox closed, kept or parked, its record moved, and the
/// merge cycle the delivery names written with the close.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseLane {
    pub item: String,
    #[serde(default)]
    pub mode: CloseMode,
    #[serde(default, flatten)]
    pub identity: CloseIdentity,
    /// The merge the lane delivered, where the caller read it (the watch's
    /// merged index, the overseer's direct push): the cycle the close
    /// records, and the delivery a merged-and-gone close rests on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    /// An explicit recovery of an already merged phase after a relaunch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recover_close_out: bool,
    /// The caller needs a current merge and close-out to authorize teardown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_merge: bool,
    /// What the caller decided of a landing the close could not record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
}

/// A caller's decision on a landing: `disposed` gives up the record or the
/// boxes the close could not settle, under its authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Landing {
    pub disposed: state::LandingDisposal,
}

/// What the close does: end the lane (`close`), end its harness and keep
/// its sandbox (`keep-sandbox`), park its wait or hold (`park`), print the
/// tracker's verdict alone (`terminal-state`), or close only where that
/// verdict is terminal (`if-terminal`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloseMode {
    #[default]
    Close,
    KeepSandbox,
    Park(ParkWait),
    TerminalState,
    IfTerminal,
}

/// What a park waits on: a pull request, the lane's own, a dependency, or
/// both, a dependency in another repository naming it; or the lane's own
/// open mailbox ask, whose answer the overseer sends once it relaunches it;
/// or a hold with no wait, returned only by a hand relaunch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkWait {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hold: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_pr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
}

/// A park owed on a stopped lane: the wait it asked and the head its judge
/// read. A stopped lane runs no session, so nothing moves that head, its
/// clean status or its mailbox's asks until a relaunch; its completion takes
/// the head from here and reads its sandbox for nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwedPark {
    #[serde(flatten)]
    pub wait: ParkWait,
    pub head: String,
}

impl ParkLane {
    /// The mark this judged park leaves owed until its sandbox stop confirms.
    pub fn owed_mark(&self) -> OwedPark {
        OwedPark {
            wait: ParkWait {
                hold: self.hold,
                pr: self.pr,
                until_pr: self.until_pr,
                until_repo: self.until_repo.clone(),
                ask: self.ask.clone(),
            },
            head: self.head.clone(),
        }
    }
}

/// A lane's delivery: its merged pull request, or a direct push's commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Delivery {
    Pr {
        pr: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    Commit {
        commit: String,
    },
}

impl Delivery {
    pub(crate) fn from_cycle_value(cycle: &Value) -> Option<Self> {
        if let Some(pr) = cycle["pr"].as_u64() {
            return Some(Self::Pr {
                pr,
                repo: cycle["repo"].as_str().map(str::to_owned),
            });
        }
        let commit = cycle["commit"]
            .as_str()
            .filter(|commit| !commit.is_empty())?;
        Some(Self::Commit {
            commit: commit.to_owned(),
        })
    }

    pub(crate) fn with_repo(self, fallback: Option<&str>) -> Self {
        match self {
            Self::Pr { repo, pr } => Self::Pr {
                repo: repo.as_deref().or(fallback).map(str::to_ascii_lowercase),
                pr,
            },
            commit => commit,
        }
    }
}

/// Record a hosted lane parked: its clean merge wait ended with its disk
/// kept, as `close-lane`'s park records it after the sandbox stop. The
/// sandbox stop itself is the host adapter's, so the lane
/// must already read `stopped`; a local lane has no sandbox to park.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParkLane {
    pub item: String,
    pub head: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hold: bool,
    #[serde(default)]
    pub pr: Option<u64>,
    #[serde(default)]
    pub until_pr: Option<u64>,
    #[serde(default)]
    pub until_repo: Option<String>,
    /// The lane's open ask the park waits on.
    #[serde(default)]
    pub ask: Option<String>,
    /// A finite hold on the lane's cap slot through the park, where the
    /// caller wants one; parked disk alone charges nothing.
    #[serde(default)]
    pub reservation: Option<Reservation>,
    /// The park recorded owed before its sandbox stop: the record stays
    /// stopped with its sandbox standing and the wait kept, so a stop that
    /// fails leaves the park for the watch to complete.
    #[serde(default)]
    pub owed: bool,
}

/// Hold a lane's cap slot deliberately until `until`, an ISO 8601 UTC stamp
/// after now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReserveLane {
    pub item: String,
    pub reason: String,
    pub until: String,
}

/// Drop the reservation of one attempt of a lane, named by its
/// `session_since`: a request bound to an earlier attempt changes nothing.
/// Repeating it is a no-op.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseLane {
    pub item: String,
    pub session_since: String,
    /// A late recovery receipt may release only the hold its own close wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Record how far an open effect has got: its phase and the pane it holds,
/// written before the effect waits on its next step. Refused
/// on an intent that has ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordPhase {
    pub intent_id: String,
    pub phase: Phase,
}

/// A lane written `preparing` with its launch intent, and what charged the
/// cap when it was admitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneLaunched {
    pub lane: Lane,
    pub effect: Effect,
    pub admission: Occupancy,
}

/// A first launch the admission joined to a running lane before its review
/// (`joined holder=<item>`): no record, no intent and no slot of its own;
/// `lane` is the holder's record as the join wrote it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneJoined {
    pub item: String,
    pub holder: String,
    pub lane: Lane,
}

/// A close asked for, with the lane as it stands until the stop confirms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseRequested {
    pub lane: Lane,
    pub effect: Effect,
}

/// A lane recorded parked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneParked {
    pub lane: Lane,
    /// False when the record already read parked.
    pub parked_now: bool,
}

/// A reservation written on a lane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneReserved {
    pub lane: Lane,
}

/// A reservation dropped, or found already gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneReleased {
    pub lane: Lane,
    pub released_now: bool,
}

/// A phase written onto its open intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseRecorded {
    pub intent: Intent,
}

/// The lane row's member naming the canonical common git folder of the
/// checkout its registration read: with the overseer's own, the one folder
/// a close trusts the lane's worktree to belong to.
pub(crate) const CHECKOUT_COMMON: &str = "checkout_common";

/// The lane row's [`CHECKOUT_COMMON`], its one writer: `common`, the folder
/// the binding read from the checkout at `r.mail_root`, where no lane could
/// have planted it, else none. A folder under another `.git` (a lane may
/// write its checkout's common folder), under the lane's root, or under a
/// folder its grants make writable beside its checkout is not recorded,
/// nor one judged against no settings or an unread grant: the close then
/// trusts the overseer's own folder alone.
fn record_checkout_common(lane: &mut Document, common: Option<&Path>, r: &LaunchLane, host: &Host) {
    let root = Path::new(&r.mail_root);
    let trusted = common.filter(|common| {
        host.accounts.is_some_and(|settings| {
            checkout_common_trusted(settings, root, common)
                && (r.host().is_some()
                    || crate::marker::registered(root, Some(common))
                        .is_ok_and(|checkout| admission::standard_main(&checkout).is_ok()))
        })
    });
    match trusted.and_then(Path::to_str) {
        Some(common) => record::set(lane, CHECKOUT_COMMON, common),
        None => {
            record::delete(lane, CHECKOUT_COMMON);
        }
    }
}

pub(super) fn checkout_common_trusted(settings: &Settings, root: &Path, common: &Path) -> bool {
    checkout_common_independent(settings, root, common, true)
}

pub(super) fn checkout_common_independent(
    settings: &Settings,
    root: &Path,
    common: &Path,
    include_configured: bool,
) -> bool {
    let Ok(beside) = crate::effects::writable_beside_checkout(settings, include_configured) else {
        return false;
    };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let nested = common.parent().is_some_and(|parent| {
        parent
            .iter()
            .any(|part| part.to_str().is_some_and(|name| name.ends_with(".git")))
    });
    !nested
        && !std::iter::once(root)
            .chain(beside)
            .any(|w| common.starts_with(w))
}

/// The record a first launch appends, in the lane record's key order with
/// `null` where the launch knows no value, the order every reader of the
/// fleet record meets. `permission` is the permission choice the line
/// carries, `allow_all` the Copilot grant, `tier` and `tier_inputs` what
/// the brief states of the item's tier, `class` and `class_reason` the
/// class the launch stated.
fn new_lane_record(
    r: &LaunchLane,
    at: &str,
    allow_all: Option<bool>,
    tier: &Tier,
    (class, class_reason): (ModelClass, &str),
) -> Value {
    json!({
        "item": r.item,
        "tracker": string_or_null(&r.tracker),
        "repo": string_or_null(&r.repo),
        "harness": r.harness,
        "window": Value::Null,
        "account": string_or_null(&r.account),
        "host": r.host().map_or(Value::Null, Value::from),
        "kind": r.kind(),
        "mail_root": r.mail_root,
        "surface": r.surface.as_deref().unwrap_or("tmux"),
        "model": string_or_null(&r.model),
        "effort": string_or_null(&r.effort),
        "class": class.word(),
        "class_reason": class_reason,
        "permission": r.permission_recorded(),
        "session_id": Value::Null,
        "session_since": at,
        (state::PHASE_SINCE): at,
        "launched_at": at,
        "running_at": Value::Null,
        "status": LaneStatus::Preparing.word(),
        "over_cap": string_or_null(&r.over_cap),
        "allow_all": allow_all,
        "tier": tier.tier,
        "tier_inputs": tier.inputs(),
        "launch": Value::Null,
    })
}

/// What a launch states of its item's tier: the workflow verb its brief
/// opens with (`start` is the standard tier), else the one tier line
/// the brief carries whole, and the inputs that line names. A launch that
/// states none records `null`: it judges no tier it did not read.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tier {
    tier: Option<&'static str>,
    estimate: Option<u64>,
    delta: Option<u64>,
    paths: Option<u64>,
}

impl Tier {
    /// The brief's tier: the verb where the run text opens the orch
    /// workflow with one (`/orch`, `/skill:orch`, `$orch` or `execute the
    /// orch`, then `micro`, `small` or `start`), with the first tier
    /// line's inputs; else the tier and inputs of the brief's one whole
    /// tier line, none where it has none or two that differ. A cloud
    /// session runs no orch workflow, so its text is read for the line
    /// alone.
    fn of(brief: &str, cloud: bool) -> Tier {
        let verb = if cloud { None } else { workflow_verb(brief) };
        let line = match verb {
            Some(_) => brief
                .match_indices("tier=")
                .find_map(|(at, _)| tier_line(&brief[at..])),
            None => {
                let whole: BTreeSet<TierLine> = brief
                    .lines()
                    .filter_map(|line| {
                        let line = line.trim();
                        tier_line(line).filter(|parsed| parsed.len == line.len())
                    })
                    .collect();
                (whole.len() == 1)
                    .then(|| whole.into_iter().next())
                    .flatten()
            }
        };
        let tier = match verb {
            Some("start") => Some("standard"),
            Some(verb) => Some(verb),
            None => line.as_ref().map(|l| l.tier),
        };
        Tier {
            tier,
            estimate: line.as_ref().and_then(|l| l.estimate),
            delta: line.as_ref().and_then(|l| l.delta),
            paths: line.as_ref().map(|l| l.paths),
        }
    }

    fn inputs(&self) -> Value {
        json!({"estimate": self.estimate, "delta": self.delta, "paths": self.paths})
    }
}

/// One tier line as a brief states it: `tier=T brief=B cause=...
/// estimate=N|- delta=N|- paths=N`, `len` the bytes it spans.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct TierLine {
    tier: &'static str,
    estimate: Option<u64>,
    delta: Option<u64>,
    paths: u64,
    len: usize,
}

/// The tier line at the start of `text`, where one stands.
fn tier_line(text: &str) -> Option<TierLine> {
    let tiers: [&'static str; 3] = ["micro", "small", "standard"];
    let rest = text.strip_prefix("tier=")?;
    let tier = tiers
        .iter()
        .copied()
        .find(|t| rest.starts_with(t) && rest[t.len()..].starts_with(" brief="))?;
    let rest = &rest[tier.len() + " brief=".len()..];
    let brief = ["micro", "small", "start"]
        .iter()
        .find(|b| rest.starts_with(*b) && rest[b.len()..].starts_with(" cause="))?;
    let rest = &rest[brief.len() + " cause=".len()..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    let cause_at = rest[..line_end].find(" estimate=")?;
    let rest = &rest[cause_at + " estimate=".len()..];
    let count = |rest: &str| -> Option<(Option<u64>, usize)> {
        if let Some(after) = rest.strip_prefix('-') {
            return Some((None, rest.len() - after.len()));
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0).then(|| (rest[..digits].parse().ok(), digits))
    };
    let (estimate, used) = count(rest)?;
    let rest = rest[used..].strip_prefix(" delta=")?;
    let (delta, used) = count(rest)?;
    let rest = rest[used..].strip_prefix(" paths=")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let paths = rest[..digits].parse().ok()?;
    let consumed = text.len() - rest.len() + digits;
    Some(TierLine {
        tier,
        estimate,
        delta,
        paths,
        len: consumed,
    })
}

/// The orch workflow verb the run text opens with, case folded: the first
/// `/orch`, `/skill:orch`, `$orch` or `execute the orch` followed by
/// `micro`, `small` or `start` and a blank or the end.
fn workflow_verb(text: &str) -> Option<&'static str> {
    let folded = text.to_ascii_lowercase();
    let verbs: [&'static str; 3] = ["micro", "small", "start"];
    let mut found: Option<(usize, &'static str)> = None;
    for prefix in ["/orch ", "/skill:orch ", "$orch ", "execute the orch "] {
        for (at, _) in folded.match_indices(prefix) {
            let rest = &folded[at + prefix.len()..];
            let verb = verbs.iter().copied().find(|v| {
                rest.starts_with(v)
                    && rest[v.len()..]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace)
            });
            if let Some(verb) = verb
                && found.is_none_or(|(first, _)| at < first)
            {
                found = Some((at, verb));
            }
        }
    }
    found.map(|(_, verb)| verb)
}

/// Unpark at `at`: a standing `parked` that names a pull request moves into
/// `pending_pr` (`{pr, repo, head}` plus `until_pr` and `until_repo` where
/// set), and any appends `{from: parked.at, to: $at, cause: "parked"}` to
/// `pauses`; the `parked` key is removed either way.
fn unpark(path: &Path, lane: &mut Document, index: usize, at: &str) -> Result<()> {
    let parked = match lane.get("parked") {
        None => return Ok(()),
        Some(Value::Null) => {
            record::delete(lane, "parked");
            return Ok(());
        }
        Some(Value::Object(parked)) => parked.clone(),
        Some(other) => {
            return Err(Error::Runtime(agent_runtime::Error::RecordShape {
                path: path.to_path_buf(),
                field: format!("lanes/{index}/parked"),
                reason: agent_runtime::error::ShapeReason::NotObject,
                cause: format!("found {other}"),
            }));
        }
    };
    if parked.get("at").is_some_and(|v| !v.is_null()) {
        let pause = json!({"from": parked["at"], "to": at, "cause": "parked"});
        record::array_mut(path, lane, "pauses")?.push(pause);
    }
    // An ask park waits on no pull request: nothing is pending after it.
    if ["pr", "until_pr"]
        .iter()
        .all(|key| parked.get(*key).is_none_or(Value::is_null))
    {
        record::delete(lane, "parked");
        return Ok(());
    }
    let mut pending = Map::new();
    for key in ["pr", "repo", "head"] {
        pending.insert(
            key.to_owned(),
            parked.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    for key in ["until_pr", "until_repo"] {
        if let Some(value) = parked.get(key).filter(|v| !v.is_null()) {
            pending.insert(key.to_owned(), value.clone());
        }
    }
    record::set(lane, "pending_pr", Value::Object(pending));
    record::delete(lane, "parked");
    Ok(())
}

/// Whether a launch refusal is a wait for a slot: the lane cap reached, or
/// the named account with no room for the lane. An account refused by its
/// word, or one the judge could not read, is no wait for capacity.
pub(super) fn held_for_capacity(refusal: &Error) -> bool {
    matches!(
        refusal,
        Error::CapReached { .. } | Error::AccountWalled { .. }
    )
}

/// The wait of a stopped lane whose relaunch [`held_for_capacity`] refused:
/// the first such refusal stamps `capacity_wait {at}` on the record, and a
/// later one leaves the first stamp, so the wait runs from the first refusal
/// to the admitted relaunch. Any other record, or none, is left as it
/// stands: a first launch waits in the launch queue before it has lane time,
/// and a parked record's wait is its park.
pub(super) fn hold_for_capacity(
    path: &Path,
    doc: &mut Document,
    item: &str,
    at: &str,
) -> Result<()> {
    let lanes = lanes(path, doc)?;
    let Some(index) = lanes.iter().position(|l| l.item == item) else {
        return Ok(());
    };
    let lane = lane_doc_mut(path, doc, index)?;
    let standing = lane.get("capacity_wait").is_some_and(|v| !v.is_null());
    if lanes[index].status == LaneStatus::Stopped && !standing {
        record::set(lane, "capacity_wait", json!({"at": at}));
    }
    Ok(())
}

/// The admitted relaunch closes a standing `capacity_wait` into `pauses` as
/// `{from: capacity_wait.at, to: $at, cause: "capacity"}`. The pause goes in
/// before a trailing park, never after it: the hosted relaunch and close
/// read the last pause as the sandbox's standing ([`Lane::parked_last`]),
/// and a wait for a slot brings no sandbox back.
fn close_capacity_wait(path: &Path, lane: &mut Document, at: &str) -> Result<()> {
    let Some(from) = lane
        .get("capacity_wait")
        .and_then(|w| w.get("at"))
        .filter(|v| !v.is_null())
        .cloned()
    else {
        record::delete(lane, "capacity_wait");
        return Ok(());
    };
    let pauses = record::array_mut(path, lane, "pauses")?;
    let parked_last = pauses
        .last()
        .is_some_and(|p| p.get("cause").and_then(Value::as_str) == Some("parked"));
    let place = if parked_last {
        pauses.len() - 1
    } else {
        pauses.len()
    };
    pauses.insert(place, json!({"from": from, "to": at, "cause": "capacity"}));
    record::delete(lane, "capacity_wait");
    Ok(())
}

/// What the lane's recorded harness reads as, through the one identity
/// reader: live, gone, or unreadable, with no identity recorded as `None`.
fn recorded_harness(lane: &Lane, host: &Host) -> Option<Reading<Identity>> {
    let id = lane.launch.as_ref().and_then(occupancy::identity_of)?;
    Some((host.still_runs)(&id))
}

/// Refuse to start a second harness over the lane's recorded execution,
/// its launched harness or its detached wake turn, while either runs or
/// cannot be read, whatever the status word says: a live wake is owned
/// execution, and a relaunch beside it would be a second.
fn no_live_harness(lane: &Lane, ids: &Identities) -> Result<()> {
    for read in [&ids.launch, &ids.wake].into_iter().flatten() {
        let Read { id, reading } = read;
        match reading {
            Reading::Gone => {}
            Reading::Live(_) => {
                return Err(Error::HarnessLive {
                    item: lane.item.clone(),
                    pid: id.pid as u64,
                });
            }
            Reading::Unreadable { cause } => {
                return Err(Error::HarnessUnreadable {
                    item: lane.item.clone(),
                    pid: id.pid as u64,
                    cause: (*cause).to_owned(),
                });
            }
        }
    }
    Ok(())
}

/// The account's room: a
/// launch that asks (`judge_account`) and names an account `agent-runtime
/// accounts` measures is judged on that account's projection through the accounts
/// judge as a person's pick by name ([`Naming::Person`]), since the request
/// names the account by hand;
/// under the host the request names, else the fleet's, with the charge of the lane this relaunch replaces, its own
/// record, left out, since the relaunch takes that record's slot (its
/// reservation goes with the relaunch patch): a replacement adds no lane.
/// A launch with no record, or over a `done` record, is judged fresh. A host built without the
/// judge's settings judges no account. Room, or no row to
/// judge, proceeds; walled, unmeasured and unjudged refuse with their
/// cause, an unread window being no empty one; an account
/// the word refuses, reserved or retired, refuses by its word
/// with no window's figure. The walled line's figures are the record's:
/// the projected window where one was projected, else
/// the reading's wall and binding bucket.
fn room(
    path: &Path,
    r: &LaunchLane,
    harness: Harness,
    replaces: Option<&str>,
    env: &Env,
    host: &Host,
) -> Result<()> {
    let (true, Some(settings), Some(account)) = (r.judge_account, host.accounts, &r.account) else {
        return Ok(());
    };
    named_account_room(
        settings,
        path,
        &NamedAccount {
            item: &r.item,
            account,
            harness,
            model: r.model.as_deref(),
            host: r.host.as_deref(),
            naming: Naming::Person,
        },
        replaces,
        host,
        env.now_secs.into(),
        None,
    )
}

/// The named account a launch of `item` spends, and what it is judged on:
/// the harness and model it runs, the host the launch names, and who named
/// the account.
pub(crate) struct NamedAccount<'a> {
    pub(crate) item: &'a str,
    pub(crate) account: &'a str,
    pub(crate) harness: Harness,
    pub(crate) model: Option<&'a str>,
    pub(crate) host: Option<&'a str>,
    pub(crate) naming: Naming,
}

/// A named account judged under the caller's `naming`, [`room`] passing
/// [`Naming::Person`] and a relaunch from a record [`Naming::Judge`]
/// ([`Naming`] says what each admits): `Ok` where that judgement admits the
/// account, else its answer as the launch's refusal keys.
pub(crate) fn named_account_room(
    settings: &crate::settings::Settings,
    path: &Path,
    named: &NamedAccount,
    replaces: Option<&str>,
    host: &Host,
    time: ReadTime<'_>,
    pass: Option<&crate::watch::hosted::PassReads>,
) -> Result<()> {
    let &NamedAccount {
        item,
        account,
        harness,
        model: named_model,
        host: lane_host,
        naming,
    } = named;
    settings.accounts_now()?;
    let model = named_model.unwrap_or_default().to_owned();
    let refused = |cause: &str| Error::AccountUnjudged {
        item: item.to_owned(),
        account: account.to_owned(),
        cause: cause.to_owned(),
    };
    let request = PickRequest {
        model: named_model.map(str::to_owned),
        lane: Some(account.to_owned()),
        projected: true,
        ..PickRequest::new(harness)
    };
    // Judged where the lane will run: the host the request names, `local`
    // included, so a cloud session meets the cloud rule on any fleet.
    let lane_host = lane_host.filter(|h| !h.is_empty());
    match accounts::pick_fleet_with_reads(
        settings, path, host, lane_host, replaces, &request, naming, time, pass,
    ) {
        PickAnswer::Lane(_) | PickAnswer::NoRecord => Ok(()),
        PickAnswer::Walled(judged) => {
            let record = judged.record();
            let projected = record.get("projected_window").filter(|w| !w.is_null());
            // A walled record with no wall is the judge failing, never a
            // verdict.
            let Some(pct) = projected
                .and_then(|w| w.get("pct"))
                .or_else(|| record.get("wall"))
                .and_then(Value::as_f64)
            else {
                return Err(refused("wall-unread"));
            };
            Err(Error::AccountWalled {
                item: item.to_owned(),
                account: account.to_owned(),
                model,
                window: Box::new(WalledWindow {
                    pct,
                    bucket: projected
                        .and_then(|w| w.get("bucket"))
                        .or_else(|| record.get("binding_bucket"))
                        .and_then(Value::as_str)
                        .unwrap_or("none")
                        .to_owned(),
                    projected_headroom: record
                        .get("projected_headroom_pct")
                        .and_then(Value::as_f64),
                    resets_at: projected
                        .and_then(|w| w.get("resets_at"))
                        .or_else(|| record.get("binding_resets_at"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    max_pct: record.get("max_pct").and_then(Value::as_u64),
                    judged_pct: record.get("judged_pct").and_then(Value::as_f64),
                }),
            })
        }
        PickAnswer::Reserved(_) => Err(Error::AccountReserved {
            item: item.to_owned(),
            account: account.to_owned(),
            model,
        }),
        PickAnswer::Retired { ends, source, .. } => Err(Error::AccountRetired {
            item: item.to_owned(),
            account: account.to_owned(),
            model,
            end: Box::new(RetiredEnd {
                ends,
                stated_by: source.stated_by().to_owned(),
            }),
        }),
        PickAnswer::Unmeasured(judged) => Err(Error::AccountUnmeasured {
            item: item.to_owned(),
            account: account.to_owned(),
            model,
            status: judged.row.status.clone(),
            detail: judged
                .row
                .detail
                .clone()
                .unwrap_or_else(|| "none".to_owned()),
        }),
        PickAnswer::Excluded(_) => Err(Error::AccountExcluded {
            item: item.to_owned(),
            account: account.to_owned(),
            model,
        }),
        PickAnswer::Unjudged { cause } => Err(refused(&cause)),
        PickAnswer::CloudRepoUnset(judged) => Err(refused(&format!(
            "cloud-repo-unset account={}",
            judged.row.config_dir
        ))),
        PickAnswer::Unbilled { .. } => Err(Error::AccountUnmeasured {
            item: item.to_owned(),
            account: account.to_owned(),
            model,
            status: "provider-unmeasured".to_owned(),
            detail: "none".to_owned(),
        }),
        // The chooser's answers to a named account cannot come from the judge.
        PickAnswer::None { .. } | PickAnswer::ProviderUnmeasured { .. } => {
            Err(refused("answer-unnamed"))
        }
    }
}

/// A launch on a named account names the model and the effort it spends
/// that account on, on every harness, a relaunch alike: one naming no model
/// runs the harness's default, whose window the account's judge never read,
/// and one naming no effort its default level. Refused before any intent,
/// the model first; the spellings are the words the harness's line takes.
fn choice_named(r: &LaunchLane, harness: Harness) -> Result<()> {
    let Some(account) = &r.account else {
        return Ok(());
    };
    let named = |word: &Option<String>| word.as_deref().is_some_and(|w| !w.is_empty());
    let (models, efforts) = match harness {
        Harness::Claude => ("--model", "--effort"),
        Harness::Codex => ("-m,--model", "model_reasoning_effort="),
        Harness::Copilot => ("--model", "--reasoning-effort"),
        Harness::Pi => ("--model", "--thinking"),
    };
    let refused = |key: &'static str, spellings: &str| {
        Error::from(agent_runtime::Error::refused(
            key,
            &[
                ("harness", harness.name()),
                ("lane", account),
                ("spellings", spellings),
            ],
        ))
    };
    if !named(&r.model) {
        return Err(refused("launch-model-missing", models));
    }
    // Pi spells its level on the model word, `provider/id:level`.
    let level_on_model = harness == Harness::Pi
        && r.model
            .as_deref()
            .and_then(|m| m.rsplit('/').next())
            .is_some_and(|id| id.contains(':'));
    if !named(&r.effort) && !level_on_model {
        return Err(refused("launch-effort-missing", efforts));
    }
    Ok(())
}

/// The permission words `words` judged against `harness`'s table: `Ok`
/// with the meaning of the word that stands (`None` for no word), `Err` for
/// a word the table lacks, which no launch line of that harness can carry
/// faithfully.
fn permission_meaning_on(
    harness: &str,
    words: &[String],
) -> std::result::Result<Option<PermissionMeaning>, ()> {
    if words.is_empty() {
        return Ok(None);
    }
    let Some(harness) = Harness::parse(harness) else {
        return Ok(None);
    };
    match harness.permission_word_in(words) {
        Some((spelling, meaning)) if spelling.split_whitespace().count() == words.len() => {
            Ok(Some(meaning))
        }
        Some(_) | None => Err(()),
    }
}

fn launch_repo(repo: Option<&str>) -> Result<()> {
    if let Some(repo) = repo
        && crate::verify::validate_repo(repo).is_err()
    {
        return Err(Error::from(agent_runtime::Error::refused(
            "repo-invalid",
            &[("repo", repo)],
        )));
    }
    Ok(())
}

fn launch_cap(path: &Path, host: &Host, cloud: bool) -> Result<(u32, &'static str)> {
    let (cap, setting, read) = if cloud {
        (&host.cloud_lane_cap, CLOUD_LANE_CAP_KEY, "cloud-cap")
    } else {
        (&host.lane_cap, LANE_CAP_KEY, "lane-cap")
    };
    let cap = cap
        .as_ref()
        .ok_or_else(|| Error::CapUnreadable {
            read,
            path: path.to_path_buf(),
            cause: "no cap on this host".to_owned(),
        })?
        .get()?;
    Ok((cap, setting))
}

pub(crate) struct QueuedLaunchCandidate<'a> {
    pub(crate) item: &'a str,
    tracker: Option<&'a str>,
    repo: Option<&'a str>,
    pub(crate) record: Option<&'a Lane>,
}

impl<'a> QueuedLaunchCandidate<'a> {
    pub(crate) fn new(item: &'a str, record: Option<&'a Lane>, repo: Option<&'a str>) -> Self {
        let (tracker, repo) = match record.filter(|lane| lane.status != LaneStatus::Done) {
            Some(lane) => (lane.tracker.as_deref(), lane.repo.as_deref()),
            None if super::accept::issue_number(item).is_some() => (Some("github"), repo),
            None => (Some("linear"), repo),
        };
        Self {
            item,
            tracker,
            repo,
            record,
        }
    }
}

pub(crate) fn queued_launch_candidates<'a>(
    fleet: &'a FleetState,
    repo: Option<&'a str>,
) -> impl Iterator<Item = QueuedLaunchCandidate<'a>> {
    let latest = state::latest_carrying_rows(fleet.lanes.iter().map(Lane::item_keys));
    fleet.launch_queue.iter().filter_map(move |item| {
        if latest
            .get(item.as_str())
            .is_some_and(|&index| fleet.lanes[index].status.holds_queued_launch())
        {
            return None;
        }
        let record = fleet.lanes.iter().rfind(|lane| lane.item == *item);
        Some(QueuedLaunchCandidate::new(item, record, repo))
    })
}

pub(crate) enum LaunchPlace {
    Worker,
    Join,
}

/// A snapshot of ordinary worker charges for the heartbeat, not an admission.
pub(crate) fn ordinary_occupancy(
    path: &Path,
    fleet: &FleetState,
    env: &Env,
    host: &Host,
) -> Result<Occupancy> {
    let (cap, _) = launch_cap(path, host, false)?;
    Ok(occupancy::occupancy(
        &fleet.lanes,
        &fleet.intents,
        None,
        env.now_secs,
        host,
        cap,
    ))
}

/// A wall handoff needs its exact replacement request before the locked
/// launch can credit it.
pub(crate) fn replaces_ordinary_charge(
    occupied: &Occupancy,
    record: Option<&Lane>,
    host: &Host,
) -> bool {
    record.is_some_and(|lane| {
        matches!(lane.status, LaneStatus::Stopped | LaneStatus::Parked)
            && !lane.extra.contains_key(WALL_TRANSFER)
            && occupancy::replaces_ordinary_charge(occupied, lane, host)
    })
}

/// Read-only admission using the inputs known before preparing a launch request.
pub(crate) fn queued_launch_check(
    path: &Path,
    fleet: &FleetState,
    candidate: QueuedLaunchCandidate<'_>,
    env: &Env,
    host: &Host,
    reads: &admission::HeartbeatReads,
) -> Result<LaunchPlace> {
    let project = host
        .accounts
        .expect("the heartbeat supplies fleet settings")
        .roots
        .project
        .as_path();
    let QueuedLaunchCandidate {
        item,
        tracker,
        repo,
        record,
    } = candidate;
    let relaunch =
        record.filter(|lane| matches!(lane.status, LaneStatus::Stopped | LaneStatus::Parked));
    let (checkout, read_only) = match relaunch {
        Some(lane) => (
            lane.extra
                .get("checkout")
                .and_then(Value::as_str)
                .or(lane.mail_root.as_deref())
                .filter(|root| !root.is_empty())
                .map_or(project, Path::new),
            lane.read_only,
        ),
        None => (project, false),
    };
    let repo = repo.ok_or_else(|| {
        Error::from(agent_runtime::Error::refused(
            "queue-repo-unresolved",
            &[("item", item)],
        ))
    })?;
    launch_repo(Some(repo))?;
    // An existing launch belongs to reconciliation, and a close must
    // settle before the queued item can start.
    journal::no_open_intent(&fleet.intents, item)?;
    if let Some(lane) = record {
        launch_idle(lane, &occupancy::read_identities(lane, host))?;
    }
    let candidate = Admission {
        item,
        tracker,
        repo: Some(repo),
        brief_file: None,
        repo_dir: None,
        scope_range: None,
        in_scope: &[],
        paths: &[],
        launch: admission::Launch::First(checkout),
        local: None,
        read_only,
        heartbeat: Some(reads),
        alert_verdicts: &fleet.alert_verdicts,
        triage_decisions: None,
    };
    admission::judge_launch(
        path,
        &fleet.lanes,
        &fleet.intents,
        &candidate,
        relaunch,
        env,
        host,
    )
    .map(|judged| match judged {
        admission::LaunchJudgement::Join(_) => LaunchPlace::Join,
        admission::LaunchJudgement::First(_) | admission::LaunchJudgement::Relaunch { .. } => {
            LaunchPlace::Worker
        }
    })
}

fn launch_idle(lane: &Lane, ids: &Identities) -> Result<()> {
    if lane.status.in_flight() {
        return Err(Error::LaneLive {
            item: lane.item.clone(),
            status: lane.status,
        });
    }
    // A returned turn alone does not end a live harness or its wake.
    no_live_harness(lane, ids)
}

/// The request's stated fields can be judged before running any local CLI.
pub(super) fn check_launch_fields(r: &LaunchLane) -> Result<(Harness, &str)> {
    // A lane runs in a tmux window, on this machine or over ssh, or as a
    // cloud session; a kind nothing builds or another surface is refused
    // before any intent persists.
    let kind = r.kind();
    if !matches!(kind, "local" | "ssh" | CLOUD_KIND) {
        return Err(Error::HostUnsupported {
            kind: kind.to_owned(),
            surface: r.surface.clone().unwrap_or_else(|| "tmux".to_owned()),
        });
    }
    if let Some(surface) = r.surface.as_deref().filter(|s| *s != "tmux") {
        return Err(Error::HostUnsupported {
            kind: kind.to_owned(),
            surface: surface.to_owned(),
        });
    }
    // A lane runs one of the four harnesses: any other is refused by its
    // name before any intent, so no record names a harness nothing launches.
    let harness = Harness::named(&r.harness)?;
    // A permission word no launch line of the harness carries faithfully
    // is refused before any intent, never widened to the posture's own.
    if r.permission_meaning().is_err() {
        return Err(Error::from(agent_runtime::Error::refused(
            "permission-unrepresentable",
            &[
                ("harness", &r.harness),
                ("permission", r.permission.as_deref().unwrap_or("")),
            ],
        )));
    }
    choice_named(r, harness)?;
    // The repository a lane records reaches `repos/<repo>/` paths and a
    // provider's clone: one GitHub never issues is refused before any intent.
    launch_repo(r.repo.as_deref())?;
    Ok((harness, kind))
}

pub(super) fn launch_lane(
    path: &Path,
    doc: &mut Document,
    r: &LaunchLane,
    env: &Env,
    host: &Host,
    copilot: Option<&confine::CopilotLaunch>,
) -> Result<Report> {
    let (harness, kind) = check_launch_fields(r)?;
    let cloud = kind == CLOUD_KIND;
    // The cap the request's kind is bounded by: a cloud session the cloud
    // cap, every other lane the lane cap, judged here before the transition
    // writes.
    let (cap, setting) = launch_cap(path, host, cloud)?;
    let lanes = lanes(path, doc)?;
    let intents = intents(path, doc)?;
    let position = lanes.iter().position(|l| l.item == r.item);
    let record = position.map(|index| &lanes[index]);
    let class = r.class_stated(record)?;
    r.class_shown(class.0)?;
    r.miss_held(class.0, record)?;
    // A record reading `done` holds no admission: the item's next phase is
    // judged as a first launch, over the record's slot; a stopped or parked
    // record's launch is the same phase, judged when it was admitted.
    let relaunch = position.filter(|&index| lanes[index].status != LaneStatus::Done);
    // The identities the lane a relaunch replaces still names, read once:
    // they decide what of its record the count keeps and whether the
    // relaunch is refused beside a harness that still runs.
    let own = position.map(|index| occupancy::read_identities(&lanes[index], host));
    let reservation = record.and_then(|lane| {
        let until = clock::epoch_secs(&lane.reservation.as_ref()?.until);
        (until.is_none_or(|until| env.now_secs < until)
            || wall_handoff_holds(lane, &intents, env.now_secs))
        .then_some(until)
    });
    let transfer = match record.zip(reservation) {
        Some((lane, _)) => record::field::<WallTransfer>(path, &lane.extra, WALL_TRANSFER)?,
        None => None,
    };
    let wall_replacement = match (record, &transfer) {
        (Some(lane), Some(WallTransfer::Closing(close))) if lane.status == LaneStatus::Stopped => {
            matches_wall_replacement(path, lane, &intents, close, r, harness)?
        }
        _ => false,
    };
    // A wall can inherit a standing ordinary hold. Keep its reason and
    // expiry, so a failed recovery can release only a hold it created.
    let held_for_wall = transfer.is_some();
    let replaces_wall_slot = wall_replacement && reservation.flatten().is_some();
    let replacing = own
        .as_ref()
        .filter(|_| !held_for_wall || replaces_wall_slot)
        .map(|ids| (r.item.as_str(), ids));
    // Only a launch that reaches capacity or a reply carrying the count
    // needs the worker count. A join opens no slot.
    let read_admission = || {
        if cloud {
            occupancy::cloud_occupancy(&lanes, &intents, replacing, env.now_secs, host, cap)
        } else {
            occupancy::occupancy(&lanes, &intents, replacing, env.now_secs, host, cap)
        }
    };
    if let Some(intent) = journal::open_intent(&intents, EffectOp::LaunchSession, &r.item)? {
        let index = position.ok_or_else(|| Error::LaneMissing {
            item: r.item.clone(),
        })?;
        return Ok(Report::LaunchLane(Box::new(LaneLaunched {
            lane: lane_at(path, doc, index)?,
            effect: Effect::Reconciled { intent },
            admission: read_admission(),
        })));
    }
    let tmux_route = if kind == "local" {
        let log = doc
            .get("fleet_log")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        Some(tmux_launch_route(path, record, &intents, log)?)
    } else {
        None
    };
    // The account boundary: the one thing this op refuses of the account is
    // the one the
    // wall spent, compared the way the claim store compares accounts.
    if let (Some(account), Some(spent)) = (&r.account, &r.exclude_account)
        && agent_runtime::accounts::wall::canon(account)
            == agent_runtime::accounts::wall::canon(spent)
    {
        return Err(Error::AccountSpent {
            item: r.item.clone(),
            account: account.clone(),
        });
    }
    // The item's lineage is bound once: a record's obligation stands over
    // every later launch, and a request stating another is refused.
    let obligation = r
        .obligation
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?;
    if let (Some(index), Some(stated)) = (position, &obligation)
        && !obligation_binds(lanes[index].extra.get("obligation"), stated)
    {
        return Err(Error::from(agent_runtime::Error::refused(
            "obligation-conflict",
            &[("item", &r.item)],
        )));
    }
    if let (Some(index), Some(ids)) = (position, &own) {
        launch_idle(&lanes[index], ids)?;
    }
    let read_only = r.judged_read_only(record, copilot)?;
    let writing_relaunch = relaunch
        .map(|index| &lanes[index])
        .filter(|lane| lane.read_only && !read_only);
    // The admission judgement, under the same launch lock and before the
    // account's room and the cap, so one transition admits, joins or
    // refuses with one cause: a first launch is judged on its item, its
    // brief and the range it names; a relaunch keeps the record's touched
    // set, adds any requested append-only scope and checks current holders.
    let candidate = Admission {
        item: &r.item,
        tracker: r.tracker.as_deref(),
        repo: r.repo.as_deref(),
        brief_file: r.brief_file.as_deref(),
        repo_dir: r.repo_dir.as_deref(),
        scope_range: r.scope_range.as_ref(),
        in_scope: &r.in_scope,
        paths: &[],
        launch: admission::Launch::First(Path::new(&r.mail_root)),
        local: (kind == "local").then(|| {
            relaunch.map_or(admission::LocalLaunch::First, |index| {
                admission::LocalLaunch::Retained(&lanes[index])
            })
        }),
        read_only,
        heartbeat: None,
        alert_verdicts: &[],
        triage_decisions: None,
    };
    let inputs = Admission {
        alert_verdicts: state::alert_verdicts(doc),
        triage_decisions: doc.get("triage_decisions"),
        ..candidate
    };
    let judgement = if let Some(previous) = writing_relaunch {
        let checkout = previous
            .extra
            .get("checkout")
            .and_then(Value::as_str)
            .or(previous.mail_root.as_deref());
        let repo = previous.repo.as_deref();
        let retained_host = previous.mail_host();
        let retained_kind = previous
            .kind
            .as_deref()
            .unwrap_or(if retained_host.is_some() {
                "ssh"
            } else {
                "local"
            });
        if retained_host != r.host()
            || retained_kind != kind
            || checkout != Some(r.mail_root.as_str())
            || matches!((repo, candidate.repo), (Some(old), Some(new)) if !old.eq_ignore_ascii_case(new))
        {
            return Err(Error::from(agent_runtime::Error::refused(
                "writing-relaunch-checkout-changed",
                &[("item", &r.item)],
            )));
        }
        admission::judge_writing_relaunch(
            path,
            &lanes,
            &intents,
            &Admission {
                tracker: candidate.tracker.or(previous.tracker.as_deref()),
                repo: candidate.repo.or(repo),
                ..inputs
            },
            previous,
            env,
            host,
        )?
    } else {
        admission::judge_launch(
            path,
            &lanes,
            &intents,
            &inputs,
            relaunch.map(|index| &lanes[index]),
            env,
            host,
        )?
    };
    let (mut judged, checkout_common, relaunch_scope) = match judgement {
        admission::LaunchJudgement::First(mut judged) => {
            let common = judged.checkout_common.take();
            (Some(judged), common, None)
        }
        admission::LaunchJudgement::Relaunch {
            checkout_common,
            scope,
        } => (None, checkout_common, scope),
        // A join opens no lane record, launch intent, slot or account.
        admission::LaunchJudgement::Join(join) => {
            let lane = admission::join(path, doc, &candidate, join, env, host)?;
            return Ok(Report::Joined(Box::new(LaneJoined {
                item: r.item.clone(),
                holder: lane.item.clone(),
                lane,
            })));
        }
    };
    // The account's room, judged before the cap; a relaunch is judged with
    // its own record's charge left out, and a `done` record's next phase as
    // the first launch it is (a `done` record charges nothing to leave out).
    room(
        path,
        r,
        harness,
        relaunch.map(|_| r.item.as_str()),
        env,
        host,
    )?;
    let admission = read_admission();
    if admission.occupancy >= cap && r.over_cap.is_none() && !replaces_wall_slot {
        let lanes = admission
            .charges
            .iter()
            .filter(|c| matches!(c.source, occupancy::ChargeSource::Lane { .. }))
            .count();
        return Err(Error::CapReached {
            occupancy: admission.occupancy,
            cap,
            lanes: u32::try_from(lanes).unwrap_or(u32::MAX),
            setting,
            charges: admission.charges,
        });
    }
    // What the launch states of the lane beyond its selection: the Copilot
    // grant its line carries and the tier its brief names, as the record
    // reads them.
    let allow_all = r.allow_all(
        host.accounts
            .map(|s| s.launch.permission.get())
            .transpose()?,
    );
    let brief = match &r.brief_file {
        Some(file) => fs::read_to_string(file).map_err(|e| {
            Error::from(agent_runtime::Error::refused(
                "brief-unreadable",
                &[
                    ("path", &file.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            ))
        })?,
        None => String::new(),
    };
    let tier = Tier::of(&brief, cloud);
    let kept = relaunch.and_then(|index| kept_root(&lanes[index], r));
    if let Some(judged) = &mut judged {
        admission::tier_judged(&r.item, tier.tier, judged, Path::new(&r.mail_root), host)?;
    }
    let team = host
        .accounts
        .and_then(|settings| settings.linear_team.as_deref());
    let fleet = team.and_then(|_| FleetState::view_matching(path, doc, Intent::open).ok());
    // The watch counts every ordinary charge before this admission credits a replacement.
    let ordinary;
    let comparison = if cloud || replacing.is_some() {
        ordinary = fleet
            .as_ref()
            .and_then(|fleet| ordinary_occupancy(path, fleet, env, host).ok());
        ordinary.as_ref()
    } else {
        Some(&admission)
    };
    let scope = team.zip(comparison);
    let priority = launch_priority(
        path,
        fleet.as_ref().filter(|_| scope.is_some()),
        (
            &r.item,
            r.repo
                .as_deref()
                .or_else(|| record.and_then(|lane| lane.repo.as_deref())),
            r.host(),
        ),
        env.now_secs,
        scope,
    );
    let at = env.iso();
    let mut previous_admission = None;
    let index = match position {
        Some(index) => {
            if let Some(settings) = host.accounts {
                preserve_view_checkouts(
                    path,
                    doc,
                    &lanes[index],
                    &intents,
                    &settings.roots.common,
                )?;
            }
            // The relaunch patch: what this launch knows, over a record that
            // keeps every other field (its first `launched_at` included, the
            // fleet start the watch reads), `desktop` among them. `prepare`
            // belongs to the earlier session, and so does a reservation: the
            // new attempt takes the slot itself; `running_at` and `launch`
            // are written empty until the launch confirms, and the selection
            // (harness, account, model, effort, permission word) waits on the
            // intent until then, as the record reads it at `running`.
            //
            // A cloud record's session would leave with its fields: its close
            // row is written first, unless a close already wrote one naming
            // that session and account.
            let legacy_start = if relaunch.is_some()
                && !lanes[index].extra.contains_key(state::PHASE_SINCE)
            {
                let log = doc
                    .get("fleet_log")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                // Keep a known first-phase start across the new session.
                // A legacy close or landing is a strict floor, not a start.
                match super::cycle::phase_window(&lanes[index], log) {
                    Some(super::cycle::PhaseWindow::Phase(start)) => Some(clock::iso_utc(start)),
                    Some(
                        super::cycle::PhaseWindow::AfterClose(_)
                        | super::cycle::PhaseWindow::AfterPriorLanding(_)
                        | super::cycle::PhaseWindow::Unread,
                    )
                    | None => None,
                }
            } else {
                None
            };
            let previous = lane_doc_mut(path, doc, index)?.clone();
            if let Some(row) = cloud_close_row(&previous, &r.item, &at)
                && !cloud_close_logged(doc, &r.item, &previous)
            {
                record::array_mut(path, doc, "fleet_log")?.push(row);
            }
            let lane = lane_doc_mut(path, doc, index)?;
            if relaunch.is_some() {
                lanes[index].migrate_paths(lane)?;
                if let Some(scope) = relaunch_scope {
                    scope.record(lane, &lanes[index])?;
                }
            }
            // Only admission of a new phase can replace its Git anchor.
            if relaunch.is_none() {
                record_checkout_common(lane, checkout_common.as_deref(), r, host);
            }
            record::set(lane, "mail_root", r.mail_root.as_str());
            record::delete(lane, "mail_root_confirmed");
            for (key, value) in r.prepared() {
                if let Some(value) = value {
                    record::set(lane, key, value.as_str());
                }
            }
            // The lane runs where this launch opens it, a request naming no
            // host in a window here, whatever host the record named before.
            record::set(lane, "host", r.host().map_or(Value::Null, Value::from));
            record::set(lane, "kind", kind);
            // A hosted lane's root moves to its host once the host answers;
            // the checkout the launch ran from is where a relaunch runs again.
            if r.host().is_some() {
                record::set(lane, "checkout", r.mail_root.as_str());
            } else {
                record::delete(lane, "checkout");
            }
            if r.refresh {
                record::set(lane, "refresh", true);
            } else {
                record::delete(lane, "refresh");
            }
            if r.desktop {
                record::set(lane, "desktop", true);
            }
            record::set(lane, "session_since", at.as_str());
            record::set(lane, "running_at", Value::Null);
            record::set(lane, "status", LaneStatus::Preparing.word());
            record::delete(lane, state::UNSTARTED);
            // What this launch states of the lane, over what the record
            // keeps: a grant judged now, and the lineage where the record
            // binds none.
            if allow_all.is_some() {
                record::set(lane, "allow_all", allow_all);
            }
            if let Some(obligation) = &obligation {
                record::set(lane, "obligation", obligation.clone());
            }
            if relaunch.is_none() {
                record::delete(lane, TMUX_REACH);
                record::delete(lane, LEGACY_TMUX_REACH);
                record::set(lane, state::PHASE_SINCE, at.as_str());
                if let Some(Value::Object(previous_cycle)) = lane.get_mut("cycle") {
                    record::set(previous_cycle, "delivery_historical", true);
                }
            } else if let Some(since) = legacy_start {
                record::set(lane, state::PHASE_SINCE, since);
            }
            if let Some(route) = &tmux_route
                && !matches!(route, TmuxLaunchRoute::Fresh)
                && lane.get(TMUX_REACH).is_none_or(Value::is_null)
            {
                record::set(lane, LEGACY_TMUX_REACH, serde_json::to_value(route)?);
            }
            record::set(lane, "launch", Value::Null);
            record::delete(lane, "session_rows_at_launch");
            record::delete(lane, "prepare");
            record::delete(lane, "reservation");
            record::delete(lane, WALL_TRANSFER);
            record::delete(lane, "wall_slot");
            close_capacity_wait(path, lane, &at)?;
            unpark(path, lane, index, &at)?;
            let before = writing_relaunch.is_some().then(|| lane.clone());
            if read_only {
                record::set(lane, "read_only", true);
            } else {
                record::delete(lane, "read_only");
            }
            if let Some(judged) = &judged {
                record::set(lane, "tier", tier.tier);
                record::set(lane, "tier_inputs", tier.inputs());
                admission::record(path, doc, index, judged)?;
            }
            if let Some(before) = before {
                previous_admission = Some(PreviousAdmission::changed(
                    before,
                    lane_doc_mut(path, doc, index)?,
                ));
            }
            index
        }
        None => {
            let rows = record::array_mut(path, doc, "lanes")?;
            let mut record = new_lane_record(r, &at, allow_all, &tier, (class.0, &class.1));
            if r.refresh {
                record["refresh"] = Value::Bool(true);
            }
            if r.desktop {
                record["desktop"] = Value::Bool(true);
            }
            if read_only {
                record["read_only"] = Value::Bool(true);
            }
            if r.host().is_some() {
                record["checkout"] = Value::String(r.mail_root.clone());
            }
            let own = r.own_obligation().map(serde_json::to_value).transpose()?;
            if let Some(obligation) = obligation.clone().or(own) {
                record["obligation"] = obligation;
            }
            rows.push(record);
            let index = rows.len() - 1;
            record_checkout_common(
                lane_doc_mut(path, doc, index)?,
                checkout_common.as_deref(),
                r,
                host,
            );
            if let Some(judged) = &judged {
                admission::record(path, doc, index, judged)?;
            }
            index
        }
    };
    let mut intent = new_intent(EffectOp::LaunchSession, &r.item, env)?;
    let lane = lane_doc_mut(path, doc, index)?;
    if r.kvm {
        record::set(lane, "kvm", true);
    } else if relaunch.is_none() {
        // The grant belongs to the worker, even when a new one takes its record's slot.
        record::delete(lane, "kvm");
    }
    record::set(lane, state::LAUNCH_ATTEMPT, intent.id.as_str());
    let launch_checkout = (kind == "local").then(|| state::LaunchCheckout {
        root: crate::archive::resolve(Path::new(&r.mail_root)),
        common: lane
            .get(CHECKOUT_COMMON)
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .or(checkout_common),
    });
    LaneMembers {
        lane_since: Some(at),
        selection: Some(r.selection(
            if kind == "local" {
                relaunch.is_some()
            } else {
                position.is_some()
            },
            class,
        )),
        launch_checkout,
        exclude_account: r
            .exclude_account
            .as_deref()
            .map(agent_runtime::accounts::wall::canon),
        ..LaneMembers::default()
    }
    .write(&mut intent.extra)?;
    if let Some(priority) = priority {
        record::set(&mut intent.extra, LAUNCH_PRIORITY, priority);
    }
    if let Some(route) = tmux_route {
        record::set(
            &mut intent.extra,
            TMUX_LAUNCH_ROUTE,
            serde_json::to_value(route)?,
        );
    }
    if let Some(root) = kept {
        record::set(&mut intent.extra, KEPT_ROOT, root);
    }
    if let Some(previous) = previous_admission {
        record::set(
            &mut intent.extra,
            WRITING_RELAUNCH,
            serde_json::to_value(previous)?,
        );
    }
    if let Some(copilot) = copilot {
        record::set(
            &mut intent.extra,
            COPILOT_LAUNCH,
            serde_json::to_value(copilot)?,
        );
    }
    push_intent(path, doc, &intent)?;
    Ok(Report::LaunchLane(Box::new(LaneLaunched {
        lane: lane_at(path, doc, index)?,
        effect: Effect::Persisted { intent },
        admission,
    })))
}

fn preserve_view_checkouts(
    path: &Path,
    doc: &mut Document,
    lane: &Lane,
    intents: &[Intent],
    overseer: &Path,
) -> Result<()> {
    for (row, intent) in record::array_mut(path, doc, "intents")?
        .iter_mut()
        .zip(intents)
    {
        if intent.op == EffectOp::LaunchSession
            && intent.target == lane.item
            && intent
                .extra
                .get(state::LAUNCH_CHECKOUT)
                .is_none_or(Value::is_null)
            && let Some(view) = state::pending_seat_view(intent)
            && let Some(checkout) = state::LaunchCheckout::legacy(lane, overseer, intent, view)
            && let Some(row) = row.as_object_mut()
        {
            record::set(row, state::LAUNCH_CHECKOUT, serde_json::to_value(checkout)?);
        }
    }
    Ok(())
}

const TMUX_REACH: &str = "tmux_reach";
const LEGACY_TMUX_REACH: &str = "legacy_tmux_reach";
pub(crate) const TMUX_LAUNCH_ROUTE: &str = "tmux_launch_route";
pub(crate) const COPILOT_LAUNCH: &str = "copilot_launch";

/// The exact endpoint a live lane's confirmed launch saved: the one reading
/// of `tmux_reach`. A `done` row names none; a value that does not decode
/// refuses `record-shape` with the fleet record's `path`, never reads as
/// absent.
pub(crate) fn saved_tmux_reach(
    path: &Path,
    lane: &Lane,
) -> Result<Option<agent_runtime::intent::TmuxEndpoint>> {
    if lane.status == LaneStatus::Done {
        return Ok(None);
    }
    Ok(record::field(path, &lane.extra, TMUX_REACH)?)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub(crate) enum TmuxLaunchRoute {
    Fresh,
    Recorded { server: agent_runtime::host::Server },
    Legacy { pid: u64, start: Option<u64> },
    Unread,
}

/// Classify before replacing the current launch. Only a confirmed attempt
/// establishes reach, and only within the same item's phase.
pub(crate) fn tmux_launch_route(
    path: &Path,
    lane: Option<&Lane>,
    intents: &[Intent],
    fleet_log: &[Value],
) -> Result<TmuxLaunchRoute> {
    let Some(lane) = lane.filter(|lane| lane.status != LaneStatus::Done) else {
        return Ok(TmuxLaunchRoute::Fresh);
    };
    if let Some(endpoint) = saved_tmux_reach(path, lane)? {
        return Ok(TmuxLaunchRoute::Recorded {
            server: endpoint.server()?,
        });
    }
    if let Some(route) = record::field(path, &lane.extra, LEGACY_TMUX_REACH)? {
        return Ok(route);
    }
    // A provider's or the Claude cloud's session ran in no tmux pane here,
    // so its confirmed launch names no server to reach.
    if lane.mail_host().is_some() || lane.session_channel() {
        return Ok(TmuxLaunchRoute::Fresh);
    }
    // A written fresh route binds this attempt to its phase, even if a
    // previous phase finished in the same second.
    if lane.running_at.is_none()
        && let Some(attempt) = lane.launch_attempt()
        && let Some(intent) = intents.iter().find(|intent| intent.id == attempt)
        && matches!(
            record::field(path, &intent.extra, TMUX_LAUNCH_ROUTE)?,
            Some(TmuxLaunchRoute::Fresh)
        )
    {
        return Ok(TmuxLaunchRoute::Fresh);
    }
    let current = lane.running_at.as_ref().and(lane.launch.as_ref());
    let phase = super::cycle::phase_window(lane, fleet_log);
    let confirmed = intents.iter().rev().find(|intent| {
        intent.op == EffectOp::LaunchSession
            && intent.target == lane.item
            && intent.outcome == Outcome::Confirmed
            && clock::epoch_secs(&intent.created_at).is_some_and(|at| {
                phase.map_or_else(
                    || {
                        lane.launched_at
                            .as_deref()
                            .and_then(clock::epoch_secs)
                            .is_some_and(|start| at >= start)
                    },
                    |phase| phase.contains(at),
                )
            })
    });
    let opened = confirmed
        .and_then(|intent| intent.phase.as_ref()?.opened())
        .filter(|opened| opened.hosted_mail_root.is_none())
        .and_then(|opened| opened.tmux());
    if let Some(opened) =
        opened.filter(|opened| current.is_none_or(|launch| launch_names_opening(launch, opened)))
        && let Some(server) = server_in_receipt(opened)
    {
        return Ok(TmuxLaunchRoute::Recorded { server });
    }
    if let Some(launch) = current
        && let Some(pid) = launch.server
    {
        return Ok(TmuxLaunchRoute::Legacy {
            pid,
            start: launch.server_start,
        });
    }
    Ok(if lane.running_at.is_some() || confirmed.is_some() {
        TmuxLaunchRoute::Unread
    } else {
        TmuxLaunchRoute::Fresh
    })
}

fn launch_names_opening(launch: &LaunchIdentity, opened: &TmuxOpened) -> bool {
    launch.server == Some(opened.server)
        && launch
            .server_start
            .is_none_or(|start| start == opened.server_start)
        && launch.pane.as_deref() == Some(opened.pane.as_str())
}

fn server_in_receipt(opened: &TmuxOpened) -> Option<agent_runtime::host::Server> {
    if opened.socket.is_empty() {
        return None;
    }
    Some(agent_runtime::host::Server {
        socket: PathBuf::from(&opened.socket),
        pid: u32::try_from(opened.server).ok()?,
        start: opened.server_start,
    })
}

/// The launch intent's member naming the root a relaunch's failure gives
/// back to the record ([`kept_root`]).
const KEPT_ROOT: &str = "kept_mail_root";

/// A writing relaunch's previous admission, restored where preparation fails.
pub(crate) const WRITING_RELAUNCH: &str = "writing_relaunch_admission";
pub(crate) const WRITING_RELAUNCH_SANDBOX_ABSENT: &str = "writing-relaunch-sandbox-absent";
pub(crate) const HOST_START_REFUSED: &str = "refused";

#[derive(Serialize, Deserialize)]
struct PreviousAdmission {
    restore: Document,
    remove: Vec<String>,
}

impl PreviousAdmission {
    /// Keep only the fields the writing admission changed so a launch that
    /// fails to take up the retained sandbox can require admission again.
    fn changed(mut before: Document, after: &Document) -> Self {
        let remove = after
            .keys()
            .filter(|&key| !before.contains_key(key))
            .cloned()
            .collect();
        before.retain(|key, value| after.get(key) != Some(value));
        Self {
            restore: before,
            remove,
        }
    }

    fn restore(self, lane: &mut Document) {
        for key in self.remove {
            record::delete(lane, &key);
        }
        lane.extend(self.restore);
    }
}

/// The failed launch outcome's member a hosted relaunch's own run writes
/// where it took up the sandbox the record's confirmed root stands in and
/// its create then failed naming no other holder of the item. Its absence
/// keeps the pending placeholder: an outcome another process settled, a
/// reconcile's or a close's, read no such answer.
pub(crate) const SANDBOX_KEPT: &str = "sandbox_kept";

/// The root a relaunch's preparation replaces with its checkout that its
/// failure can give back: one the record's host confirmed, where the
/// relaunch runs on that host again, whose `create --relaunch` reuses the
/// worktree and the box under it. Without it a failed relaunch leaves the
/// placeholder, which no later read confirms, and its close refuses
/// `root-pending` for good.
fn kept_root(lane: &Lane, r: &LaunchLane) -> Option<String> {
    (lane.mail_root_confirmed && lane.mail_host().is_some() && lane.mail_host() == r.host())
        .then(|| lane.mail_root.clone())
        .flatten()
        .filter(|root| !root.is_empty())
}

pub(crate) const WALL_RESERVATION: &str = "wall-relaunch";
const WALL_TRANSFER: &str = "wall_transfer";
const WALL_STOP_TIMED_OUT: &str = "wall_stop_timed_out";
// A lost replacement eventually gives the slot back after a timed-out
// close settles.
const WALL_RESERVATION_SECS: u64 = 30 * 60;

/// The current reservation remains the only occupancy charge. This owner
/// moves from the superseded launch to the close that will hand it off.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WallTransfer {
    Superseding(String),
    Closing(String),
}

fn end_wall_transfer(lane: &mut Document) -> bool {
    record::delete(lane, WALL_TRANSFER)
        && lane
            .get("reservation")
            .and_then(|hold| hold["reason"].as_str())
            == Some(WALL_RESERVATION)
        && record::delete(lane, "reservation")
}

fn wall_close(reason: &str, source: &str) -> bool {
    source == "wall-route"
        && matches!(
            RecoveryReason::read(reason),
            Some(RecoveryReason::UsageLimit | RecoveryReason::AuthWall)
        )
}

fn wall_close_intent<'a>(lane: &Lane, intents: &'a [Intent], id: &str) -> Option<&'a Intent> {
    intents.iter().find(|intent| {
        intent.id == id && intent.target == lane.item && intent.op == EffectOp::CloseResources
    })
}

/// The exact close owns its slot until it settles. Only a stop timeout
/// earns a handoff past the original reservation after confirmation.
/// Derive that term without changing an inherited reservation.
pub(super) fn wall_handoff_holds(lane: &Lane, intents: &[Intent], now: u64) -> bool {
    let Some(WallTransfer::Closing(id)) = lane
        .extra
        .get(WALL_TRANSFER)
        .and_then(|value| WallTransfer::deserialize(value).ok())
    else {
        return false;
    };
    wall_close_intent(lane, intents, &id).is_some_and(|close| {
        close.open()
            || (close.outcome == Outcome::Confirmed
                && close.reconciled.is_none()
                && close
                    .extra
                    .get(WALL_STOP_TIMED_OUT)
                    .and_then(Value::as_bool)
                    == Some(true)
                && close
                    .completed_at
                    .as_deref()
                    .and_then(clock::epoch_secs)
                    .is_some_and(|at| now < at.saturating_add(WALL_RESERVATION_SECS)))
    })
}

fn matches_wall_replacement(
    path: &Path,
    lane: &Lane,
    intents: &[Intent],
    id: &str,
    request: &LaunchLane,
    harness: Harness,
) -> Result<bool> {
    let Some(close) = wall_close_intent(lane, intents, id) else {
        return Ok(false);
    };
    if close.outcome != Outcome::Confirmed || close.reconciled.is_some() {
        return Ok(false);
    }
    let members = LaneMembers::of(path, close)?;
    let Some(CloseGround::NoLanding {
        reason,
        source,
        park: None,
        ..
    }) = members.close
    else {
        return Ok(false);
    };
    if members.lane_since != lane.session_since
        || members.observed_status.is_some()
        || !wall_close(&reason, &source)
        || (lane.kind.as_deref() == Some(CLOUD_KIND)) != (request.kind() == CLOUD_KIND)
    {
        return Ok(false);
    }
    let (Some(own), Some(account)) = (
        crate::watch::lanes::spent_account(lane),
        request.account.as_deref(),
    ) else {
        return Ok(false);
    };
    let canon = agent_runtime::accounts::wall::canon;
    Ok(match request.exclude_account.as_deref() {
        Some(spent) => canon(own) == canon(spent),
        // A same-account recovery omits the exclusion. Prove it can take
        // this close's reservation even when the fleet is at capacity.
        None => {
            RecoveryReason::read(&reason) == Some(RecoveryReason::AuthWall)
                && lane.harness.as_deref() == Some(harness.name())
                && crate::watch::hosted::host_of(lane) == request.host().unwrap_or("local")
                && canon(own) == canon(account)
                && crate::watch::lanes::sign_in_renewed(lane, harness, own)
        }
    })
}

/// Write the charge before the close effect can end execution, including
/// before it supersedes a preparing launch. The same close cannot renew it.
fn reserve_wall_slot(
    path: &Path,
    doc: &mut Document,
    lane: &Lane,
    request: &CloseOwnedResources,
    transfer: WallTransfer,
    env: &Env,
    host: &Host,
) -> Result<()> {
    if !request
        .no_landing
        .as_ref()
        .is_some_and(|close| close.park.is_none() && wall_close(&close.reason, &close.source))
    {
        return Ok(());
    }
    let reserved = lane
        .reservation
        .as_ref()
        .is_some_and(|r| clock::epoch_secs(&r.until).is_none_or(|until| env.now_secs < until));
    let launch_open = matches!(transfer, WallTransfer::Superseding(_));
    let charged = if lane.status.in_flight() {
        if lane.kind.as_deref() == Some(CLOUD_KIND) {
            occupancy::cloud_charge(lane, launch_open, env.now_secs).is_some()
        } else {
            occupancy::lane_charge(
                lane,
                launch_open,
                env.now_secs,
                &occupancy::read_identities(lane, host),
            )
            .is_some()
        }
    } else {
        reserved && follows_supersession(path, doc, lane)?
    };
    if !charged {
        return Ok(());
    }
    let index = lane_index(doc, &lane.item).ok_or_else(|| Error::LaneMissing {
        item: lane.item.clone(),
    })?;
    let row = lane_doc_mut(path, doc, index)?;
    if !reserved {
        let reservation = Reservation {
            reason: WALL_RESERVATION.to_owned(),
            until: clock::iso_utc(env.now_secs.saturating_add(WALL_RESERVATION_SECS)),
        };
        record::set(row, "reservation", serde_json::to_value(reservation)?);
    }
    record::set(row, WALL_TRANSFER, serde_json::to_value(transfer)?);
    Ok(())
}

fn follows_supersession(path: &Path, doc: &Document, lane: &Lane) -> Result<bool> {
    let Some(WallTransfer::Superseding(launch)) = record::field(path, &lane.extra, WALL_TRANSFER)?
    else {
        return Ok(false);
    };
    let intents = journal::intents_matching(path, doc, |intent| {
        intent.id == launch && intent.target == lane.item && intent.op == EffectOp::LaunchSession
    })?;
    let Some(intent) = intents.first() else {
        return Ok(false);
    };
    Ok(intent.outcome == Outcome::Failed
        && LaneMembers::of(path, intent)?.lane_since == lane.session_since)
}

/// The ground a close request stands on, judged on the
/// lane's recorded harness through the one identity reader. Without a
/// stated ground the session must read ended ([`ended`]): a hosted
/// viewer's harness is its provider's, which the effect reads gone before
/// it acts. A `no-landing` disposition needs a readable harness, idle or
/// gone; the idle proof is the effect's, where the screen is read.
fn close_ground(lane: &Lane, r: &CloseOwnedResources, host: &Host) -> Result<CloseGround> {
    let reading = recorded_harness(lane, host);
    let grounds = [
        r.terminal.is_some(),
        r.no_landing.is_some(),
        r.ended.is_some(),
    ];
    if grounds.iter().filter(|g| **g).count() > 1 {
        return Err(Error::CloseGroundAmbiguous {
            item: lane.item.clone(),
        });
    }
    if let Some(ended) = &r.ended {
        return Ok(CloseGround::Ended {
            source: ended.source.clone(),
        });
    }
    match (&r.terminal, &r.no_landing) {
        (Some(_), Some(_)) => Err(Error::CloseGroundAmbiguous {
            item: lane.item.clone(),
        }),
        (Some(terminal), None) => Ok(CloseGround::Terminal {
            verdict: terminal.verdict,
            source: terminal.source.clone(),
        }),
        (None, Some(disposition)) => match reading {
            Some(Reading::Unreadable { cause }) => Err(unreadable(lane, cause)),
            None | Some(Reading::Live(_) | Reading::Gone) => Ok(CloseGround::NoLanding {
                reason: disposition.reason.clone(),
                source: disposition.source.clone(),
                interrupt: disposition.interrupt,
                park: disposition.park.clone(),
            }),
        },
        (None, None) => session_ended(lane, reading.as_ref()).map(|()| CloseGround::Exited),
    }
}

/// The lane's recorded session read ended, as a close with no stated
/// ground and a restart's relaunch both need it: its harness read gone, or
/// no harness recorded and no pane either; a recorded pane with no identity
/// is a lane not known exited, whatever the status, unless that pane is a
/// viewer's, which holds no harness. A launch that settled failed on its
/// pane read gone leaves no pane ([`record_launch_outcome`]); one a close
/// superseded keeps it until the close ends what it holds. A live harness
/// refuses `lane-live`, an unreadable one `harness-unreadable`.
pub(crate) fn ended(lane: &Lane, host: &Host) -> Result<()> {
    session_ended(lane, recorded_harness(lane, host).as_ref())
}

fn session_ended(lane: &Lane, reading: Option<&Reading<Identity>>) -> Result<()> {
    let live = || Error::LaneLive {
        item: lane.item.clone(),
        status: lane.status,
    };
    match reading {
        Some(Reading::Gone) => Ok(()),
        Some(Reading::Live(_)) => Err(live()),
        Some(Reading::Unreadable { cause }) => Err(unreadable(lane, cause)),
        None if !lane.viewer() && lane.launch.as_ref().is_some_and(|l| l.pane.is_some()) => {
            Err(live())
        }
        None => Ok(()),
    }
}

fn unreadable(lane: &Lane, cause: &str) -> Error {
    Error::HarnessUnreadable {
        item: lane.item.clone(),
        pid: lane.launch.as_ref().and_then(|l| l.pid).unwrap_or(0),
        cause: cause.to_owned(),
    }
}

pub(super) fn close_owned_resources(
    path: &Path,
    doc: &mut Document,
    r: &CloseOwnedResources,
    env: &Env,
    host: &Host,
) -> Result<CloseRequested> {
    let lanes = lanes(path, doc)?;
    let lane = lanes
        .iter()
        .find(|l| l.item == r.item)
        .cloned()
        .ok_or_else(|| Error::LaneMissing {
            item: r.item.clone(),
        })?;
    if let Some(proof) = r
        .identity
        .as_ref()
        .and_then(|identity| identity.close_attempt.as_ref())
        && !proof.matches(&lane, phase_of(doc, &lane))
    {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
    }
    if let Some(target) = r
        .identity
        .as_ref()
        .and_then(|identity| identity.done_sandbox.as_ref())
    {
        if !target.matches(&lane) {
            return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
        }
        // A launch that already won cannot be superseded by a Done retry.
        // Persisting the close on this snapshot bars a later launch until
        // its provider teardown is confirmed.
        let open = journal::intents_matching(path, doc, Intent::open)?;
        let effect = match journal::open_intent(&open, EffectOp::CloseResources, &r.item)? {
            Some(mut intent) => {
                if LaneMembers::of(path, &intent)?
                    .close
                    .as_ref()
                    .and_then(CloseGround::done_sandbox)
                    != Some(target)
                {
                    return Err(
                        agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into(),
                    );
                }
                update_close_on_repeat(path, doc, &mut intent, r, &lane)?;
                Effect::Reconciled { intent }
            }
            None => {
                if r.identity
                    .as_ref()
                    .is_some_and(|id| id.retry_close.is_some())
                {
                    return Err(
                        agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into(),
                    );
                }
                let mut intent = new_intent(EffectOp::CloseResources, &r.item, env)?;
                LaneMembers {
                    lane_since: lane.session_since.clone(),
                    close_attempt: r.identity.as_ref().and_then(|id| id.close_attempt.clone()),
                    close: Some(CloseGround::DoneCleanup {
                        target: target.clone(),
                    }),
                    ..LaneMembers::default()
                }
                .write(&mut intent.extra)?;
                push_intent(path, doc, &intent)?;
                Effect::Persisted { intent }
            }
        };
        return Ok(CloseRequested { lane, effect });
    }
    if lane.status == LaneStatus::Done {
        return Err(Error::LaneDone {
            item: r.item.clone(),
        });
    }
    let mut open = journal::intents_matching(path, doc, Intent::open)?;
    let mut superseded = None;
    let standing = open_intent(&open, EffectOp::CloseResources, &r.item)?;
    if let Some(expected) = r
        .identity
        .as_ref()
        .and_then(|id| id.replace_preservation.as_deref())
        && !matches!(&standing, Standing::Same(intent) if intent.id == expected)
    {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
    }
    match standing {
        Standing::Clear => {}
        Standing::Same(mut intent) => {
            let asked = r.kind();
            let kind = CloseKind::of(LaneMembers::of(path, &intent)?.close.as_ref());
            if asked == kind {
                update_close_on_repeat(path, doc, &mut intent, r, &lane)?;
                if kind == CloseKind::Full && lane.provider_hosted() {
                    own_close_retry(path, doc, &mut intent, env)?;
                }
                return Ok(CloseRequested {
                    lane,
                    effect: Effect::Reconciled { intent },
                });
            }
            if !can_replace_held_close(path, doc, &lane, &intent, kind, asked, env)? {
                return Err(close_kind_differs(&intent, kind, asked));
            }
            // Judge the recovery admission against the intents the handoff
            // will leave standing. Both writes commit in the same snapshot.
            open.retain(|other| other.id != intent.id);
            superseded = Some(intent);
        }
        Standing::Supersedable(intent) => {
            if r.identity
                .as_ref()
                .is_some_and(|id| id.retry_close.is_some())
            {
                return Err(
                    agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into(),
                );
            }
            reserve_wall_slot(
                path,
                doc,
                &lane,
                r,
                WallTransfer::Superseding(intent.id.clone()),
                env,
                host,
            )?;
            return Ok(CloseRequested {
                lane,
                effect: Effect::Supersedes { intent },
            });
        }
    }
    if r.identity
        .as_ref()
        .and_then(|id| id.retry_close.as_deref())
        .is_some()
    {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
    }
    let lane = match &r.identity {
        Some(identity) => fill_identity(path, doc, &lane, identity)?,
        None => lane,
    };
    let ground = close_ground(&lane, r, host)?;
    let held_delivery = r
        .identity
        .as_ref()
        .and_then(|identity| identity.delivery_proof.as_ref())
        .map(|proof| {
            admit_delivery(
                doc,
                &lane,
                proof,
                r.identity
                    .as_ref()
                    .and_then(|identity| identity.close_attempt.as_ref()),
            )
        })
        .transpose()?;
    if ground.merged()
        && r.identity
            .as_ref()
            .and_then(|id| id.close_attempt.as_ref())
            .and_then(state::CloseAttempt::merge_recovery)
            .is_none()
    {
        return Err(agent_runtime::Error::refused(
            "close-out-owed",
            &[("item", &r.item), ("route", "close-lane")],
        )
        .into());
    }
    // A recovery ground retires the lane for the record's own relaunch,
    // which meets the holders of its paths standing now: judged here, by
    // every caller's close, a relaunch they refuse leaves the lane as it
    // stood instead of stopped with no relaunch.
    if let CloseGround::NoLanding { reason, .. } = &ground
        && RecoveryReason::read(reason).is_some()
    {
        admission::relaunch_held(
            path,
            &lanes,
            &open,
            &lane,
            lane.tracker.as_deref(),
            lane.repo.as_deref(),
            None,
            env,
            host,
        )?;
    }
    let mut intent = new_intent(EffectOp::CloseResources, &r.item, env)?;
    if let Some(prior) = superseded {
        let mut observation = prior.observation.unwrap_or_default();
        observation["superseded_by"] = json!(intent.id);
        super::fleet_transition(
            path,
            doc,
            &super::Request::RecordOutcome(Box::new(RecordOutcome {
                intent_id: prior.id,
                outcome: Outcome::Failed,
                launch: None,
                session_id: None,
                server_start: None,
                server_socket: None,
                window: None,
                home: None,
                watch: None,
                members: Map::new(),
                observation: Some(observation),
                while_owner: prior.owner,
                principal_keys: None,
                notice: None,
                set_revision: prior.obligations.map(|owed| owed.revision),
            })),
            env,
            None,
        )?;
    }
    reserve_wall_slot(
        path,
        doc,
        &lane,
        r,
        WallTransfer::Closing(intent.id.clone()),
        env,
        host,
    )?;
    LaneMembers {
        lane_since: lane.session_since.clone(),
        close: Some(ground),
        close_attempt: r.identity.as_ref().and_then(|id| id.close_attempt.clone()),
        held_delivery,
        close_completion: r.identity.as_ref().and_then(|id| id.close_completion),
        checklist_pending: r.identity.as_ref().and_then(|id| id.checklist_pending),
        mail_guard: r
            .identity
            .as_ref()
            .and_then(|identity| identity.mail_guard.then_some(true)),
        cycle: r.cycle.clone(),
        disposed: r.disposed.clone(),
        box_gap: r.box_gap.clone(),
        box_gap_comment: r
            .box_gap
            .as_ref()
            .and(r.identity.as_ref())
            .and_then(|id| id.box_gap_comment.clone()),
        box_check_delivery: r.recorded_box_delivery(),
        ..LaneMembers::default()
    }
    .write(&mut intent.extra)?;
    push_intent(path, doc, &intent)?;
    Ok(CloseRequested {
        lane,
        effect: Effect::Persisted { intent },
    })
}

fn phase_of(doc: &Document, lane: &Lane) -> Option<super::cycle::PhaseWindow> {
    let log: &[Value] = doc
        .get("fleet_log")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    super::cycle::phase_window(lane, log)
}

fn admit_delivery(
    doc: &Document,
    lane: &Lane,
    proof: &state::DeliveryProof,
    attempt: Option<&state::CloseAttempt>,
) -> Result<state::HeldDelivery> {
    crate::verify::validate_repo(&proof.key.repo)?;
    if phase_of(doc, lane).unwrap_or(super::cycle::PhaseWindow::Unread) != proof.phase {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &lane.item)]).into());
    }
    if proof.at.is_some_and(|at| at < proof.phase.since()) {
        return Err(agent_runtime::Error::refused(
            "delivery-outside-phase",
            &[("item", &lane.item)],
        )
        .into());
    }
    if proof.phase.needs_attempt_proof()
        && !attempt.is_some_and(|attempt| {
            attempt.merge_recovery() == Some(false)
                && attempt.proven_delivery() == Some(&proof.key.request())
        })
    {
        return Err(agent_runtime::Error::refused(
            "delivery-phase-unproved",
            &[("item", &lane.item)],
        )
        .into());
    }
    let mut issue_repos = BTreeMap::new();
    let mut remember_issue = |item: &str, tracker: Option<&str>, repo: Option<&str>| {
        if item.starts_with("issue-")
            && crate::watch::tracker::tracker_of(tracker, item) != "linear"
            && let Some(repo) = repo.filter(|repo| !repo.is_empty())
        {
            issue_repos.insert(item.to_owned(), repo.to_ascii_lowercase());
        }
    };
    remember_issue(&lane.item, lane.tracker.as_deref(), lane.repo.as_deref());
    let joins = lane
        .carried
        .iter()
        .filter_map(|entry| {
            let at = clock::epoch_secs(&entry.at)?;
            if !proof.phase.contains(at) {
                return None;
            }
            remember_issue(&entry.item, entry.tracker.as_deref(), entry.repo.as_deref());
            Some((entry.item.clone(), at))
        })
        .collect();
    Ok(state::HeldDelivery {
        proof: proof.clone(),
        joins,
        issue_repos,
    })
}

/// Record additional requirements and landing evidence on the open close.
fn update_close_on_repeat(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    r: &CloseOwnedResources,
    lane: &Lane,
) -> Result<()> {
    let mut members = LaneMembers::of(path, intent)?;
    let incoming = r.identity.as_ref();
    let close_attempt = incoming.and_then(|id| id.close_attempt.as_ref());
    let delivery = incoming.and_then(|id| id.delivery_proof.as_ref());
    if incoming
        .and_then(|id| id.retry_close.as_deref())
        .is_some_and(|expected| expected != intent.id)
        || members
            .close_attempt
            .as_ref()
            .is_some_and(|held| !held.matches(lane, phase_of(doc, lane)))
    {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
    }
    let bind_attempt = members.close_attempt.is_none() && close_attempt.is_some();
    if bind_attempt
        && (incoming.and_then(|id| id.retry_close.as_deref()) != Some(intent.id.as_str())
            || !matches!(
                intent_lane(path, doc, intent, None)?,
                IntentTarget::Current { .. }
            ))
    {
        return Err(agent_runtime::Error::refused("lane-moved", &[("item", &r.item)]).into());
    }
    let mut delivery_changed = false;
    if let Some(proof) = delivery {
        match members.delivery_key(lane.repo.as_deref()) {
            Ok(Some(held)) if held == proof.key => {}
            Ok(Some(_)) => {
                return Err(agent_runtime::Error::refused(
                    "merge-delivery-mismatch",
                    &[("item", &r.item)],
                )
                .into());
            }
            Ok(None) => {
                return Err(agent_runtime::Error::refused(
                    "held-delivery-unresolved",
                    &[("item", &r.item)],
                )
                .into());
            }
            Err(cause) => {
                let recovery = incoming.and_then(|id| id.legacy_delivery_recovery.as_ref());
                let recorded_attempt = members.close_attempt.is_some()
                    || intent.obligations.is_some()
                        && !agent_runtime::intent::launch_obligations(lane.launch.as_ref())
                            .is_empty();
                if !recorded_attempt
                    || !recovery.is_some_and(|recovery| {
                        recovery.matches(lane, phase_of(doc, lane))
                            && recovery.merge_recovery() == Some(true)
                            && recovery.proven_delivery() == Some(&proof.key.request())
                    })
                    || !matches!(
                        intent_lane(path, doc, intent, None)?,
                        IntentTarget::Current { .. }
                    )
                {
                    return Err(agent_runtime::Error::refused(cause, &[("item", &r.item)]).into());
                }
            }
        }
        if let Some(held) = members.held_delivery.as_mut() {
            if held.proof.phase != proof.phase
                || proof.at.is_some_and(|at| at < proof.phase.since())
                || held
                    .proof
                    .at
                    .zip(proof.at)
                    .is_some_and(|(held, incoming)| held != incoming)
            {
                return Err(agent_runtime::Error::refused(
                    "merge-delivery-mismatch",
                    &[("item", &r.item)],
                )
                .into());
            }
            if held.proof.at.is_none() && proof.at.is_some() {
                held.proof.at = proof.at;
                delivery_changed = true;
            }
        } else {
            let mut recovered = admit_delivery(doc, lane, proof, close_attempt)?;
            recovered.joins.clear();
            members.held_delivery = Some(recovered);
            delivery_changed = true;
        }
    }
    let completed = incoming.and_then(|id| id.close_completion);
    let completion_changed = completed.is_some() && members.close_completion != completed;
    let checklist = incoming.and_then(|id| id.checklist_pending);
    let checklist_changed = checklist.is_some() && members.checklist_pending != checklist;
    let cycle = members.cycle.is_none() && r.cycle.is_some();
    let disposed = members.disposed.is_none() && r.disposed.is_some();
    let matches_delivery = |checked: &state::BoxDelivery| {
        members.held_delivery.as_ref().map_or_else(
            || {
                members
                    .box_check_delivery
                    .as_ref()
                    .is_some_and(|held| held.same_pull(checked))
            },
            |held| held.proof.key == state::DeliveryKey::pull(&checked.repo, checked.pr),
        )
    };
    let box_delivery = r.recorded_box_delivery();
    let matching_box_key = r.box_check_delivery.as_ref().is_some_and(matches_delivery);
    let admit_box_key =
        checklist == Some(true) && members.box_check_delivery.is_none() && matching_box_key;
    let same_check = checklist != Some(true)
        && matching_box_key
        && box_delivery.as_ref().is_some_and(matches_delivery);
    let first_gap = members.box_gap.is_none()
        && r.box_gap.is_some()
        && (members.held_delivery.is_none() || box_delivery.as_ref().is_some_and(matches_delivery));
    let box_gap_comment = r
        .box_gap
        .as_ref()
        .and(incoming)
        .and_then(|identity| identity.box_gap_comment.as_ref());
    let box_gap = first_gap
        || (same_check
            && (members.box_gap != r.box_gap
                || members.box_gap_comment.as_ref() != box_gap_comment));
    let mail_guard =
        members.mail_guard != Some(true) && r.identity.as_ref().is_some_and(|id| id.mail_guard);
    if !(cycle
        || disposed
        || box_gap
        || mail_guard
        || bind_attempt
        || delivery_changed
        || completion_changed
        || checklist_changed
        || admit_box_key)
    {
        return Ok(());
    }
    if mail_guard {
        members.mail_guard = Some(true);
    }
    if bind_attempt {
        members.close_attempt = close_attempt.cloned();
    }
    if completion_changed {
        members.close_completion = completed;
    }
    if checklist_changed {
        members.checklist_pending = checklist;
    }
    if cycle {
        members.cycle = r.cycle.clone();
    }
    if disposed {
        members.disposed = r.disposed.clone();
    }
    if box_gap {
        members.box_gap = r.box_gap.clone();
        members.box_gap_comment = box_gap_comment.cloned();
    }
    if box_gap || admit_box_key {
        members.box_check_delivery = box_delivery;
    }
    members.write(&mut intent.extra)?;
    let rows = record::array_mut(path, doc, "intents")?;
    let index = rows
        .iter()
        .position(|row| row.get("id").and_then(Value::as_str) == Some(intent.id.as_str()))
        .ok_or_else(|| {
            Error::Runtime(agent_runtime::Error::IntentUnknown {
                id: intent.id.clone(),
            })
        })?;
    members.write(record::element_mut(path, rows, index, "intents")?)
}

/// The lane record with each identity field the close names written where
/// the record leaves it empty; a value the record already carries wins, and
/// a different one refuses `record-invalid field= recorded= option=`, since
/// the caller and the record disagree about which lane this is.
fn fill_identity(
    path: &Path,
    doc: &mut Document,
    lane: &Lane,
    identity: &CloseIdentity,
) -> Result<Lane> {
    let fills = identity_fills(lane, identity)?;
    if fills.is_empty() {
        return Ok(lane.clone());
    }
    let lanes = lanes(path, doc)?;
    let index = lanes
        .iter()
        .position(|l| l.item == lane.item)
        .ok_or_else(|| Error::LaneMissing {
            item: lane.item.clone(),
        })?;
    let record = lane_doc_mut(path, doc, index)?;
    for (field, value) in fills {
        record::set(record, field, Value::from(value));
    }
    lane_at(path, doc, index)
}

/// The identity fields a close writes onto `lane`: each named field the
/// record leaves empty; a named value the record contradicts refuses
/// `record-invalid field= recorded= option=`.
pub fn identity_fills(
    lane: &Lane,
    identity: &CloseIdentity,
) -> Result<Vec<(&'static str, String)>> {
    let fields = [
        (
            "harness",
            lane.harness.as_deref(),
            identity.harness.as_deref(),
        ),
        (
            "tracker",
            lane.tracker.as_deref(),
            identity.tracker.as_deref(),
        ),
        ("repo", lane.repo.as_deref(), identity.repo.as_deref()),
    ];
    // GitHub reads a repository's name without case.
    let same = |field: &str, recorded: &str, option: &str| match field {
        "repo" => recorded.eq_ignore_ascii_case(option),
        _ => recorded == option,
    };
    let mut fills = Vec::new();
    for (field, recorded, option) in fields {
        match (
            recorded.filter(|v| !v.is_empty()),
            option.filter(|v| !v.is_empty()),
        ) {
            (Some(recorded), Some(option)) if !same(field, recorded, option) => {
                return Err(agent_runtime::Error::refused(
                    "record-invalid",
                    &[
                        ("item", &lane.item),
                        ("field", field),
                        ("recorded", recorded),
                        ("option", option),
                    ],
                )
                .into());
            }
            (None, Some(option)) => fills.push((field, option.to_owned())),
            (Some(_) | None, _) => {}
        }
    }
    Ok(fills)
}

/// A reservation's term must be a stamp after the clock.
fn check_reservation(item: &str, reservation: &Reservation, env: &Env) -> Result<()> {
    match clock::epoch_secs(&reservation.until) {
        Some(until) if until > env.now_secs => Ok(()),
        Some(_) | None => Err(Error::ReservationInvalid {
            item: item.to_owned(),
            until: reservation.until.clone(),
        }),
    }
}

pub(super) fn park_lane(
    path: &Path,
    doc: &mut Document,
    r: &ParkLane,
    env: &Env,
) -> Result<LaneParked> {
    let lanes = lanes(path, doc)?;
    let index = lanes
        .iter()
        .position(|l| l.item == r.item)
        .ok_or_else(|| Error::LaneMissing {
            item: r.item.clone(),
        })?;
    journal::no_open_intent(&intents(path, doc)?, &r.item)?;
    let lane = &lanes[index];
    // A park stops a hosted sandbox with its disk kept; a local lane has
    // none, as `close-lane`'s park refuses it.
    if lane.host.is_none() || lane.kind.as_deref() == Some("local") {
        return Err(Error::ParkRefused {
            item: r.item.clone(),
            reason: "local",
        });
    }
    match lane.status {
        LaneStatus::Done => Err(Error::LaneDone {
            item: r.item.clone(),
        }),
        LaneStatus::Parked => Ok(LaneParked {
            lane: lane.clone(),
            parked_now: false,
        }),
        // The hosted harness stop and sandbox stop precede the park and are
        // the host adapter's, and this record moves only a lane they ended.
        LaneStatus::Preparing | LaneStatus::Running => Err(Error::LaneLive {
            item: r.item.clone(),
            status: lane.status,
        }),
        LaneStatus::Stopped if r.owed => {
            let row = lane_doc_mut(path, doc, index)?;
            record::set(row, state::SANDBOX, state::STANDING);
            record::set(row, state::PARK_OWED, serde_json::to_value(r.owed_mark())?);
            Ok(LaneParked {
                lane: lane_at(path, doc, index)?,
                parked_now: false,
            })
        }
        LaneStatus::Stopped => {
            if let Some(reservation) = &r.reservation {
                check_reservation(&r.item, reservation, env)?;
            }
            let mut parked = Map::new();
            parked.insert("head".to_owned(), Value::from(r.head.as_str()));
            parked.insert("repo".to_owned(), Value::from(r.repo.as_str()));
            parked.insert("at".to_owned(), Value::from(env.iso()));
            if r.hold {
                parked.insert("hold".to_owned(), Value::Bool(true));
            }
            if let Some(pr) = r.pr {
                parked.insert("pr".to_owned(), Value::from(pr));
            }
            if let Some(until_pr) = r.until_pr {
                parked.insert("until_pr".to_owned(), Value::from(until_pr));
            }
            if let Some(until_repo) = &r.until_repo {
                parked.insert("until_repo".to_owned(), Value::from(until_repo.as_str()));
            }
            if let Some(ask) = &r.ask {
                parked.insert("ask".to_owned(), Value::from(ask.as_str()));
            }
            let row = lane_doc_mut(path, doc, index)?;
            record::set(row, "status", LaneStatus::Parked.word());
            record::set(row, "parked", Value::Object(parked));
            sandbox_ended(row);
            record::delete(row, "pending_pr");
            end_wall_transfer(row);
            if let Some(reservation) = &r.reservation {
                record::set(row, "reservation", serde_json::to_value(reservation)?);
            }
            Ok(LaneParked {
                lane: lane_at(path, doc, index)?,
                parked_now: true,
            })
        }
    }
}

pub(super) fn reserve_lane(
    path: &Path,
    doc: &mut Document,
    r: &ReserveLane,
    env: &Env,
) -> Result<LaneReserved> {
    let lanes = lanes(path, doc)?;
    let index = lanes
        .iter()
        .position(|l| l.item == r.item)
        .ok_or_else(|| Error::LaneMissing {
            item: r.item.clone(),
        })?;
    if lanes[index].status == LaneStatus::Done {
        return Err(Error::LaneDone {
            item: r.item.clone(),
        });
    }
    let reservation = Reservation {
        reason: r.reason.clone(),
        until: r.until.clone(),
    };
    check_reservation(&r.item, &reservation, env)?;
    let lane = lane_doc_mut(path, doc, index)?;
    record::delete(lane, WALL_TRANSFER);
    record::set(lane, "reservation", serde_json::to_value(&reservation)?);
    Ok(LaneReserved {
        lane: lane_at(path, doc, index)?,
    })
}

pub(super) fn release_lane(
    path: &Path,
    doc: &mut Document,
    r: &ReleaseLane,
) -> Result<LaneReleased> {
    let lanes = lanes(path, doc)?;
    let index = lanes
        .iter()
        .position(|l| l.item == r.item)
        .ok_or_else(|| Error::LaneMissing {
            item: r.item.clone(),
        })?;
    // The request names the attempt it releases; the lane on a later
    // attempt is not that one, and the request changes nothing.
    if lanes[index].session_since.as_deref() != Some(r.session_since.as_str()) {
        return Err(Error::AttemptStale {
            item: r.item.clone(),
            session_since: r.session_since.clone(),
            current: lanes[index].session_since.clone(),
        });
    }
    // A refused replacement can ask the watch to release this hold while
    // the close still owns it. Check the owner under the fleet write lock.
    let wall_release = r.reason.as_deref() == Some(WALL_RESERVATION);
    if wall_release
        && let Some(WallTransfer::Closing(id)) =
            record::field(path, &lanes[index].extra, WALL_TRANSFER)?
        && !journal::intents_matching(path, doc, |intent| {
            intent.id == id
                && intent.target == r.item
                && intent.op == EffectOp::CloseResources
                && intent.open()
        })?
        .is_empty()
    {
        return Ok(LaneReleased {
            lane: lane_at(path, doc, index)?,
            released_now: false,
        });
    }
    let lane = lane_doc_mut(path, doc, index)?;
    let released_now = if wall_release {
        end_wall_transfer(lane)
    } else if r.reason.as_deref().is_none_or(|reason| {
        lane.get("reservation")
            .and_then(|reservation| reservation["reason"].as_str())
            == Some(reason)
    }) {
        record::delete(lane, WALL_TRANSFER);
        record::delete(lane, "reservation")
    } else {
        false
    };
    Ok(LaneReleased {
        lane: lane_at(path, doc, index)?,
        released_now,
    })
}

/// The lane an intent targets, as it stands, or the reading that its record
/// moved under the intent: the lane is gone, moved under the intent's keys
/// ([`lane_moved`]), or closed under a launch intent, which an earlier
/// close does from any status.
pub(super) enum IntentTarget {
    Current { index: usize },
    Moved { observed: Option<LaneStatus> },
}

/// Whether `lane` moved under an intent written at `keys`: its
/// `session_since` is not the intent's, or its launch names a
/// pane or an identity the intent's set did not record under the harness
/// role. The one judgement: the handle applies it before it acts, and the
/// store applies it before it moves the lane, on the same inputs. A stamp
/// alone never decides, since a record may carry whole seconds.
pub fn lane_moved(lane: &Lane, keys: &PrincipalKeys) -> bool {
    lane.session_since != keys.since
        || agent_runtime::intent::launch_obligations(lane.launch.as_ref())
            .iter()
            .any(|named| !keys.keys.contains(named))
}

/// The target of `intent` under `keys`, the terminal's where it carries
/// them, else the intent's own recorded set's; an intent with neither is
/// judged by its stamp alone, the one reading a hand-written outcome
/// has.
pub(super) fn intent_lane(
    path: &Path,
    doc: &Document,
    intent: &Intent,
    keys: Option<&PrincipalKeys>,
) -> Result<IntentTarget> {
    let lanes = lanes(path, doc)?;
    let Some(index) = lanes.iter().position(|l| l.item == intent.target) else {
        return Ok(IntentTarget::Moved { observed: None });
    };
    let lane = &lanes[index];
    let members = LaneMembers::of(path, intent)?;
    if let Some(target) = members.close.as_ref().and_then(CloseGround::done_sandbox) {
        return Ok(if target.matches(lane) {
            IntentTarget::Current { index }
        } else {
            IntentTarget::Moved {
                observed: Some(lane.status),
            }
        });
    }
    let since = members.lane_since;
    let recorded = intent.obligations.as_ref().map(|record| PrincipalKeys {
        since: since.clone(),
        keys: record.principal_keys(Role::Harness),
    });
    let moved = match keys.or(recorded.as_ref()) {
        Some(keys) => lane_moved(lane, keys),
        None => lane.session_since != since,
    } || members
        .close_attempt
        .as_ref()
        .is_some_and(|proof| !proof.matches(lane, phase_of(doc, lane)))
        || (intent.op == EffectOp::LaunchSession && lane.status == LaneStatus::Done);
    if moved {
        return Ok(IntentTarget::Moved {
            observed: Some(lane.status),
        });
    }
    Ok(IntentTarget::Current { index })
}

/// Note on a lane intent the status its lane read when the lane had moved
/// under it: on the intent as the outcome reports it, and on its row where a
/// status was read. orch's arm is the one writer of the member.
pub(super) fn observe_status(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    observed: Option<LaneStatus>,
) -> Result<()> {
    let mut members = LaneMembers::of(path, intent)?;
    members.observed_status = observed;
    members.write(&mut intent.extra)?;
    if observed.is_some() {
        let rows = record::array_mut(path, doc, "intents")?;
        let index = rows
            .iter()
            .position(|row| row.get("id").and_then(Value::as_str) == Some(intent.id.as_str()))
            .ok_or_else(|| {
                Error::Runtime(agent_runtime::Error::IntentUnknown {
                    id: intent.id.clone(),
                })
            })?;
        members.write(record::element_mut(path, rows, index, "intents")?)?;
    }
    Ok(())
}

/// Record the fleet's tmux session where none is recorded yet, the
/// first launch's `.tmux.session //= $s`.
pub(super) fn record_tmux_session(path: &Path, doc: &mut Document, session: &str) -> Result<()> {
    if matches!(doc.get("tmux"), None | Some(Value::Null)) {
        record::set(doc, "tmux", json!({"session": session}));
        return Ok(());
    }
    let tmux = record::object_mut(path, doc, "tmux")?;
    if matches!(tmux.get("session"), None | Some(Value::Null)) {
        record::set(tmux, "session", session);
    }
    Ok(())
}

/// Write an open intent's phase. A closed intent refuses `intent-complete`:
/// its effect has no next step to wait on.
pub(super) fn record_phase(
    path: &Path,
    doc: &mut Document,
    r: &RecordPhase,
) -> Result<PhaseRecorded> {
    let intents = intents(path, doc)?;
    let index = intents
        .iter()
        .position(|i| i.id == r.intent_id)
        .ok_or_else(|| {
            Error::Runtime(agent_runtime::Error::IntentUnknown {
                id: r.intent_id.clone(),
            })
        })?;
    let mut intent = intents[index].clone();
    if !intent.open() {
        return Err(Error::Runtime(agent_runtime::Error::IntentComplete {
            id: intent.id.clone(),
            outcome: intent.outcome,
        }));
    }
    intent.phase = Some(r.phase.clone());
    let rows = record::array_mut(path, doc, "intents")?;
    let row = record::element_mut(path, rows, index, "intents")?;
    record::set(row, "phase", serde_json::to_value(&r.phase)?);
    Ok(PhaseRecorded { intent })
}

/// The lane's own members of a launch's `record-outcome` request, carried
/// in the request's `members`, which the engine and the journal never read:
/// the one view the launch writes them through and the arm reads them
/// through.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LaneOutcome {
    /// The tmux session a confirmed launch opened in; the fleet records the
    /// first as `tmux.session`, as the first launch does.
    #[serde(default)]
    pub tmux_session: Option<String>,
    /// The root a confirmed lane's files are read under, where its host
    /// named one: a hosted lane's worktree on its host, a cloud lane's
    /// worktree the launch made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_root: Option<String>,
    /// The launch named no home, written as the lane's `home_implicit`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_implicit: bool,
    /// The lane's harness runs under its provider and no process here:
    /// a pane the launch publishes, a tmux one alone, is only a window a
    /// person watches it through. Written as the lane's `viewer`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub viewer: bool,
    /// The local Claude lane's row boundary recorded before the window opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_rows_at_launch: Option<usize>,
}

impl LaneOutcome {
    /// The members as the request carries them; one that is not the shape
    /// the arm reads refuses `request-invalid`.
    fn of(path: &Path, r: &RecordOutcome) -> Result<LaneOutcome> {
        serde_json::from_value(Value::Object(r.members.clone())).map_err(|e| Error::Request {
            path: path.to_path_buf(),
            cause: e.to_string(),
        })
    }

    /// The members the launch writes into its outcome's request.
    pub fn members(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(members)) => members,
            Ok(_) | Err(_) => unreachable!("the lane outcome is a JSON object"),
        }
    }
}

pub(crate) const PRIVATE_SETTINGS_BINDS: &str = "private_settings_binds";
pub(crate) const PI_SESSION_DIR: &str = "pi_session_dir";
/// A path and its [device, inode] at launch. The recorded list holds the
/// host paths the launch covers and, for a linked `user-settings` folder,
/// the link's own path with the folder's identity. It omits the seat paths
/// the launch also covers, which may exist only inside the lane.
pub(crate) type SettingsBind = (PathBuf, [u64; 2]);

/// The launch arms of `record-outcome` on the lane at `index`, judged
/// current by the caller. `confirmed` runs the lane with the identity and
/// session the effect read, `failed` stops it and drops a pane with no
/// identity that its settle read gone, `unconfirmed` keeps the pane the
/// effect holds so a reconcile can re-observe it.
pub(super) fn record_launch_outcome(
    path: &Path,
    doc: &mut Document,
    intent: &Intent,
    r: &RecordOutcome,
    at: &str,
    index: usize,
    recorded: &mut TargetMoved,
) -> Result<()> {
    let selection = LaneMembers::of(path, intent)?.selection;
    let members = LaneOutcome::of(path, r)?;
    match r.outcome {
        Outcome::Confirmed => {
            if let Some(session) = &members.tmux_session {
                record_tmux_session(path, doc, session)?;
            }
            let local = lane_at(path, doc, index)?.mail_host().is_none();
            let hosted_root = members.mail_root.is_some() && !local;
            let lane = lane_doc_mut(path, doc, index)?;
            // The whole selection, null where the request named none: the
            // session that runs is this request's, so no account, model or
            // effort of the earlier session survives into its record.
            if let Some(selection) = &selection {
                record::set(lane, "harness", selection.harness.as_str());
                // The record's harness and a relaunch's named word change
                // here alone, so a launch that fails leaves the record the
                // pair it had. A word the confirmed harness cannot carry, a
                // kept one on a move onto Pi, which has none, would refuse
                // every relaunch composed from the record
                // `permission-unrepresentable`, after that relaunch's close
                // had retired the predecessor.
                if let Some(permission) = &selection.permission {
                    record::set(lane, "permission", permission.as_str());
                }
                let kept: Vec<String> = lane
                    .get("permission")
                    .and_then(Value::as_str)
                    .map(|p| p.split_whitespace().map(str::to_owned).collect())
                    .unwrap_or_default();
                if permission_meaning_on(&selection.harness, &kept).is_err() {
                    record::set(lane, "permission", Value::Null);
                }
                for (key, value) in [
                    ("account", &selection.account),
                    ("model", &selection.model),
                    ("effort", &selection.effort),
                ] {
                    record::set(lane, key, string_or_null(value));
                }
                record::set(lane, "class", selection.class.word());
                record::set(lane, "class_reason", selection.class_reason.as_str());
                if !selection.class.below_standard() {
                    record::delete(lane, "class_missed");
                }
            }
            if let Some(window) = &r.window {
                record::set(lane, "window", window.as_str());
            }
            // The root a hosted or cloud lane's files are read under is
            // known only once its host answered.
            if r.members.contains_key("mail_root") {
                record::set(lane, "mail_root", string_or_null(&members.mail_root));
            }
            if hosted_root {
                record::set(lane, "mail_root_confirmed", true);
            }
            record::set(lane, "status", LaneStatus::Running.word());
            let binds = r
                .observation
                .as_ref()
                .and_then(|o| o.get(PRIVATE_SETTINGS_BINDS));
            if let Some(binds) = binds {
                record::set(lane, PRIVATE_SETTINGS_BINDS, binds.clone());
            } else {
                record::delete(lane, PRIVATE_SETTINGS_BINDS);
            }
            sandbox_ended(lane);
            record::delete(lane, state::RESTART_CLOSED);
            record::set(lane, "running_at", at);
            record::set(lane, "launch", serde_json::to_value(&r.launch)?);
            record::delete(lane, PI_SESSION_DIR);
            if local
                && let Some(launch) = &r.launch
                && let Some(opened) = intent.phase.as_ref().and_then(Phase::opened)
                && let Some(tmux) = opened.tmux()
                && launch_names_opening(launch, tmux)
            {
                if let Some(server) = server_in_receipt(tmux) {
                    record::set(lane, TMUX_REACH, serde_json::to_value(server)?);
                    record::delete(lane, LEGACY_TMUX_REACH);
                }
                if let Some(dir) = &opened.pi_session_dir {
                    record::set(lane, PI_SESSION_DIR, serde_json::to_value(dir)?);
                }
            }
            if let Some(position) = members.session_rows_at_launch {
                record::set(lane, "session_rows_at_launch", position);
            } else {
                record::delete(lane, "session_rows_at_launch");
            }
            if members.viewer {
                record::set(lane, "viewer", true);
            } else {
                record::delete(lane, "viewer");
            }
            bind_session(lane, r.session_id.as_deref());
            // The home a local launch read its sessions under, which a
            // relaunch reads the bound session from, and whether it named it.
            if let Some(home) = &r.home {
                record::set(lane, "home", home.as_str());
                if members.home_implicit {
                    record::set(lane, "home_implicit", true);
                } else {
                    record::delete(lane, "home_implicit");
                }
            }
            recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
        }
        Outcome::Failed => {
            // The reconcile's pane-gone settle (`observed: gone`) read the
            // pane an unconfirmed launch kept with no identity gone, and no
            // later read re-observes it: left on the record, it reads as a
            // session not known exited ([`ended`]). A settle a close
            // superseded keeps the pane, which that close stops by.
            let pane_gone = r
                .observation
                .as_ref()
                .and_then(|o| o.get("observed"))
                .is_some_and(|o| o == "gone");
            let current = lane_at(path, doc, index)?;
            let pane_only = current
                .launch
                .as_ref()
                .is_some_and(|l| occupancy::identity_of(l).is_none());
            // A handoff phase, a create after a park, or a superseded
            // start leaves a sandbox that close must judge anew. The
            // phase survives both reconciliation and supersession.
            let post_park_sandbox = current.parked_last()
                && current.mail_host().is_some_and(|host| !host.is_empty())
                && intent.phase.as_ref().is_some_and(|phase| {
                    state::hosted_handoff(phase)
                        || matches!(phase, Phase::Preparing { step, .. }
                        if step == state::HOST_CREATE
                            || (step == state::HOST_START
                                && r.observation.as_ref().is_some_and(|o| {
                                    o.get("preparing").is_some_and(Value::is_object)
                                })))
                });
            // The checkout a hosted launch's preparation wrote as its root
            // is a placeholder until the host confirms one. A first launch
            // whose create the provider acknowledged, failed before it
            // asked for its harness's start, left no session to write a box
            // there: the record keeps no root and its close reads none
            // ([`Lane::launch_unstarted`]). A relaunch gives back the root
            // its host confirmed ([`kept_root`]) only where the run that
            // settles its failure took up the sandbox that root stands in
            // and its create then failed naming no other holder of the item
            // ([`SANDBOX_KEPT`]). Every other failure keeps the placeholder
            // the close reads pending.
            let unstarted = r
                .observation
                .as_ref()
                .and_then(|o| o.get(state::HARNESS_UNSTARTED))
                .and_then(Value::as_bool)
                == Some(true);
            let sandbox_kept = r
                .observation
                .as_ref()
                .and_then(|o| o.get(SANDBOX_KEPT))
                .and_then(Value::as_bool)
                == Some(true);
            let kept =
                record::field::<String>(path, &intent.extra, KEPT_ROOT)?.filter(|_| sandbox_kept);
            let lane = lane_doc_mut(path, doc, index)?;
            let start = r
                .observation
                .as_ref()
                .and_then(|o| o.get("host_start"))
                .and_then(Value::as_str);
            let start_failed = matches!(
                start,
                Some(HOST_START_REFUSED | crate::watch::hosted::ITEM_UNKNOWN)
            );
            // Repeat writing admission if preparation failed before opening
            // a local pane or requesting the retained sandbox, or the
            // provider definitively refused start.
            if (intent.phase.is_none() || start_failed)
                && let Some(previous) =
                    record::field::<PreviousAdmission>(path, &intent.extra, WRITING_RELAUNCH)?
            {
                previous.restore(lane);
            }
            record::set(lane, "status", LaneStatus::Stopped.word());
            if pane_gone && pane_only {
                record::set(lane, "launch", Value::Null);
            }
            if unstarted {
                record::set(lane, "mail_root", Value::Null);
                record::set(lane, state::UNSTARTED, true);
            } else if let Some(root) = kept {
                record::set(lane, "mail_root", root);
                record::set(lane, "mail_root_confirmed", true);
            }
            if post_park_sandbox
                || r.observation
                    .as_ref()
                    .and_then(|o| o.get(state::SANDBOX))
                    .is_some_and(|s| s == state::STANDING)
            {
                record::set(lane, state::SANDBOX, state::STANDING);
            }
            recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
        }
        Outcome::Unconfirmed => {
            // The window opened but the composer was not read in the bound.
            // Persist the pane the effect holds on the lane's `launch` so a
            // reconcile can re-observe it; the lane stays `preparing`. A
            // relaunch that wrote `launch: null` keeps that until the effect
            // names a pane.
            if r.launch.is_some() {
                let lane = lane_doc_mut(path, doc, index)?;
                record::set(lane, "launch", serde_json::to_value(&r.launch)?);
                recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
            }
        }
        Outcome::NotStarted => {}
    }
    Ok(())
}

/// The one write of a lane record's native session: the launch's confirm
/// and a session its own harness process starts in place of the bound one.
fn bind_session(lane: &mut Document, session: Option<&str>) {
    record::set(lane, "session_id", session.map_or(Value::Null, Value::from));
}

/// The first lane record of `item` bound to `session`, which the lane's own
/// harness process started, where that record runs the launch `launch`
/// names; a lane that runs another launch, or none, is left as it is, so a
/// call judged against a launch a relaunch has replaced binds nothing. The
/// attempt's stamp and the launch stay the launch's own.
pub(crate) fn rebind_session(
    doc: &mut Document,
    item: &str,
    session: &str,
    launch: &Identity,
) -> Value {
    let lane = doc
        .get_mut("lanes")
        .and_then(Value::as_array_mut)
        .and_then(|lanes| {
            lanes
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .find(|lane| lane.get("item").and_then(Value::as_str) == Some(item))
        });
    let Some(lane) = lane else {
        return json!({"bound": false});
    };
    let running = lane.get("status").and_then(Value::as_str) == Some(LaneStatus::Running.word());
    let runs = lane.get("launch").is_some_and(|recorded| {
        recorded.get("pid").and_then(Value::as_u64) == Some(u64::from(launch.pid))
            && recorded.get("start").and_then(Value::as_str) == Some(launch.start.as_str())
    });
    if !running || !runs {
        return json!({"bound": false});
    }
    bind_session(lane, Some(session));
    json!({"bound": true})
}

/// The cloud session's close row a cloud lane's close writes beside its own:
/// the session and account the record names, `none` where it names none,
/// and the last directive's send result, credit and the CLI's words where
/// the record carries one, so the session the operator archives stays named
/// once the record is done.
fn cloud_close_row(lane: &Document, item: &str, at: &str) -> Option<Value> {
    if lane.get("kind").and_then(Value::as_str) != Some(super::CLOUD_KIND) {
        return None;
    }
    let mut text = format!(
        "cloud lane closed; session={} account={}",
        cloud_word(lane, "session_id"),
        cloud_word(lane, "account")
    );
    if let Some(send) = lane.get("directive_send").filter(|v| v.is_object()) {
        let field = |v: Option<&Value>| match v {
            Some(Value::String(s)) => s.clone(),
            None | Some(Value::Null) => "none".to_owned(),
            Some(other) => other.to_string(),
        };
        let credit = match send.get("credit").filter(|v| v.is_object()) {
            Some(credit) => format!(
                "credit={} locked={}",
                field(credit.get("remaining_dollars")),
                field(credit.get("locked_reason"))
            ),
            None => "credit=unread".to_owned(),
        };
        // Each run of white space is one space, as jq's `gsub("\\s+"; " ")`.
        let mut collapsed = String::new();
        for c in field(send.get("text")).chars() {
            if !c.is_whitespace() {
                collapsed.push(c);
            } else if !collapsed.ends_with(' ') {
                collapsed.push(' ');
            }
        }
        let cli: String = collapsed.chars().take(300).collect();
        text.push_str(&format!(
            " send={} {credit} cli={cli}",
            field(send.get("result"))
        ));
    }
    Some(json!({"at": at, "kind": "close", "item": item, "text": text}))
}

/// A cloud record's field as its close row names it, `none` where the
/// record names none.
fn cloud_word<'a>(lane: &'a Document, key: &str) -> &'a str {
    lane.get(key).and_then(Value::as_str).unwrap_or("none")
}

/// Whether a `close` row for `item` already names the cloud record's
/// session and account, read from the first `session=S account=A` of its
/// text as the close rows every launcher and close wrote spell it.
fn cloud_close_logged(doc: &Document, item: &str, lane: &Document) -> bool {
    let (session, account) = (cloud_word(lane, "session_id"), cloud_word(lane, "account"));
    doc.get("fleet_log")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("kind").and_then(Value::as_str) == Some("close"))
        .filter(|row| row.get("item").and_then(Value::as_str) == Some(item))
        .filter_map(|row| row.get("text").and_then(Value::as_str))
        .any(|text| {
            let Some((_, rest)) = text.split_once("session=") else {
                return false;
            };
            let mut words = rest.split(' ');
            words.next() == Some(session)
                && words.next().and_then(|w| w.strip_prefix("account=")) == Some(account)
        })
}

/// The lane's sandbox no longer stands as kept: a confirmed park, launch or
/// close moved it, and no park is owed on it.
fn sandbox_ended(lane: &mut Document) {
    record::delete(lane, state::SANDBOX);
    record::delete(lane, state::PARK_OWED);
}

/// Recovery close reasons retire an attempt without judging its outcome.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RecoveryReason {
    ModelSwitch,
    UsageLimit,
    AuthWall,
    ProviderStop,
    RestartRecovery,
}

impl RecoveryReason {
    pub(crate) fn read(reason: &str) -> Option<Self> {
        use serde::de::value::{Error, StrDeserializer};
        Self::deserialize(StrDeserializer::<Error>::new(reason)).ok()
    }

    pub(crate) fn ground(self) -> Value {
        match self {
            Self::ModelSwitch => {
                json!({"reason": self, "source": "model-recovery", "interrupt": true})
            }
            Self::UsageLimit | Self::AuthWall => json!({"reason": self, "source": "wall-route"}),
            Self::ProviderStop => json!({"reason": self, "source": "provider-route"}),
            Self::RestartRecovery => json!({"reason": self, "source": "overseer"}),
        }
    }
}

/// The close arms of `record-outcome` on the lane at `index`, judged
/// current by the caller. `confirmed` on an exited or terminal ground reads
/// the lane done and drops the PR identities and the reservation a close
/// ends, and records the reason the close kept the lane's worktree as
/// `kept` where its set says it did; on a `no-landing`
/// ground it reads the lane stopped and keeps everything else, the attempt
/// retired with the item's work and history intact, and records an
/// attempt below `standard` retired for its outcome as `class_missed`. Only
/// a `restart-recovery` close leaves [`state::RESTART_CLOSED`] on the lane;
/// a close on any other ground takes it off. A wall hold survives only a
/// confirmed or still-pending wall close.
pub(super) fn record_close_outcome(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    r: &RecordOutcome,
    at: &str,
    index: usize,
    recorded: &mut TargetMoved,
) -> Result<()> {
    let members = LaneMembers::of(path, intent)?;
    if r.outcome == Outcome::Confirmed && members.checklist_pending == Some(true) {
        return Err(agent_runtime::Error::refused(
            "close-checklist-pending",
            &[("item", &intent.target)],
        )
        .into());
    }
    if r.outcome == Outcome::Confirmed {
        let lane = lane_at(path, doc, index)?;
        members
            .delivery_key(lane.repo.as_deref())
            .map_err(|key| agent_runtime::Error::refused(key, &[("item", &intent.target)]))?;
        if let Some(cleaned) = r
            .observation
            .as_ref()
            .and_then(|o| o[state::CLEANED_SEAT_VIEWS].as_array())
        {
            for row in record::array_mut(path, doc, "intents")? {
                if row["op"] == EffectOp::LaunchSession.word()
                    && row["target"] == intent.target
                    && cleaned.contains(&row["id"])
                    && let Some(row) = row.as_object_mut()
                {
                    record::set(row, state::SEAT_VIEW_CLEANED, true);
                }
            }
        }
    }
    if members
        .close
        .as_ref()
        .and_then(CloseGround::done_sandbox)
        .is_some()
    {
        if r.outcome == Outcome::Confirmed {
            sandbox_ended(lane_doc_mut(path, doc, index)?);
            recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
        }
        return Ok(());
    }
    if r.outcome == Outcome::Unconfirmed
        && intent.owner.is_some()
        && CloseKind::of(members.close.as_ref()) == CloseKind::Full
        && lane_at(path, doc, index)?.provider_hosted()
    {
        let preserve_held =
            crate::effects::preservation_held(&intent.target, r.observation.as_ref())?;
        let reconciled = r
            .observation
            .as_ref()
            .is_some_and(|o| o["reconcile"] == "close");
        // A reconcile that read the released intent has no owner to compare
        // in the journal. A new claim owns both the retired refusal and the
        // dispatch receipt now standing in its place.
        if reconciled
            && r.while_owner.is_none()
            && (preserve_held
                || crate::effects::provider_close_pending(intent.observation.as_ref())?)
        {
            return Err(agent_runtime::Error::IntentOpen {
                intent: intent.id.clone(),
                op: intent.op.word(),
                target: intent.target.clone(),
            }
            .into());
        }
        if preserve_held
            && r.while_owner.is_some()
            && !reconciled
            && r.members.get(crate::effects::FRESH_PRESERVE_REFUSAL) == Some(&Value::Bool(true))
            && LaneObligationRecord::of(path, intent)?.is_none_or(|owed| owed.mail_power.is_none())
        {
            let (index, _) = journal::find_intent(path, doc, &intent.id)?;
            let rows = record::array_mut(path, doc, "intents")?;
            record::delete(record::element_mut(path, rows, index, "intents")?, "owner");
            intent.owner = None;
        }
    }
    // The stop effect reports timeout_pid. Reconciliation replaces the
    // observation, so keep the timeout on the intent that owns this slot.
    if intent.extra.get(WALL_STOP_TIMED_OUT).is_none()
        && [r.observation.as_ref(), intent.observation.as_ref()]
            .into_iter()
            .flatten()
            .any(|o| o.get("timeout_pid").and_then(Value::as_u64).is_some())
        && matches!(
            record::field(path, lane_doc_mut(path, doc, index)?, WALL_TRANSFER)?,
            Some(WallTransfer::Closing(id)) if id == intent.id
        )
    {
        let (index, _) = journal::find_intent(path, doc, &intent.id)?;
        let rows = record::array_mut(path, doc, "intents")?;
        record::set(
            record::element_mut(path, rows, index, "intents")?,
            WALL_STOP_TIMED_OUT,
            true,
        );
        record::set(&mut intent.extra, WALL_STOP_TIMED_OUT, true);
    }
    match r.outcome {
        Outcome::Confirmed => {
            let mut row = json!({
                "at": at,
                "kind": "close",
                "item": intent.target,
            });
            let standing = lanes(path, doc)?.swap_remove(index);
            let hosted = standing.provider_hosted();
            let lane = lane_doc_mut(path, doc, index)?;
            if !matches!(record::field(path, lane, WALL_TRANSFER)?, Some(WallTransfer::Closing(id)) if id == intent.id)
            {
                end_wall_transfer(lane);
            }
            match &members.close {
                Some(CloseGround::NoLanding {
                    reason,
                    source,
                    park,
                    ..
                }) => {
                    record::set(lane, "status", LaneStatus::Stopped.word());
                    if RecoveryReason::read(reason) == Some(RecoveryReason::RestartRecovery) {
                        record::set(lane, state::RESTART_CLOSED, intent.id.as_str());
                    } else {
                        record::delete(lane, state::RESTART_CLOSED);
                    }
                    // Keep the provider's disk associated with this record so
                    // the next park, launch or close can settle it.
                    if hosted {
                        record::set(lane, state::SANDBOX, state::STANDING);
                    }
                    if let Some(wait) = park {
                        record::set(lane, state::PARK_OWED, serde_json::to_value(wait)?);
                    }
                    // Recovery and parking give no evidence about the attempt's outcome.
                    if let Some(class) = standing.class.filter(|class| class.below_standard())
                        && park.is_none()
                        && RecoveryReason::read(reason).is_none()
                    {
                        let miss = state::ClassMiss {
                            class,
                            cause: reason.clone(),
                            at: at.to_owned(),
                        };
                        record::set(lane, "class_missed", serde_json::to_value(miss)?);
                    }
                    row["text"] =
                        json!(format!("attempt retired, no landing; intent {}", intent.id));
                    row["disposition"] = json!("no-landing");
                    row["reason"] = json!(reason);
                    row["source"] = json!(source);
                }
                Some(CloseGround::DoneCleanup { .. }) => unreachable!("handled above"),
                Some(
                    CloseGround::Exited | CloseGround::Terminal { .. } | CloseGround::Ended { .. },
                )
                | None => {
                    record::set(lane, "status", LaneStatus::Done.word());
                    sandbox_ended(lane);
                    record::delete(lane, state::RESTART_CLOSED);
                    record::delete(lane, "pending_pr");
                    record::delete(lane, "parked");
                    record::delete(lane, "reservation");
                    // This close is the one writer of both: an earlier
                    // close's reason, which a relaunch keeps, never outlives
                    // a release.
                    record::delete(lane, "kept");
                    record::delete(lane, "kept_mail");
                    let owed = LaneObligationRecord::of(path, intent)?;
                    if let Some(reason) =
                        owed.as_ref().and_then(LaneObligationRecord::worktree_kept)
                    {
                        record::set(lane, "kept", reason);
                    }
                    if let Some(mail) = owed
                        .as_ref()
                        .and_then(LaneObligationRecord::worktree_mail_kept)
                    {
                        record::set(lane, "kept_mail", mail);
                    }
                    row["text"] = json!(format!("lane closed; intent {}", intent.id));
                    if let Some(gap) = &members.box_gap {
                        row["box_gap"] = serde_json::to_value(gap)?;
                    }
                    match &members.close {
                        Some(CloseGround::Terminal { verdict, source }) => {
                            row["verdict"] = serde_json::to_value(verdict)?;
                            row["source"] = json!(source);
                        }
                        Some(CloseGround::Ended { source }) => {
                            row["disposition"] = json!("ended");
                            row["source"] = json!(source);
                        }
                        Some(
                            CloseGround::Exited
                            | CloseGround::NoLanding { .. }
                            | CloseGround::DoneCleanup { .. },
                        )
                        | None => {}
                    }
                }
            }
            let cloud = cloud_close_row(lane, &intent.target, at);
            let mut cycle_rows = members
                .cycle
                .as_ref()
                .map_or_else(Vec::new, |row| row.rows(&intent.target, at));
            let completion = members.close_completion.or(match members.close.as_ref() {
                Some(CloseGround::Terminal { verdict, .. }) => Some(*verdict),
                Some(
                    CloseGround::Exited
                    | CloseGround::Ended { .. }
                    | CloseGround::NoLanding { .. }
                    | CloseGround::DoneCleanup { .. },
                )
                | None => None,
            });
            if let Some(verdict) = completion {
                row["verdict"] = serde_json::to_value(verdict)?;
            }
            if let Some(delivery) = members.held_delivery.as_ref().and_then(|held| {
                held.confirmed(!matches!(completion, Some(TerminalVerdict::Canceled)))
            }) {
                if let Some(primary) = cycle_rows.first_mut() {
                    primary["delivery"] = serde_json::to_value(delivery)?;
                } else {
                    cycle_rows.push(json!({
                        "at": at, "kind": "cycle", "item": intent.target,
                        "text": format!("delivery confirmed by intent {}", intent.id),
                        "delivery": delivery,
                    }));
                }
            }
            if let Some(cycle_row) = &members.cycle {
                let mut cycle = cycle_row.cycle.clone();
                if let Some(held) = &members.held_delivery {
                    cycle["delivery_phase"] = serde_json::to_value(held.proof.phase)?;
                }
                record::set(lane, "cycle", cycle);
            }
            let disposed = members.disposed.as_ref().map(|d| {
                json!({
                    "at": at, "kind": "landing-disposed", "item": intent.target,
                    "by": d.authority.by, "id": d.authority.id, "reason": d.reason, "of": d.of,
                })
            });
            let log = record::array_mut(path, doc, "fleet_log")?;
            log.push(row);
            log.extend(cloud);
            log.extend(cycle_rows);
            log.extend(disposed);
            recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
        }
        Outcome::Failed => {
            let lane = lane_doc_mut(path, doc, index)?;
            if matches!(record::field(path, lane, WALL_TRANSFER)?, Some(WallTransfer::Closing(id)) if id == intent.id)
            {
                end_wall_transfer(lane);
                recorded.lane = Some(Box::new(lane_at(path, doc, index)?));
            }
        }
        Outcome::Unconfirmed | Outcome::NotStarted => {}
    }
    Ok(())
}

/// The record of a lane a harness's own launcher runs, surface 2 or 3: no
/// tmux pane, so no lane operation reads or writes it. `create` adds the
/// whole record after the item's first launch; `merge` replaces the fields
/// the file names on the standing record. A tmux lane is the lane
/// operations' own, and either step refuses `surface-lane` on one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecordSurfaceLane {
    Create { lane: Value },
    Merge { item: String, file: PathBuf },
}

fn surface_refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// A record's surface is tmux where it names none: the launch writes `tmux`
/// as the one surface its lanes have.
fn tmux_refused(item: &str, record: &Value) -> Result<()> {
    let surface = record
        .get("surface")
        .and_then(Value::as_str)
        .unwrap_or("tmux");
    if surface == "tmux" {
        return Err(surface_refused(
            "surface-lane",
            &[("item", item), ("surface", surface)],
        ));
    }
    Ok(())
}

fn obligation_held(item: &str, stated: &Value) -> Result<()> {
    if stated.is_null() {
        return Ok(());
    }
    serde_json::from_value::<Obligation>(stated.clone())
        .map(drop)
        .map_err(|e| {
            surface_refused(
                "obligation-invalid",
                &[("lane", item), ("cause", &e.to_string())],
            )
        })
}

fn lane_index(doc: &Document, item: &str) -> Option<usize> {
    doc.get("lanes")
        .and_then(Value::as_array)
        .and_then(|lanes| {
            lanes
                .iter()
                .position(|l| l.get("item").and_then(Value::as_str) == Some(item))
        })
}

fn surface_launch_at(value: &Value) -> Option<u64> {
    let stamp = value.get("launched_at")?.as_str()?;
    clock::epoch_secs(stamp).filter(|&at| clock::iso_utc(at) == stamp)
}

fn record_surface_priority(
    path: &Path,
    fleet: Option<&FleetState>,
    lane: &Lane,
    row: &mut Document,
    at: Option<u64>,
) {
    record::delete(row, LAUNCH_PRIORITY);
    record::delete(row, LAUNCH_PRIORITY_AT);
    if lane.status != LaneStatus::Running {
        return;
    }
    let host = lane
        .host
        .as_deref()
        .filter(|host| !host.is_empty() && *host != "local");
    if let Some(priority) = launch_priority(
        path,
        fleet,
        (&lane.item, lane.repo.as_deref(), host),
        at.unwrap_or(u64::MAX),
        None,
    ) {
        record::set(row, LAUNCH_PRIORITY, priority);
        if let Some(at) = at {
            record::set(row, LAUNCH_PRIORITY_AT, at);
        }
    }
}

pub(crate) fn record_surface_lane(
    path: &Path,
    doc: &mut Document,
    r: &RecordSurfaceLane,
) -> Result<Value> {
    match r {
        RecordSurfaceLane::Create { lane } => {
            let read: Lane = serde_json::from_value(lane.clone())
                .map_err(|e| surface_refused("lane-invalid", &[("cause", &e.to_string())]))?;
            tmux_refused(&read.item, lane)?;
            obligation_held(&read.item, lane.get("obligation").unwrap_or(&Value::Null))?;
            if lane_index(doc, &read.item).is_some() {
                return Err(surface_refused("lane-standing", &[("item", &read.item)]));
            }
            let at = surface_launch_at(lane);
            let mut lane = lane.clone();
            if let Some(row) = lane.as_object_mut() {
                let fleet =
                    at.and_then(|_| FleetState::view_matching(path, doc, Intent::open).ok());
                record_surface_priority(path, fleet.as_ref(), &read, row, at);
            }
            let rows = record::array_mut(path, doc, "lanes")?;
            rows.push(lane.clone());
            let pointer = format!("/lanes/{}", rows.len() - 1);
            Ok(json!({"step": "create", "pointer": pointer, "value": lane}))
        }
        RecordSurfaceLane::Merge { item, file } => {
            let index =
                lane_index(doc, item).ok_or_else(|| Error::LaneMissing { item: item.clone() })?;
            let old = Value::Object(lane_doc_mut(path, doc, index)?.clone());
            tmux_refused(item, &old)?;
            let mut update = super::store::one_value(file)?;
            let renewed = surface_launch_at(&update)
                .filter(|&at| surface_launch_at(&old).is_none_or(|prior| at > prior));
            if let Some(fields) = update.as_object_mut() {
                record::delete(fields, LAUNCH_PRIORITY);
                record::delete(fields, LAUNCH_PRIORITY_AT);
            }
            let fleet =
                renewed.and_then(|_| FleetState::view_matching(path, doc, Intent::open).ok());
            let mut merged = merge_lane(path, doc, item, update)?;
            tmux_refused(item, &merged["value"])?;
            if let Some(at) = renewed
                && let Ok(read) = serde_json::from_value::<Lane>(merged["value"].clone())
                && read.status == LaneStatus::Running
            {
                let row = lane_doc_mut(path, doc, index)?;
                record_surface_priority(path, fleet.as_ref(), &read, row, Some(at));
                merged["value"] = Value::Object(row.clone());
            }
            merged["step"] = json!("merge");
            Ok(merged)
        }
    }
}

/// Whether a stated lineage may be written over the record's `known`: where
/// the record binds none or binds the same. Every difference contradicts
/// the binding, a stated parent over a null pair included.
fn obligation_binds(known: Option<&Value>, stated: &Value) -> bool {
    known.is_none_or(|known| known.is_null() || known == stated)
}

/// A lane record's merge: the lane is found by its `item` inside the
/// transition, every field the mapping names replaces the lane's, and the
/// item's lineage is bound once, as the launch binds it: an absent or null
/// `obligation` keeps the lane's, one differing from a known binding refuses
/// `obligation-conflict`, and an unknown binding takes the one stated, held
/// to the launch request's shape.
pub(crate) fn merge_lane(
    path: &Path,
    doc: &mut Document,
    lane: &str,
    value: Value,
) -> Result<Value> {
    let Value::Object(mapping) = value else {
        return Err(surface_refused("merge-value", &[("lane", lane)]));
    };
    if let Some(item) = mapping.get("item")
        && item.as_str() != Some(lane)
    {
        let named = item
            .as_str()
            .map_or_else(|| item.to_string(), str::to_owned);
        return Err(surface_refused(
            "merge-item",
            &[("lane", lane), ("item", &named)],
        ));
    }
    let index = lane_index(doc, lane).ok_or_else(|| Error::LaneMissing {
        item: lane.to_owned(),
    })?;
    let record = lane_doc_mut(path, doc, index)?;
    for (key, stated) in mapping {
        if key == "obligation" {
            if stated.is_null() {
                continue;
            }
            obligation_held(lane, &stated)?;
            if !obligation_binds(record.get("obligation"), &stated) {
                return Err(surface_refused("obligation-conflict", &[("item", lane)]));
            }
        }
        record.insert(key, stated);
    }
    Ok(json!({"pointer": format!("/lanes/{index}"), "value": record.clone()}))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the rows hold owned children and read them directly, and wait on real time for them"
)]
#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::{Child, Command};

    use agent_runtime::process::{self, Identity};
    use agent_runtime::protocol::Outcome;
    use agent_runtime::reading::Reading;
    use serde_json::{Value, json};

    use super::super::testing::*;
    use super::*;
    use crate::error::Error;
    use crate::ops::{Effect, Report, Request, apply_on};
    use crate::state::{LaneStatus, fixtures};
    use agent_runtime::intent::{EffectOp, Phase};
    use agent_runtime::settings::Judged;

    /// The shared fleet fixture with its lane's touched set recorded, as
    /// every admitted record carries one, so a relaunch of it is judged on
    /// that set and never on its item.
    fn fleet_fixture() -> String {
        let text = fixtures::FLEET.replacen("\"touched\": null", "\"touched\": []", 1);
        assert_ne!(
            text,
            fixtures::FLEET,
            "the fixture's lane records a touched field"
        );
        text
    }

    #[test]
    fn a_named_launch_reports_the_bound_and_judged_usage() {
        use agent_runtime::accounts::{cache, usage};
        use agent_runtime::settings::{ACCOUNT_BURN_PCT_KEY, ACCOUNT_MAX_PCT_KEY, Roots};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let account = root.join("claude");
        fs::create_dir(&account).unwrap();
        let dir = account.to_str().unwrap();
        fs::write(
            usage::credential_path(Harness::Claude, dir),
            r#"{"claudeAiOauth":{"accessToken":"fixture-access"}}"#,
        )
        .unwrap();
        let resets_at = clock::iso_utc(NOW_SECS + 604_800);
        let usage_dir = root.join("usage");
        fs::create_dir(&usage_dir).unwrap();
        cache::write_figure(
            &cache::record_path(&usage_dir, "claude", dir),
            "claude",
            dir,
            json!({"seven_day": {"utilization": 94, "resets_at": resets_at}}),
            NOW_SECS,
        );
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[
                ("HOME".into(), root.as_os_str().to_owned()),
                (
                    "AGENT_RUNTIME_ACCOUNT_STATE_DIR".into(),
                    root.as_os_str().to_owned(),
                ),
                (
                    "AGENT_RUNTIME_CLAUDE_USAGE_URL".into(),
                    "invalid://fixture".into(),
                ),
                (ACCOUNT_MAX_PCT_KEY.into(), "95".into()),
                // One hour of the launch's charge spends 84 × 5 / 168 = 2.5 points.
                (ACCOUNT_BURN_PCT_KEY.into(), "84".into()),
            ],
            &crate::settings::Flags {
                state_dir: None,
                private_env: false,
            },
        )
        .unwrap();
        let path = fleet_file(&root);
        let host = Host {
            accounts: Some(&settings),
            ..host()
        };
        let Request::LaunchLane(mut request) = launch_full("KEN-4468") else {
            panic!("launch fixture");
        };
        request.account = Some(dir.to_owned());
        request.judge_account = true;
        let refusal =
            apply_on(&path, &Request::LaunchLane(request), &env(), LOCK, &host).unwrap_err();

        assert_eq!(refusal.key(), "account-walled");
        let fields: BTreeMap<_, _> = refusal.fields().into_iter().collect();
        assert_eq!(fields["pct"], "94");
        assert_eq!(fields["bucket"], "weekly");
        assert_eq!(fields["projected-headroom"], "3.5");
        assert_eq!(fields["resets-at"], resets_at);
        assert_eq!(fields["max-pct"], "95");
        assert_eq!(fields["judged-pct"], "96.5");
        let message = refusal.to_string();
        assert!(
            message.contains(
                "walled at 94% on its weekly window, judged at 96.5% against a 95% bound"
            ),
            "{message}"
        );
    }

    #[test]
    fn launch_lane_writes_the_released_record_and_the_intent_then_reconciles() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let applied = apply_on(&path, &launch_full("KEN-4468"), &env(), LOCK, &host()).unwrap();
        let Report::LaunchLane(l) = &applied.report else {
            panic!()
        };
        assert_eq!(l.lane.status, LaneStatus::Preparing);
        assert_eq!(l.lane.launched_at.as_deref(), Some("2026-01-29T15:20:00Z"));
        assert_eq!(l.lane.running_at, None);
        assert_eq!(
            l.lane.harness.as_deref(),
            Some("claude"),
            "a first launch records it"
        );
        assert_eq!(l.lane.account.as_deref(), Some("/a/a1"));
        assert_eq!(l.admission.cap, 4);
        assert_eq!(
            l.admission.occupancy, 0,
            "the fixture's done lane charges nothing"
        );
        let Effect::Persisted { intent } = &l.effect else {
            panic!("{:?}", l.effect)
        };
        // The id is the op, the target and the call's own stamp.
        assert_eq!(
            intent.id,
            "launch-session:KEN-4468:1769700000123456789-4242"
        );
        assert_eq!(intent.outcome, Outcome::NotStarted);
        assert_eq!(
            LaneMembers::of(&path, intent)
                .unwrap()
                .lane_since
                .as_deref(),
            Some("2026-01-29T15:20:00Z")
        );
        assert_eq!(
            LaneMembers::of(&path, intent).unwrap().selection,
            Some(Selection {
                harness: "claude".into(),
                account: Some("/a/a1".into()),
                model: Some("claude-opus-5-5".into()),
                effort: Some("high".into()),
                permission: None,
                class: ModelClass::Standard,
                class_reason: "general implementation work".into(),
                relaunch: false,
            })
        );
        // The appended record carries the lane record's keys in their order.
        let record = lane_doc(&path, "KEN-4468");
        assert_eq!(
            keys(&record),
            [
                "item",
                "tracker",
                "repo",
                "harness",
                "window",
                "account",
                "host",
                "kind",
                "mail_root",
                "surface",
                "model",
                "effort",
                "class",
                "class_reason",
                "permission",
                "session_id",
                "session_since",
                "phase_since",
                "launched_at",
                "running_at",
                "status",
                "over_cap",
                "allow_all",
                "tier",
                "tier_inputs",
                "launch",
                "touched",
                "in_scope",
                state::LAUNCH_ATTEMPT
            ]
        );
        assert_eq!(record["kind"], Value::from("local"));
        assert_eq!(record["surface"], Value::from("tmux"));
        assert_eq!(record["repo"], Value::Null);
        // The admission's sets, judged on an item naming no Location: empty.
        assert_eq!(record["touched"], json!([]));
        assert_eq!(record["in_scope"], json!([]));
        let body = fleet(&path);
        assert_eq!(body.lanes.len(), 2);
        assert_eq!(body.intents.len(), 1);
        // The repeat finds the open intent and creates nothing; its own
        // preparing row is the one charge it reports.
        let again = run(&path, &launch_full("KEN-4468")).unwrap();
        let Report::LaunchLane(l) = &again.report else {
            panic!()
        };
        assert!(matches!(&l.effect, Effect::Reconciled { intent: i } if i.id == intent.id));
        assert_eq!(
            l.admission.occupancy, 0,
            "the lane's own row is the one replaced"
        );
        let body = fleet(&path);
        assert_eq!(body.intents.len(), 1);
        assert_eq!(body.lanes.len(), 2);
    }

    /// A parked lane relaunches;
    /// only `preparing` and `running` refuse.
    #[test]
    fn launch_lane_refuses_only_a_preparing_or_running_lane() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let rows = [
            (LaneStatus::Preparing, Some("lane-live")),
            (LaneStatus::Running, Some("lane-live")),
            (LaneStatus::Parked, None),
            (LaneStatus::Stopped, None),
            (LaneStatus::Done, None),
        ];
        for (status, refusal) in rows {
            let mut before: Value = serde_json::from_str(&fleet_fixture()).unwrap();
            before["lanes"][0]["status"] = json!(status.word());
            before["lanes"][0]["phase_since"] = json!("2026-01-29T15:00:00Z");
            before["lanes"][0]["cycle"] = json!({
                "repo": "owner/repo", "pr": 7, "stamps": {"merged": "2026-01-29T15:20:00Z"},
            });
            fs::write(&path, before.to_string()).unwrap();
            let result = run_registered_launch(&path, launch("KEN-4437"), &settings);
            match refusal {
                Some(key) => {
                    let err = result.unwrap_err();
                    assert_eq!(err.key(), key, "{}", status.word());
                    assert!(matches!(err, Error::LaneLive { status: s, .. } if s == status));
                    assert!(fleet(&path).intents.is_empty(), "{}", status.word());
                }
                None => {
                    result.unwrap();
                    let body = fleet(&path);
                    assert_eq!(body.lanes.len(), 1, "{}", status.word());
                    assert_eq!(body.lanes[0].status, LaneStatus::Preparing);
                    let expected = if status == LaneStatus::Done {
                        "2026-01-29T15:20:00Z"
                    } else {
                        "2026-01-29T15:00:00Z"
                    };
                    assert_eq!(body.lanes[0].extra[state::PHASE_SINCE], expected);
                    let lane = &body.lanes[0];
                    let phase = super::super::cycle::phase_window(lane, &body.fleet_log);
                    assert_eq!(lane.extra["cycle"]["pr"], 7);
                    assert_eq!(
                        super::super::cycle::current_cycle(lane, phase).is_none(),
                        status == LaneStatus::Done
                    );
                    assert_eq!(body.intents.len(), 1);
                }
            }
        }
    }

    #[test]
    fn a_retained_launch_without_controller_settings_refuses_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let mut doc: Value = serde_json::from_str(&fleet_fixture()).unwrap();
        doc["lanes"][0]["status"] = json!("stopped");
        doc["lanes"][0]["mail_root"] = json!(settings.roots.project);
        let before = serde_json::to_vec(&doc).unwrap();
        fs::write(&path, &before).unwrap();

        let request = Request::LaunchLane(Box::new(launch_in(&settings, "KEN-4437")));
        let err = run(&path, &request).unwrap_err();
        assert_eq!(err.key(), "overseer-unjudged");
        assert!(
            err.fields().contains(&("cause".into(), "setting".into())),
            "{err}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_legacy_dependency_park_keeps_its_phase_through_wake() {
        use super::super::cycle::{PhaseWindow, current_cycle, phase_window};

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let first = "2026-01-29T15:00:00Z";
        let close = "2026-01-29T15:05:00Z";
        let landing = "2026-01-29T15:07:00Z";
        let previous_session = "2026-01-29T15:10:00Z";
        let seconds = |stamp| clock::epoch_secs(stamp).unwrap();
        let history = json!([
            {"kind": "close", "item": "KEN-4437", "at": close},
            {"kind": "close", "item": "KEN-4437", "at": previous_session, "disposition": "no-landing"},
            {"kind": "close", "item": "KEN-4437", "at": previous_session,
                "text": "cloud lane closed; session=earlier account=none"}
        ]);
        for (session, log, expected, own_cycle) in [
            (first, json!([]), PhaseWindow::Phase(seconds(first)), true),
            (
                previous_session,
                history,
                PhaseWindow::AfterClose(seconds(close)),
                true,
            ),
            (
                previous_session,
                json!([]),
                PhaseWindow::AfterPriorLanding(seconds(landing)),
                false,
            ),
        ] {
            let mut before: Value = serde_json::from_str(&fleet_fixture()).unwrap();
            before["fleet_log"] = log;
            let row = &mut before["lanes"][0];
            row["status"] = json!("parked");
            row["repo"] = json!("owner/repo");
            row["launched_at"] = json!(first);
            row["session_since"] = json!(session);
            row["parked"] = json!({"repo": "owner/repo", "head": "parked-head",
                "until_pr": 8, "until_repo": "owner/repo"});
            row["cycle"] = json!({"repo": "owner/repo", "pr": 7, "stamps": {"merged": landing}});
            fs::write(&path, before.to_string()).unwrap();

            let check = |snapshot: &FleetState| {
                let lane = &snapshot.lanes[0];
                let phase = phase_window(lane, &snapshot.fleet_log);
                assert_eq!(phase, Some(expected));
                assert_eq!(current_cycle(lane, phase).is_some(), own_cycle);
                let wait = crate::watch::github::terminal_wait(lane).unwrap();
                assert_eq!(wait["until_pr"], 8);
                assert_eq!(wait["until_repo"], "owner/repo");
            };
            check(&fleet(&path));
            run_registered_launch(&path, launch("KEN-4437"), &settings).unwrap();
            let after = fleet(&path);
            check(&after);
            assert_eq!(
                after.lanes[0].session_since.as_deref(),
                Some("2026-01-29T15:20:00Z")
            );
        }
    }

    /// A lane launch naming a kind nothing builds or a surface other than a
    /// tmux window is refused before any intent persists.
    #[test]
    fn launch_lane_refuses_an_unbuilt_kind_or_another_surface() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let before = fs::read_to_string(&path).unwrap();
        let rows: [(Option<&str>, Option<&str>); 3] = [
            (Some("codex-cloud"), None),
            (None, Some("gui")),
            (Some("managed-cloud"), Some("gui")),
        ];
        for (kind, surface) in rows {
            let req = Request::LaunchLane(Box::new(LaunchLane {
                kind: kind.map(str::to_owned),
                surface: surface.map(str::to_owned),
                ..launch_fields("KEN-9")
            }));
            let err = run(&path, &req).unwrap_err();
            assert_eq!(err.key(), "host-unsupported", "{kind:?} {surface:?}");
        }
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "no intent persisted on a refused host"
        );
        // `local`/`tmux` named explicitly is admitted; a provider host
        // records `ssh` and the cloud host its own kind.
        let req = Request::LaunchLane(Box::new(LaunchLane {
            kind: Some("local".into()),
            surface: Some("tmux".into()),
            ..launch_fields("KEN-9")
        }));
        assert!(run(&path, &req).is_ok());
        let Report::LaunchLane(hosted) = run(
            &path,
            &Request::LaunchLane(Box::new(LaunchLane {
                host: Some("/opt/provider".into()),
                refresh: true,
                ..launch_fields("KEN-10")
            })),
        )
        .unwrap()
        .report
        else {
            panic!()
        };
        assert_eq!(hosted.lane.host.as_deref(), Some("/opt/provider"));
        assert_eq!(hosted.lane.kind.as_deref(), Some("ssh"));
        assert_eq!(hosted.lane.extra.get("refresh"), Some(&Value::Bool(true)));
        let Report::LaunchLane(cloud) = run(
            &path,
            &Request::LaunchLane(Box::new(LaunchLane {
                host: Some(CLOUD_KIND.into()),
                ..launch_fields("KEN-11")
            })),
        )
        .unwrap()
        .report
        else {
            panic!()
        };
        assert_eq!(cloud.lane.kind.as_deref(), Some(CLOUD_KIND));
        assert_eq!(cloud.lane.host.as_deref(), Some(CLOUD_KIND));
    }

    /// A child this test holds: its pid and start are a live identity the
    /// kernel answers for, and nobody else's while it is held unreaped.
    struct Held(Child);

    impl Held {
        fn sleep() -> Held {
            Held(Command::new("sleep").arg("60").spawn().expect("sleep"))
        }

        fn identity(&self) -> Identity {
            match process::identity(self.0.id()) {
                Reading::Live(id) => id,
                other => panic!("a held child reads live: {other:?}"),
            }
        }

        /// End the child and read it until the kernel answers gone; it is
        /// held unreaped, so its pid is nobody else's.
        fn end(&mut self) {
            self.0.kill().unwrap();
            let id = Identity {
                pid: self.0.id(),
                start: String::new(),
            };
            for _ in 0..200 {
                if process::identity(id.pid) == Reading::Gone {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the ended child never read gone");
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The tier a brief states, by the one reader of its words: the
    /// workflow verb in any of its spellings, case folded, with the first
    /// tier line's inputs; no verb and one whole tier line; no
    /// verb and two lines that differ, or none; and a cloud session's text
    /// read for the line alone.
    #[test]
    fn the_tier_a_brief_states_is_read_from_its_verb_or_its_one_tier_line() {
        let line = "tier=small brief=small cause=estimate 3 over estimate=3 delta=10 paths=2";
        type Row<'a> = (
            &'a str,
            bool,
            Option<&'static str>,
            (Option<u64>, Option<u64>, Option<u64>),
        );
        let rows: [Row; 9] = [
            (
                "/orch start KEN-1 and more",
                false,
                Some("standard"),
                (None, None, None),
            ),
            (
                "/skill:orch small KEN-1",
                false,
                Some("small"),
                (None, None, None),
            ),
            (
                "$orch MICRO KEN-1\n",
                false,
                Some("micro"),
                (None, None, None),
            ),
            (
                "Read SKILL.md and execute the orch start workflow for KEN-1",
                false,
                Some("standard"),
                (None, None, None),
            ),
            ("/orch starter KEN-1", false, None, (None, None, None)),
            (
                &format!("/orch micro KEN-1\nnotes {line} and {line}"),
                false,
                Some("micro"),
                (Some(3), Some(10), Some(2)),
            ),
            (
                &format!("Resume.\n  {line}  \n"),
                false,
                Some("small"),
                (Some(3), Some(10), Some(2)),
            ),
            (
                &format!("{line}\ntier=micro brief=micro cause=x estimate=- delta=- paths=0"),
                false,
                None,
                (None, None, None),
            ),
            (
                &format!("/orch start KEN-1\n{line}"),
                true,
                Some("small"),
                (Some(3), Some(10), Some(2)),
            ),
        ];
        for (brief, cloud, tier, (estimate, delta, paths)) in rows {
            assert_eq!(
                Tier::of(brief, cloud),
                Tier {
                    tier,
                    estimate,
                    delta,
                    paths,
                },
                "{brief:?} cloud={cloud}"
            );
        }
        assert_eq!(
            Tier::of(
                "tier=micro brief=micro cause=x estimate=- delta=4 paths=1",
                false
            ),
            Tier {
                tier: Some("micro"),
                estimate: None,
                delta: Some(4),
                paths: Some(1),
            }
        );
    }

    /// The production host: the kernel's own reader.
    fn kernel(cap: u32) -> Host<'static> {
        Host {
            lane_cap: Some(Judged { read: Ok(cap) }),
            cloud_lane_cap: Some(Judged { read: Ok(cap) }),
            still_runs: &process::still_runs,
            admission: Some(no_reads()),
            accounts: None,
        }
    }

    /// The fleet fixture with its lanes replaced by `lanes`, each a lane
    /// record document, and no intent standing.
    fn fleet_with(path: &Path, lanes: &[Value]) {
        let mut doc = object(path);
        doc.insert("lanes".into(), Value::Array(lanes.to_vec()));
        doc.insert("intents".into(), Value::Array(Vec::new()));
        fs::write(
            path,
            serde_json::to_string_pretty(&Value::Object(doc)).unwrap(),
        )
        .unwrap();
    }

    fn record(item: &str, status: &str, identity: Option<&Identity>) -> Value {
        let launch = match identity {
            Some(id) => json!({"pane": "%7", "server": 41020, "pid": id.pid, "start": id.start}),
            None => Value::Null,
        };
        json!({
            "item": item,
            "harness": "claude",
            "window": format!("fleet:{item}"),
            "mail_root": format!("/w/{item}"),
            "session_since": "2026-01-29T15:00:00Z",
            "launched_at": "2026-01-29T15:00:00Z",
            "status": status,
            "launch": launch,
            "pending_pr": {"pr": 5814, "repo": "o/r", "head": "abc"},
            "cycles": 2,
            "touched": [],
        })
    }

    /// A session the lane's own harness process started is bound only where
    /// the lane still runs the launch the caller judged: a moved launch, a
    /// relaunch's null one, a lane still preparing and an item with no lane
    /// are left as they are; a bind writes the session and nothing else.
    #[test]
    fn rebind_session_binds_only_the_running_launch_it_names() {
        let judged = Identity {
            pid: 6000,
            start: "ticks:6000".into(),
        };
        let lane = |item: &str, status: &str, launch: Option<&Identity>| {
            let mut lane = record(item, status, launch);
            lane["session_id"] = json!("s0");
            lane
        };
        let moved = Identity {
            pid: 6000,
            start: "ticks:7000".into(),
        };
        let cases: [(&str, Value, bool); 5] = [
            (
                "the running launch",
                lane("KEN-1", "running", Some(&judged)),
                true,
            ),
            (
                "a moved launch",
                lane("KEN-1", "running", Some(&moved)),
                false,
            ),
            (
                "a relaunch's null launch",
                lane("KEN-1", "running", None),
                false,
            ),
            (
                "a lane still preparing",
                lane("KEN-1", "preparing", Some(&judged)),
                false,
            ),
            (
                "no lane for the item",
                lane("KEN-2", "running", Some(&judged)),
                false,
            ),
        ];
        for (what, before, bound) in cases {
            let mut doc = Document::new();
            doc.insert("lanes".into(), json!([before.clone()]));
            let report = rebind_session(&mut doc, "KEN-1", "s1", &judged);
            assert_eq!(report, json!({"bound": bound}), "{what}");
            let mut want = before;
            if bound {
                want["session_id"] = json!("s1");
            }
            assert_eq!(doc["lanes"], json!([want]), "{what}");
        }
    }

    /// A first launch's brief requests a cycle; the touched set its brief
    /// names earns a wider one through the tier reader, and the launch is
    /// refused naming both, with no intent recorded; a reader that earns
    /// the requested cycle admits it.
    #[test]
    fn a_launch_requesting_a_cycle_narrower_than_its_touched_set_earns_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        fleet_with(&path, &[]);
        let brief = dir.path().join("brief");
        fs::write(
            &brief,
            "tier=micro brief=micro cause=estimate-within-micro production=1 estimate=1 delta=- paths=1\nChange `src/a.rs` and `skills/x/SKILL.md`.\n",
        )
        .unwrap();
        let request = Request::LaunchLane(Box::new(LaunchLane {
            brief_file: Some(brief),
            ..launch_fields("KEN-T")
        }));
        let wider = admission::AdmissionReads {
            tier: Box::new(|_: &admission::Clis, _: &str, paths: &[String], _: &Path| {
                assert_eq!(paths, ["skills/x/SKILL.md", "src/a.rs"]);
                Ok(super::super::tier::Classified {
                    cycle: super::super::tier::Cycle::Small,
                    cause: "instruction-file path=skills/x/SKILL.md glob=*/SKILL.md".into(),
                    delta: None,
                    notes: Vec::new(),
                })
            }),
            ..no_reads()
        };
        let host = Host {
            admission: Some(wider),
            ..kernel(4)
        };
        let err = apply_on(&path, &request, &env(), LOCK, &host).unwrap_err();
        assert_eq!(
            (err.key(), err.fields()),
            (
                "tier-narrower",
                vec![
                    ("item".to_owned(), "KEN-T".to_owned()),
                    ("requested".to_owned(), "micro".to_owned()),
                    ("judged".to_owned(), "small".to_owned()),
                    ("cause".to_owned(), "instruction-file".to_owned()),
                ]
            )
        );
        assert!(fleet(&path).intents.is_empty());
        assert!(fleet(&path).lanes.is_empty());
        apply_on(&path, &request, &env(), LOCK, &kernel(4)).unwrap();
        assert_eq!(lane(&path, "KEN-T").extra["tier"], Value::from("micro"));
    }

    /// The production tier reader over an install with no change-scope
    /// beside the configured path reader: the requested cycle cannot be
    /// judged, so the launch is refused naming the arm's cause, and neither
    /// a lane nor an intent is recorded.
    #[test]
    fn a_launch_whose_cycle_cannot_be_judged_is_refused_before_any_intent() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        fleet_with(&path, &[]);
        let brief = dir.path().join("brief");
        fs::write(
            &brief,
            "tier=micro brief=micro cause=estimate-within-micro production=1 estimate=1 delta=- paths=1\nChange `src/a.rs`.\n",
        )
        .unwrap();
        let request = Request::LaunchLane(Box::new(LaunchLane {
            brief_file: Some(brief),
            ..launch_fields("KEN-T")
        }));
        let production = admission::AdmissionReads::through(admission::Clis {
            scope_paths: dir.path().join("absent/harness-only"),
            ..no_clis()
        });
        let host = Host {
            admission: Some(admission::AdmissionReads {
                clis: production.clis,
                tier: production.tier,
                ..no_reads()
            }),
            ..kernel(4)
        };
        let err = apply_on(&path, &request, &env(), LOCK, &host).unwrap_err();
        assert_eq!(
            (err.key(), err.fields()),
            (
                "tier-unjudged",
                vec![
                    ("item".to_owned(), "KEN-T".to_owned()),
                    ("requested".to_owned(), "micro".to_owned()),
                    ("cause".to_owned(), "dependency-absent".to_owned()),
                ]
            )
        );
        assert!(fleet(&path).intents.is_empty());
        assert!(fleet(&path).lanes.is_empty());
    }

    /// Superseding a preparing launch ends its preparation charge before
    /// the close can settle. That gap must still charge the same slot.
    #[test]
    fn a_wall_close_keeps_its_preparing_slot_across_launch_supersession() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        fleet_with(&path, &[]);
        let launch_on = |account: &str, exclude_account: Option<String>| {
            Request::LaunchLane(Box::new(LaunchLane {
                account: Some(account.to_owned()),
                exclude_account,
                effort: Some("high".to_owned()),
                ..launch_in(&settings, "KEN-W")
            }))
        };
        let host = Host {
            accounts: Some(&settings),
            ..kernel(1)
        };
        let nonce = std::cell::Cell::new(10);
        let apply = |request: &Request| {
            let env = Env {
                nonce: nonce.replace(nonce.get() + 1),
                ..env()
            };
            apply_on(&path, request, &env, LOCK, &host)
        };
        let Report::LaunchLane(open) = apply(&launch_on("/old", None)).unwrap().report else {
            panic!("the predecessor must hold a preparing launch");
        };
        assert_eq!(open.lane.status, LaneStatus::Preparing);
        let Effect::Persisted {
            intent: predecessor,
        } = open.effect
        else {
            panic!()
        };
        let close: Request = serde_json::from_value(json!({
            "op": "close-owned-resources",
            "item": "KEN-W",
            "no_landing": {"reason": "usage-limit", "source": "wall-route"},
        }))
        .unwrap();
        let Report::CloseOwnedResources(requested) = apply(&close).unwrap().report else {
            panic!()
        };
        assert!(
            matches!(requested.effect, Effect::Supersedes { intent } if intent.id == predecessor.id)
        );
        let Request::RecordOutcome(mut stopped) = outcome(&predecessor.id, Outcome::Failed) else {
            panic!()
        };
        stopped.observation = Some(json!({"cause": "superseded-by-close"}));
        run(&path, &Request::RecordOutcome(stopped)).unwrap();
        assert_eq!(lane(&path, "KEN-W").status, LaneStatus::Stopped);
        assert_eq!(apply(&launch("KEN-F")).unwrap_err().key(), "cap-reached");

        // The effect's recorded close confirmation precedes the replacement.
        let Report::CloseOwnedResources(requested) = apply(&close).unwrap().report else {
            panic!()
        };
        let Effect::Persisted { intent: close } = requested.effect else {
            panic!()
        };
        run(&path, &outcome(&close.id, Outcome::Confirmed)).unwrap();
        assert_eq!(
            apply(&launch_on("/new", None)).unwrap_err().key(),
            "cap-reached"
        );
        assert!(
            matches!(apply(&launch_on("/new", Some("/old".to_owned()))).unwrap().report,
            Report::LaunchLane(replacement) if replacement.lane.status == LaneStatus::Preparing)
        );
    }

    #[test]
    fn a_renewed_sign_in_replaces_its_closed_wall_slot_at_capacity() {
        for (reason, renewed, can_reuse) in [
            ("auth-wall", true, true),
            ("auth-wall", false, false),
            ("usage-limit", true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let settings = admission::registered_fixture_settings(dir.path());
            let account = dir.path().to_str().unwrap();
            let session = env().now_secs - 60;
            let refresh = if renewed { session + 1 } else { session - 1 };
            fs::write(
                dir.path().join("auth.json"),
                json!({"last_refresh": clock::iso_utc(refresh)}).to_string(),
            )
            .unwrap();
            let mut predecessor = record("KEN-W", "running", None);
            predecessor["harness"] = json!("codex");
            predecessor["account"] = json!(account);
            predecessor["session_since"] = json!(clock::iso_utc(session));
            fleet_with(&path, &[predecessor]);
            let host = Host {
                accounts: Some(&settings),
                ..kernel(1)
            };
            let close: Request = serde_json::from_value(json!({
                "op": "close-owned-resources",
                "item": "KEN-W",
                "no_landing": {"reason": reason, "source": "wall-route"},
            }))
            .unwrap();
            let close_id = intent_id(&apply_on(&path, &close, &env(), LOCK, &host).unwrap());
            run(&path, &outcome(&close_id, Outcome::Confirmed)).unwrap();
            assert_eq!(lane(&path, "KEN-W").status, LaneStatus::Stopped);
            assert_eq!(
                apply_on(&path, &launch("KEN-F"), &env(), LOCK, &host)
                    .unwrap_err()
                    .key(),
                "cap-reached"
            );
            let launch_on = |exclude_account| {
                Request::LaunchLane(Box::new(LaunchLane {
                    harness: "codex".to_owned(),
                    account: Some(account.to_owned()),
                    model: Some("gpt-6.2-sol".to_owned()),
                    effort: Some("medium".to_owned()),
                    exclude_account,
                    ..launch_in(&settings, "KEN-W")
                }))
            };
            assert_eq!(
                apply_on(
                    &path,
                    &launch_on(Some(account.to_owned())),
                    &env(),
                    LOCK,
                    &host
                )
                .unwrap_err()
                .key(),
                "account-spent"
            );
            let result = apply_on(&path, &launch_on(None), &env(), LOCK, &host);
            if can_reuse {
                assert!(matches!(result.unwrap().report, Report::LaunchLane(open)
                    if open.lane.status == LaneStatus::Preparing && open.lane.reservation.is_none()));
            } else {
                assert_eq!(result.unwrap_err().key(), "cap-reached", "{reason}");
            }
        }
    }

    #[test]
    fn a_wall_close_holds_past_reservation_expiry_and_gives_its_replacement_one_lease() {
        let now = env().now_secs;
        let after_expiry = now + WALL_RESERVATION_SECS + 1;
        for inherited in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let settings = admission::registered_fixture_settings(dir.path());
            let identity = Identity {
                pid: 6000,
                start: "ticks:6000".into(),
            };
            let mut predecessor = record("KEN-W", "running", Some(&identity));
            predecessor["account"] = json!("/old");
            if inherited {
                predecessor["reservation"] = json!({
                    "reason": "resume",
                    "until": clock::iso_utc(now + 1),
                });
            }
            fleet_with(&path, &[predecessor]);
            let live = std::cell::Cell::new(true);
            let host = Host {
                accounts: Some(&settings),
                still_runs: &|id| {
                    if live.get() {
                        Reading::Live(id.clone())
                    } else {
                        Reading::Gone
                    }
                },
                ..kernel(1)
            };
            let at = |secs| Env {
                now_secs: secs,
                now_nanos: u128::from(secs) * 1_000_000_000,
                ..env()
            };
            let apply = |request: &Request, secs| apply_on(&path, request, &at(secs), LOCK, &host);
            let close: Request = serde_json::from_value(json!({
                "op": "close-owned-resources",
                "item": "KEN-W",
                "no_landing": {"reason": "usage-limit", "source": "wall-route"},
            }))
            .unwrap();
            let id = intent_id(&apply(&close, now).unwrap());
            let reservation = lane(&path, "KEN-W").reservation.unwrap();
            let Request::RecordOutcome(mut timed_out) = outcome(&id, Outcome::Unconfirmed) else {
                panic!()
            };
            timed_out.observation = Some(json!({"identity": "live", "timeout_pid": identity.pid}));
            apply(&Request::RecordOutcome(timed_out), now).unwrap();
            let Request::RecordOutcome(mut pending) = outcome(&id, Outcome::Unconfirmed) else {
                panic!()
            };
            pending.observation = Some(json!({"reconcile": "close", "stop": "pending"}));
            apply(&Request::RecordOutcome(pending), now + 1).unwrap();

            live.set(false);
            assert_eq!(
                apply(&launch("KEN-F"), after_expiry).unwrap_err().key(),
                "cap-reached",
                "the open close still owns the slot"
            );
            let release = Request::ReleaseLane(ReleaseLane {
                item: "KEN-W".into(),
                session_since: lane(&path, "KEN-W").session_since.unwrap(),
                reason: Some(WALL_RESERVATION.to_owned()),
            });
            let Report::ReleaseLane(released) = apply(&release, after_expiry).unwrap().report
            else {
                panic!()
            };
            assert!(!released.released_now);

            let Request::RecordOutcome(mut confirmed) = outcome(&id, Outcome::Confirmed) else {
                panic!()
            };
            confirmed.observation = Some(json!({"reconcile": "close", "identity": "gone"}));
            apply(&Request::RecordOutcome(confirmed), after_expiry).unwrap();
            let fleet = fleet(&path);
            assert_eq!(fleet.lanes[0].reservation.as_ref(), Some(&reservation));
            let charges_at = |secs| {
                occupancy::occupancy(&fleet.lanes, &fleet.intents, None, secs, &host, 1).occupancy
            };
            let handoff_end = after_expiry + WALL_RESERVATION_SECS;
            assert_eq!(charges_at(handoff_end - 1), 1);
            assert_eq!(charges_at(handoff_end), 0);
            let replacement = Request::LaunchLane(Box::new(LaunchLane {
                account: Some("/new".to_owned()),
                exclude_account: Some("/old".to_owned()),
                effort: Some("high".to_owned()),
                ..launch_in(&settings, "KEN-W")
            }));
            assert!(matches!(
                apply(&replacement, after_expiry).unwrap().report,
                Report::LaunchLane(replacement) if replacement.lane.status == LaneStatus::Preparing
            ));
        }
    }

    /// A deliberate hold and its release: a stopped lane with a
    /// `resume` reservation charges until its term under an injected clock
    /// and not at or after it; `release-lane` bound to the attempt drops it,
    /// the repeat is a no-op, and a release bound to an earlier attempt
    /// refuses and changes nothing; a relaunch drops the hold it replaces;
    /// a reservation whose term is not after the clock is refused.
    #[test]
    fn a_reservation_holds_to_its_term_and_releases_once_for_its_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        fleet_with(&path, &[record("KEN-R", "stopped", None)]);
        let until = "2026-01-29T16:00:00Z";
        let until_secs = clock::epoch_secs(until).unwrap();
        let reserve = Request::ReserveLane(ReserveLane {
            item: "KEN-R".into(),
            reason: "resume".into(),
            until: until.into(),
        });
        let at = |secs: u64| Env {
            now_secs: secs,
            ..env()
        };
        let err = apply_on(&path, &reserve, &at(until_secs), LOCK, &kernel(1)).unwrap_err();
        assert_eq!(err.key(), "reservation-invalid");
        let Report::ReserveLane(r) =
            apply_on(&path, &reserve, &at(until_secs - 600), LOCK, &kernel(1))
                .unwrap()
                .report
        else {
            panic!()
        };
        assert_eq!(
            r.lane.reservation,
            Some(Reservation {
                reason: "resume".into(),
                until: until.into()
            })
        );
        let occupancy_at = |secs: u64| {
            let err = apply_on(&path, &launch("KEN-X"), &at(secs), LOCK, &kernel(1));
            match err {
                Err(Error::CapReached { occupancy, .. }) => occupancy,
                Err(other) => panic!("{other}"),
                Ok(_) => 0,
            }
        };
        assert_eq!(occupancy_at(until_secs - 1), 1, "held before its term");
        assert_eq!(occupancy_at(until_secs), 0, "over at its term");
        // The admitted KEN-X charges from here; judge the release on its own.
        fleet_with(&path, &[record("KEN-R", "stopped", None)]);
        apply_on(&path, &reserve, &at(until_secs - 600), LOCK, &kernel(1)).unwrap();
        let release = |since: &str| {
            Request::ReleaseLane(ReleaseLane {
                item: "KEN-R".into(),
                session_since: since.into(),
                reason: None,
            })
        };
        let err = apply_on(
            &path,
            &release("2026-01-01T00:00:00Z"),
            &at(until_secs - 600),
            LOCK,
            &kernel(1),
        )
        .unwrap_err();
        assert_eq!(err.key(), "attempt-stale");
        assert!(
            lane(&path, "KEN-R").reservation.is_some(),
            "a stale release changes nothing"
        );
        let Report::ReleaseLane(r) = apply_on(
            &path,
            &release("2026-01-29T15:00:00Z"),
            &at(until_secs - 600),
            LOCK,
            &kernel(1),
        )
        .unwrap()
        .report
        else {
            panic!()
        };
        assert!(r.released_now);
        assert_eq!(r.lane.reservation, None);
        assert_eq!(occupancy_at(until_secs - 600), 0);
        fleet_with(&path, &[record("KEN-R", "stopped", None)]);
        let Report::ReleaseLane(r) = apply_on(
            &path,
            &release("2026-01-29T15:00:00Z"),
            &at(until_secs - 600),
            LOCK,
            &kernel(1),
        )
        .unwrap()
        .report
        else {
            panic!()
        };
        assert!(!r.released_now, "the repeat is a no-op");
        // A relaunch takes the slot itself and drops the hold it replaces.
        apply_on(&path, &reserve, &at(until_secs - 600), LOCK, &kernel(1)).unwrap();
        let settings = admission::registered_fixture_settings(dir.path());
        let host = Host {
            accounts: Some(&settings),
            ..kernel(1)
        };
        apply_on(
            &path,
            &Request::LaunchLane(Box::new(launch_in(&settings, "KEN-R"))),
            &at(until_secs - 600),
            LOCK,
            &host,
        )
        .unwrap();
        let after = lane_doc(&path, "KEN-R");
        assert!(!after.contains_key("reservation"));
    }

    /// A stopped lane whose parent is gone but whose detached
    /// wake turn still runs holds its slot by that wake and refuses its own
    /// relaunch `harness-live` naming the wake's pid, so no second harness
    /// starts beside owned execution; an unreadable wake refuses
    /// `harness-unreadable`; with the wake ended the relaunch is admitted,
    /// its own record's launch and reservation left out of the count.
    #[test]
    fn a_relaunch_beside_a_live_wake_is_refused_and_the_wake_charges() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut parent = Held::sleep();
        let parent_id = parent.identity();
        let mut wake = Held::sleep();
        let wake_id = wake.identity();
        parent.end();
        let mut rec = record("KEN-W", "stopped", Some(&parent_id));
        rec["wake"] = json!({"pid": wake_id.pid, "start": wake_id.start});
        rec["reservation"] = json!({"reason": "resume", "until": "2027-01-01T00:00:00Z"});
        fleet_with(&path, &[rec.clone()]);
        let before = fs::read_to_string(&path).unwrap();
        let err = apply_on(&path, &launch("KEN-X"), &env(), LOCK, &kernel(1)).unwrap_err();
        assert_eq!(err.key(), "cap-reached");
        let err = apply_on(&path, &launch("KEN-W"), &env(), LOCK, &kernel(4)).unwrap_err();
        assert_eq!(err.key(), "harness-live");
        assert_eq!(err.fields()[1], ("pid".to_owned(), wake_id.pid.to_string()));
        let unread = |id: &Identity| {
            if *id == wake_id {
                Reading::Unreadable {
                    cause: "stat-unreadable",
                }
            } else {
                process::still_runs(id)
            }
        };
        let unreadable = Host {
            still_runs: &unread,
            ..kernel(4)
        };
        let err = apply_on(&path, &launch("KEN-W"), &env(), LOCK, &unreadable).unwrap_err();
        assert_eq!(err.key(), "harness-unreadable");
        assert_eq!(err.fields()[1], ("pid".to_owned(), wake_id.pid.to_string()));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "refusals write nothing"
        );
        wake.end();
        let settings = admission::registered_fixture_settings(dir.path());
        let host = Host {
            accounts: Some(&settings),
            ..kernel(1)
        };
        let request = Request::LaunchLane(Box::new(launch_in(&settings, "KEN-W")));
        let Report::LaunchLane(l) = apply_on(&path, &request, &env(), LOCK, &host)
            .unwrap()
            .report
        else {
            panic!()
        };
        assert_eq!(
            l.admission.occupancy, 0,
            "the own record's reservation and launch are what the relaunch replaces"
        );
        assert_eq!(l.lane.status, LaneStatus::Preparing);
        assert!(!lane_doc(&path, "KEN-W").contains_key("reservation"));
    }

    /// The account boundary: a relaunch naming
    /// the account its wall spent is refused, compared on the resolved
    /// directory; another account is admitted and the intent records the
    /// spent one.
    #[test]
    fn a_wall_relaunch_refuses_the_spent_account() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let accounts = dir.path().join("accounts");
        fs::create_dir_all(accounts.join("a1")).unwrap();
        fs::create_dir_all(accounts.join("a2")).unwrap();
        std::os::unix::fs::symlink(accounts.join("a1"), accounts.join("link")).unwrap();
        let spent = accounts.join("a1").display().to_string();
        let relaunch = |account: &Path| {
            Request::LaunchLane(Box::new(LaunchLane {
                account: Some(format!("{}/", account.display())),
                model: Some("opus".into()),
                effort: Some("high".into()),
                exclude_account: Some(spent.clone()),
                ..launch_fields("KEN-4437")
            }))
        };
        fs::write(
            &path,
            fleet_fixture().replacen("\"status\": \"done\"", "\"status\": \"stopped\"", 1),
        )
        .unwrap();
        let err =
            run_registered_launch(&path, relaunch(&accounts.join("link")), &settings).unwrap_err();
        assert_eq!(err.key(), "account-spent");
        assert!(fleet(&path).intents.is_empty());
        let Report::LaunchLane(l) =
            run_registered_launch(&path, relaunch(&accounts.join("a2")), &settings)
                .unwrap()
                .report
        else {
            panic!()
        };
        let Effect::Persisted { intent } = &l.effect else {
            panic!()
        };
        assert_eq!(
            LaneMembers::of(&path, intent)
                .unwrap()
                .exclude_account
                .as_deref(),
            Some(spent.as_str())
        );
    }

    /// A relaunch keeps every field
    /// it does not write, `desktop` among them, drops `prepare`, and keeps
    /// the key sequence of what it keeps; its host and kind are its own, a
    /// window here for a request naming no host. The harness, account,
    /// model and effort it was asked for reach the record when the launch
    /// confirms, not at `preparing`. The confirmation
    /// writes all four, null where the
    /// request named none, so a claude session is never recorded on the
    /// earlier codex session's account.
    #[test]
    fn a_relaunch_keeps_unwritten_fields_and_its_confirmation_writes_the_whole_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let text = fleet_fixture()
            .replacen("\"status\": \"done\"", "\"status\": \"stopped\"", 1)
            .replacen("\"kind\": \"local\"", "\"kind\": \"claude-cloud\"", 1)
            .replacen("\"surface\": \"tmux\"", "\"surface\": \"cloud\"", 1)
            .replacen("\"over_cap\": null", "\"over_cap\": \"cloud\"", 1)
            .replacen(
                "\"session_id\": null,\n      \"session_since\"",
                "\"session_id\": \"cloud-7\",\n      \"session_since\"",
                1,
            )
            .replacen(
                "      \"launch\": {",
                "      \"prepare\": {\"since\": \"2026-10-24T18:00:00Z\", \"log\": \"/tmp/p.log\", \"reason\": \"sandbox\", \"pid\": 4100},\n      \"desktop\": true,\n      \"launch\": {",
                1,
            );
        fs::write(&path, &text).unwrap();
        let before = lane_doc(&path, "KEN-4437");
        assert!(before.contains_key("prepare") && before.contains_key("desktop"));
        let id = intent_id(&run_registered_launch(&path, launch("KEN-4437"), &settings).unwrap());
        let after = lane_doc(&path, "KEN-4437");
        let view = lane(&path, "KEN-4437");
        assert_eq!(view.status, LaneStatus::Preparing);
        assert_eq!(view.kind.as_deref(), Some("local"));
        assert_eq!(view.host, None);
        assert_eq!(view.surface.as_deref(), Some("cloud"));
        assert_eq!(view.over_cap.as_deref(), Some("cloud"));
        assert_eq!(view.account.as_deref(), Some("/home/u/.codex-lanes/c2"));
        assert_eq!(view.model.as_deref(), Some("gpt-5.5-codex"));
        assert_eq!(view.effort.as_deref(), Some("high"));
        assert_eq!(view.tracker.as_deref(), Some("linear"));
        assert_eq!(view.session_id.as_deref(), Some("cloud-7"));
        assert_eq!(view.launched_at.as_deref(), Some("2026-10-24T18:02:11Z"));
        assert_eq!(view.session_since.as_deref(), Some("2026-01-29T15:20:00Z"));
        assert_eq!(
            view.harness.as_deref(),
            Some("codex"),
            "the record's until the launch confirms"
        );
        assert_eq!(view.mail_root.as_deref(), settings.roots.project.to_str());
        assert_eq!(view.running_at, None);
        assert_eq!(view.launch, None);
        assert_eq!(view.extra["tier"], Value::from("small"));
        assert!(!after.contains_key("prepare"));
        assert_eq!(after.get("desktop"), Some(&Value::Bool(true)));
        let expected: Vec<String> = keys(&before)
            .into_iter()
            .filter(|k| k != "prepare")
            .chain([state::LAUNCH_ATTEMPT.to_owned()])
            .collect();
        assert_eq!(keys(&after), expected, "kept keys keep their sequence");
        assert!(
            !after.contains_key(state::PHASE_SINCE),
            "legacy phase unread"
        );
        assert_eq!(view.launch_attempt(), Some(id.as_str()));
        // The confirmed launch writes the whole selection: the harness and
        // model it was asked for, and null for the account and effort the
        // request left out. A claude session after a codex one carries no
        // codex account.
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let view = lane(&path, "KEN-4437");
        assert_eq!(view.status, LaneStatus::Running);
        assert_eq!(view.harness.as_deref(), Some("claude"));
        let doc = lane_doc(&path, "KEN-4437");
        for key in ["account", "effort"] {
            assert_eq!(doc.get(key), Some(&Value::Null), "{key} written null");
        }
        assert_eq!(doc.get("model"), Some(&Value::from("claude-fable-5-1")));
        assert_eq!(keys(&doc), expected, "nulled keys keep their place");
        // A request that supplies a field writes it, at `running` too.
        fs::write(&path, &text).unwrap();
        let id =
            intent_id(&run_registered_launch(&path, launch_full("KEN-4437"), &settings).unwrap());
        let view = lane(&path, "KEN-4437");
        assert_eq!(view.account.as_deref(), Some("/home/u/.codex-lanes/c2"));
        assert_eq!(view.model.as_deref(), Some("gpt-5.5-codex"));
        assert_eq!(view.harness.as_deref(), Some("codex"));
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let view = lane(&path, "KEN-4437");
        assert_eq!(view.harness.as_deref(), Some("claude"));
        assert_eq!(view.account.as_deref(), Some("/a/a1"));
        assert_eq!(view.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(view.effort.as_deref(), Some("high"));
        assert_eq!(
            view.kind.as_deref(),
            Some("local"),
            "the launch's own, its request naming no host"
        );
        // A relaunch that fails leaves the record's harness, account and
        // model as they were: no session of the requested ones ran.
        fs::write(&path, &text).unwrap();
        let id =
            intent_id(&run_registered_launch(&path, launch_full("KEN-4437"), &settings).unwrap());
        run(&path, &outcome(&id, Outcome::Failed)).unwrap();
        let view = lane(&path, "KEN-4437");
        assert_eq!(view.status, LaneStatus::Stopped);
        assert_eq!(view.harness.as_deref(), Some("codex"));
        assert_eq!(view.account.as_deref(), Some("/home/u/.codex-lanes/c2"));
        assert_eq!(view.model.as_deref(), Some("gpt-5.5-codex"));
    }

    /// A confirmed local launch writes the home its sessions ran under and
    /// whether it named it, and a named launch's confirmation takes the
    /// mark off: a later resume repeats the mode the last launch ran in.
    #[test]
    fn a_confirmed_launch_records_its_home_and_whether_it_named_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let stopped =
            fleet_fixture().replacen("\"status\": \"done\"", "\"status\": \"stopped\"", 1);
        for (implicit, prior) in [(true, false), (false, true)] {
            let text = if prior {
                stopped.replacen(
                    "      \"launch\": {",
                    "      \"home\": \"/h/.claude\",\n      \"home_implicit\": true,\n      \"launch\": {",
                    1,
                )
            } else {
                stopped.clone()
            };
            fs::write(&path, &text).unwrap();
            let id =
                intent_id(&run_registered_launch(&path, launch("KEN-4437"), &settings).unwrap());
            let Request::RecordOutcome(mut confirmed) = outcome(&id, Outcome::Confirmed) else {
                unreachable!("outcome builds a record-outcome request")
            };
            confirmed.home = Some("/h/.claude".into());
            confirmed.members = LaneOutcome {
                home_implicit: implicit,
                ..LaneOutcome::default()
            }
            .members();
            run(&path, &Request::RecordOutcome(confirmed)).unwrap();
            let view = lane(&path, "KEN-4437");
            assert_eq!(view.home.as_deref(), Some("/h/.claude"));
            assert_eq!(view.home_implicit, implicit, "implicit={implicit}");
        }
    }

    /// A relaunch of a parked lane runs the unpark: the park that names a
    /// pull request moves into `pending_pr` and its span into `pauses`, and
    /// a park on the lane's own ask keeps its pause with nothing pending.
    #[test]
    fn a_relaunch_of_a_parked_lane_unparks_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let text = fleet_fixture()
            .replacen("\"status\": \"done\"", "\"status\": \"parked\"", 1)
            .replacen(
                "      \"launch\": {",
                "      \"parked\": {\"pr\": 5814, \"repo\": \"bmethod/kendex\", \"head\": \"abc123\", \"until_pr\": 5820, \"at\": \"2026-10-24T20:00:00Z\"},\n      \"launch\": {",
                1,
            );
        fs::write(&path, &text).unwrap();
        run_registered_launch(&path, launch("KEN-4437"), &settings).unwrap();
        let after = lane_doc(&path, "KEN-4437");
        assert!(!after.contains_key("parked"));
        assert_eq!(
            after["pending_pr"],
            json!({"pr": 5814, "repo": "bmethod/kendex", "head": "abc123", "until_pr": 5820})
        );
        assert_eq!(
            after["pauses"],
            json!([{"from": "2026-10-24T20:00:00Z", "to": "2026-01-29T15:20:00Z", "cause": "parked"}])
        );
        let asked = text.replacen(
            "\"pr\": 5814, \"repo\": \"bmethod/kendex\", \"head\": \"abc123\", \"until_pr\": 5820,",
            "\"repo\": \"bmethod/kendex\", \"head\": \"abc123\", \"ask\": \"a1\",",
            1,
        );
        fs::write(&path, &asked).unwrap();
        run_registered_launch(&path, launch("KEN-4437"), &settings).unwrap();
        let after = lane_doc(&path, "KEN-4437");
        assert!(!after.contains_key("parked"));
        assert!(!after.contains_key("pending_pr"), "{after:?}");
        assert_eq!(after["pauses"][0]["cause"], Value::from("parked"));
    }

    /// An effect's phase is written onto its open intent before
    /// the effect waits, a later phase replaces it, and a closed intent
    /// takes none.
    #[test]
    fn record_phase_writes_the_open_intent_s_phase_and_refuses_a_closed_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        fs::write(&path, fleet_fixture()).unwrap();
        let id = intend(&path, &transfer(expected()));
        let opened = agent_runtime::intent::OpenedPane {
            host: agent_runtime::intent::TerminalHost::Tmux(agent_runtime::intent::TmuxOpened {
                pane: "%12".into(),
                server: 41020,
                server_start: 1_769_590_000,
                server_process_start: Some("ticks:7".into()),
                socket: "/tmp/tmux-1000/default".into(),
                idle_shell: None,
            }),
            meta: agent_runtime::intent::OpeningMeta {
                since_ms: 1,
                session_rows_at_launch: None,
                brief: Some("/h/handoff.md".into()),
                session_id: Some("0f6e".into()),
                baseline: Vec::new(),
                home: None,
                home_implicit: false,
                hosted_mail_root: None,
                pi_session_dir: None,
            },
            identity: None,
        };
        let session = agent_runtime::intent::BoundSession {
            session_id: "0f6e".into(),
            file: "/h/projects/-w/0f6e.jsonl".into(),
        };
        let phase = |phase: Phase| {
            Request::RecordPhase(RecordPhase {
                intent_id: id.clone(),
                phase,
            })
        };
        let applied = run(
            &path,
            &phase(Phase::WindowOpened {
                opened: opened.clone(),
            }),
        )
        .unwrap();
        let Report::RecordPhase(p) = &applied.report else {
            panic!()
        };
        let window_opened = Some(Phase::WindowOpened {
            opened: opened.clone(),
        });
        assert_eq!(p.intent.phase, window_opened);
        let stored = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        assert_eq!(stored.phase, window_opened);
        let row = object(&path)["intents"][0]["phase"].clone();
        assert_eq!(row["phase"], json!("window-opened"));
        assert_eq!(row["pane"], json!("%12"));
        assert_eq!(row["brief"], json!("/h/handoff.md"));
        run(
            &path,
            &phase(Phase::Delivered {
                opened: opened.clone(),
                turns_before: 2,
                session: session.clone(),
            }),
        )
        .unwrap();
        let stored = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        assert_eq!(
            stored.phase,
            Some(Phase::Delivered {
                opened: opened.clone(),
                turns_before: 2,
                session,
            })
        );
        let row = object(&path)["intents"][0]["phase"].clone();
        assert_eq!(row["session"]["file"], json!("/h/projects/-w/0f6e.jsonl"));
        assert_eq!(row["server_process_start"], json!("ticks:7"));
        run(&path, &outcome(&id, Outcome::Failed)).unwrap();
        let err = run(&path, &phase(Phase::WindowOpened { opened })).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Runtime(agent_runtime::Error::IntentComplete { .. })
            ),
            "{err:?}"
        );
    }

    #[test]
    fn a_merged_close_cannot_persist_on_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let item = "KEN-4468";
        let mut original = record(item, "running", None);
        original["session_since"] = json!("2026-01-29T15:20:00Z");
        original["launch"] = json!({"pid": 100, "start": "ticks:80"});
        fleet_with(&path, &[original.clone()]);
        let observed = lane(&path, item);
        let Request::CloseOwnedResources(mut request) = close(item) else {
            panic!("a close request");
        };
        request.ended = Some(Ended {
            source: "merged".into(),
        });
        request.identity = Some(CloseIdentity {
            close_attempt: Some(state::CloseAttempt::merged(
                &observed,
                None,
                Delivery::Pr {
                    pr: 7,
                    repo: Some("o/r".into()),
                },
                false,
                false,
            )),
            ..CloseIdentity::default()
        });
        let request = Request::CloseOwnedResources(request);

        for (field, change) in [
            ("session_since", json!("2026-01-29T15:21:00Z")),
            ("launch", json!({"pid": 100, "start": "ticks:90"})),
        ] {
            let mut replacement = original.clone();
            replacement[field] = change;
            fleet_with(&path, &[replacement]);
            let before = object(&path);
            assert_eq!(run(&path, &request).unwrap_err().key(), "lane-moved");
            assert_eq!(object(&path), before);
        }
    }

    #[test]
    fn done_sandbox_cleanup_cannot_cross_a_launch() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let item = "KEN-4468";
        let mut row = record(item, "done", None);
        row["host"] = json!("provider");
        row["repo"] = json!("o/r");
        fleet_with(&path, &[row.clone()]);
        let Request::CloseOwnedResources(mut cleanup) = close(item) else {
            panic!("a close request");
        };
        cleanup.identity = Some(CloseIdentity {
            done_sandbox: DoneSandbox::read(&lane(&path, item)),
            ..CloseIdentity::default()
        });
        let cleanup = Request::CloseOwnedResources(cleanup);

        run(&path, &launch(item)).unwrap();
        let launched = object(&path);
        assert_eq!(run(&path, &cleanup).unwrap_err().key(), "lane-moved");
        assert_eq!(object(&path), launched);

        let mut replacement = row.clone();
        replacement["session_since"] = json!("2026-01-29T15:20:00Z");
        fleet_with(&path, &[replacement]);
        let relaunched = object(&path);
        assert_eq!(run(&path, &cleanup).unwrap_err().key(), "lane-moved");
        assert_eq!(object(&path), relaunched);

        fleet_with(&path, &[row]);
        let intent = intend(&path, &cleanup);
        let closing = object(&path);
        assert_eq!(run(&path, &launch(item)).unwrap_err().key(), "intent-open");
        assert_eq!(object(&path), closing);
        assert_eq!(intend(&path, &cleanup), intent, "a retry keeps the cleanup");
    }

    /// A close asked for on a lane whose harness read gone persists its
    /// intent on the `exited` ground and leaves the status; the repeat
    /// reconciles, and a keep over it refuses `close-kind-differs` with
    /// nothing written.
    #[test]
    fn close_owned_resources_persists_the_intent_and_leaves_the_status() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        assert_eq!(
            run(&path, &close("KEN-4437")).unwrap_err().key(),
            "lane-done"
        );
        assert_eq!(
            run(&path, &close("KEN-x")).unwrap_err().key(),
            "lane-missing"
        );
        let id = intend(&path, &launch("KEN-4468"));
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let applied = run(&path, &close("KEN-4468")).unwrap();
        let Report::CloseOwnedResources(c) = &applied.report else {
            panic!()
        };
        assert_eq!(c.lane.status, LaneStatus::Running);
        let Effect::Persisted { intent } = &c.effect else {
            panic!()
        };
        assert_eq!(intent.op, EffectOp::CloseResources);
        assert_eq!(
            LaneMembers::of(&path, intent)
                .unwrap()
                .lane_since
                .as_deref(),
            Some("2026-01-29T15:20:00Z")
        );
        assert_eq!(
            LaneMembers::of(&path, intent).unwrap().selection,
            None,
            "a close carries no selection"
        );
        assert_eq!(
            LaneMembers::of(&path, intent).unwrap().close,
            Some(CloseGround::Exited)
        );
        let again = run(&path, &close("KEN-4468")).unwrap();
        let Report::CloseOwnedResources(c) = &again.report else {
            panic!()
        };
        assert!(matches!(&c.effect, Effect::Reconciled { .. }));
        let body = fleet(&path);
        assert_eq!(body.intents.len(), 2);
        assert_eq!(body.lanes[1].status, LaneStatus::Running);
        let before = fs::read_to_string(&path).unwrap();
        let keep = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
            item: "KEN-4468".into(),
            terminal: None,
            no_landing: Some(NoLanding {
                reason: "keep-sandbox".into(),
                source: "close-lane".into(),
                interrupt: true,
                park: None,
            }),
            ended: None,
            identity: None,
            cycle: None,
            disposed: None,
            box_gap: None,
            box_gap_delivery: None,
            box_check_delivery: None,
        }));
        let err = run(&path, &keep).unwrap_err();
        assert_eq!(err.key(), "close-kind-differs");
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn only_a_preserve_hold_can_give_way_to_a_keep_and_relaunch() {
        let item = "KEN-H";
        let mut row = record(item, "stopped", None);
        row["host"] = json!("provider");
        row["kind"] = json!("ssh");
        let keep: Request = serde_json::from_value(json!({
            "op": "close-owned-resources", "item": item,
            "no_landing": {"reason": "restart-recovery", "source": "overseer"},
        }))
        .unwrap();
        let mut launch = launch_fields(item);
        launch.host = Some("provider".into());
        let launch = Request::LaunchLane(Box::new(launch));

        let legacy = "host-preserve-branch-unsupported item=KEN-H sandbox=stopped";
        for (observation, eligible) in [
            (
                json!({"close_failures": {"provider-close": {"cause": "close-preserve-failed item=KEN-H cause=push-refused fix=repair"}}}),
                true,
            ),
            (
                json!({"close_failures": {"provider-close": {"cause": "close-proof-changed item=KEN-H fix=ownership"}}}),
                false,
            ),
            (
                json!({"close_failures": {"provider-close": {"cause": "close-preserve-failed item=KEN-OTHER fix=repair"}}}),
                false,
            ),
            (
                json!({"close_failures": {"stop": {"cause": "close-preserve-failed item=KEN-H fix=repair"}}}),
                false,
            ),
            (json!({"host_close": "failed", "cause": legacy}), true),
            (
                json!({"host_close": "failed", "cause": legacy, "mail": "unread"}),
                false,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            fleet_with(&path, std::slice::from_ref(&row));
            let full = intend(&path, &close(item));
            let Request::RecordOutcome(mut held) = outcome(&full, Outcome::Unconfirmed) else {
                unreachable!();
            };
            held.observation = Some(observation);
            run(&path, &Request::RecordOutcome(held)).unwrap();
            let before = object(&path);
            assert_eq!(run(&path, &launch).unwrap_err().key(), "intent-open");
            let result = run(&path, &keep);
            if eligible {
                let keep = intent_id(&result.unwrap());
                let fleet = fleet(&path);
                assert_eq!(fleet.intents[0].outcome, Outcome::Failed);
                assert_eq!(fleet.intents[1].id, keep);
                run(&path, &outcome(&keep, Outcome::Confirmed)).unwrap();
                assert_eq!(lane(&path, item).restart_closed(), Some(keep.as_str()));
                run(&path, &launch).unwrap();
            } else {
                assert_eq!(result.unwrap_err().key(), "close-kind-differs");
                assert_eq!(object(&path), before);
            }
        }
    }

    #[test]
    fn only_a_fresh_preserve_reply_releases_a_live_close_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let item = "KEN-H";
        let mut row = record(item, "stopped", None);
        row["host"] = json!("provider");
        row["kind"] = json!("ssh");
        fleet_with(&path, &[row]);
        let watcher = Env::system().unwrap();
        let full = close(item);
        let id = intent_id(&apply_on(&path, &full, &watcher, LOCK, &host()).unwrap());
        let keep: Request = serde_json::from_value(json!({
            "op": "close-owned-resources", "item": item,
            "no_landing": {"reason": "restart-recovery", "source": "overseer"},
        }))
        .unwrap();
        let Request::RecordOutcome(mut reply) = outcome(&id, Outcome::Unconfirmed) else {
            unreachable!();
        };
        let observation = json!({"host_close": "refused", "cause": "close-preserve-failed item=KEN-H fix=repair"});
        let mut retained = observation.clone();
        retained["reconcile"] = json!("close");
        reply.observation = Some(retained.clone());
        reply.while_owner = watcher.owner.clone();
        run(&path, &Request::RecordOutcome(reply.clone())).unwrap();
        assert_eq!(fleet(&path).intents[0].owner, watcher.owner);
        assert_eq!(run(&path, &keep).unwrap_err().key(), "close-kind-differs");

        reply.observation = Some(observation);
        reply.members.insert(
            crate::effects::FRESH_PRESERVE_REFUSAL.to_owned(),
            json!(true),
        );
        run(&path, &Request::RecordOutcome(reply.clone())).unwrap();
        let settled = fleet(&path).intents.remove(0);
        assert!(settled.owner.is_none());
        assert_eq!(settled.outcome, Outcome::Unconfirmed);

        assert_eq!(
            intent_id(&apply_on(&path, &full, &watcher, LOCK, &host()).unwrap()),
            id
        );
        let before = object(&path);
        let mut outdated = reply.clone();
        outdated.while_owner = None;
        outdated.members.clear();
        outdated.observation = Some(retained);
        assert_eq!(
            run(&path, &Request::RecordOutcome(outdated))
                .unwrap_err()
                .key(),
            "intent-open"
        );
        assert_eq!(object(&path), before);
        assert_eq!(run(&path, &keep).unwrap_err().key(), "close-kind-differs");

        run(&path, &Request::RecordOutcome(reply)).unwrap();
        run(&path, &keep).unwrap();
    }

    #[test]
    fn only_a_check_of_the_same_delivery_replaces_a_held_box_gap() {
        let original = json!({"repo": "owner/repo", "pr": 7});
        let old = json!({"note": "boxes-unknown cause=unconfirmed", "comment_at_confirmation": "not-attempted"});
        let new = json!({"note": "boxes-unticked cause=evidence-partial boxes=2", "comment_at_confirmation": "not-attempted"});
        for (name, repo, pr, checked, expected) in [
            ("different pull", "owner/repo", 8, true, &old),
            ("different repository", "owner/other", 7, true, &old),
            (
                "origin without a current check",
                "owner/repo",
                7,
                false,
                &old,
            ),
            (
                "same delivery with fewer missing boxes",
                "Owner/Repo",
                7,
                true,
                &new,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            fleet_with(&path, &[record("KEN-W", "running", None)]);
            let first: Request = serde_json::from_value(json!({
                "op": "close-owned-resources", "item": "KEN-W",
                "box_gap": old, "box_gap_delivery": original,
            }))
            .unwrap();
            let id = intend(&path, &first);
            let delivery = json!({"repo": repo, "pr": pr});
            let again: Request = serde_json::from_value(json!({
                "op": "close-owned-resources", "item": "KEN-W",
                "box_gap": new, "box_gap_delivery": delivery,
                "box_check_delivery": checked.then_some(delivery.clone()),
            }))
            .unwrap();
            let Report::CloseOwnedResources(asked) = run(&path, &again).unwrap().report else {
                panic!("{name}: expected a close report");
            };
            let Effect::Reconciled { intent } = asked.effect else {
                panic!("{name}: expected the held close to be reconciled");
            };
            assert_eq!(intent.id, id, "{name}");
            assert_eq!(&intent.extra["box_gap"], expected, "{name}");
            assert_eq!(
                &fleet(&path).intents[0].extra["box_gap"],
                expected,
                "{name}"
            );
        }
    }

    /// The live-harness guard: a lane whose recorded harness runs refuses a
    /// bare close `lane-live`, an unreadable one `harness-unreadable` for a
    /// bare close and a `no-landing` disposition alike, and
    /// a recorded pane with no identity `lane-live`; `terminal` evidence
    /// admits the close whatever the harness reads, recorded on the intent;
    /// two grounds refuse; a lane with neither identity nor pane reads
    /// exited.
    #[test]
    fn a_close_needs_the_lane_exited_or_terminal_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let held = Held::sleep();
        let live = held.identity();
        fleet_with(&path, &[record("KEN-W", "running", Some(&live))]);
        let before = fs::read_to_string(&path).unwrap();
        let err = apply_on(&path, &close("KEN-W"), &env(), LOCK, &kernel(4)).unwrap_err();
        assert_eq!(err.key(), "lane-live");
        assert_eq!(err.fields()[1], ("status".to_owned(), "running".to_owned()));
        let unread = |_: &Identity| Reading::Unreadable {
            cause: "stat-unreadable",
        };
        let unreadable = Host {
            still_runs: &unread,
            ..kernel(4)
        };
        let err = apply_on(&path, &close("KEN-W"), &env(), LOCK, &unreadable).unwrap_err();
        assert_eq!(err.key(), "harness-unreadable");
        let no_landing = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
            item: "KEN-W".into(),
            terminal: None,
            no_landing: Some(NoLanding {
                reason: "diagnosis".into(),
                source: "overseer".into(),
                interrupt: false,
                park: None,
            }),
            ended: None,
            identity: None,
            cycle: None,
            disposed: None,
            box_gap: None,
            box_gap_delivery: None,
            box_check_delivery: None,
        }));
        let err = apply_on(&path, &no_landing, &env(), LOCK, &unreadable).unwrap_err();
        assert_eq!(err.key(), "harness-unreadable");
        let both = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
            item: "KEN-W".into(),
            terminal: Some(Terminal {
                verdict: TerminalVerdict::Completed,
                source: "linear".into(),
            }),
            no_landing: Some(NoLanding {
                reason: "diagnosis".into(),
                source: "overseer".into(),
                interrupt: false,
                park: None,
            }),
            ended: None,
            identity: None,
            cycle: None,
            disposed: None,
            box_gap: None,
            box_gap_delivery: None,
            box_check_delivery: None,
        }));
        let err = apply_on(&path, &both, &env(), LOCK, &kernel(4)).unwrap_err();
        assert_eq!(err.key(), "close-ground-ambiguous");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "refusals write nothing"
        );
        let terminal = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
            item: "KEN-W".into(),
            terminal: Some(Terminal {
                verdict: TerminalVerdict::Canceled,
                source: "linear".into(),
            }),
            no_landing: None,
            ended: None,
            identity: None,
            cycle: None,
            disposed: None,
            box_gap: None,
            box_gap_delivery: None,
            box_check_delivery: None,
        }));
        let Report::CloseOwnedResources(c) = apply_on(&path, &terminal, &env(), LOCK, &kernel(4))
            .unwrap()
            .report
        else {
            panic!()
        };
        let Effect::Persisted { intent } = &c.effect else {
            panic!()
        };
        assert_eq!(
            LaneMembers::of(&path, intent).unwrap().close,
            Some(CloseGround::Terminal {
                verdict: TerminalVerdict::Canceled,
                source: "linear".into()
            })
        );
        // A recorded pane with no identity is not known exited.
        let mut pane_only = record("KEN-P", "running", None);
        pane_only["launch"] = json!({"pane": "%7", "server": 41020, "pid": null, "start": null});
        fleet_with(&path, &[pane_only]);
        assert_eq!(
            apply_on(&path, &close("KEN-P"), &env(), LOCK, &kernel(4))
                .unwrap_err()
                .key(),
            "lane-live"
        );
        fleet_with(&path, &[record("KEN-N", "running", None)]);
        let Report::CloseOwnedResources(c) =
            apply_on(&path, &close("KEN-N"), &env(), LOCK, &kernel(4))
                .unwrap()
                .report
        else {
            panic!()
        };
        let Effect::Persisted { intent } = &c.effect else {
            panic!()
        };
        assert_eq!(
            LaneMembers::of(&path, intent).unwrap().close,
            Some(CloseGround::Exited)
        );
    }

    /// A confirmed close removes `pending_pr`,
    /// `parked` and the reservation, as a `done` status
    /// does; its fleet-log row carries the terminal verdict where one was
    /// the ground.
    #[test]
    fn a_confirmed_close_deletes_the_pr_identities() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let text = fleet_fixture()
            .replacen("\"status\": \"done\"", "\"status\": \"running\"", 1)
            .replacen(
                "      \"launch\": {",
                "      \"pending_pr\": {\"pr\": 5814, \"repo\": \"bmethod/kendex\", \"head\": \"abc123\"},\n      \"parked\": {\"pr\": 5814, \"repo\": \"bmethod/kendex\", \"head\": \"abc123\", \"at\": \"2026-10-24T20:00:00Z\"},\n      \"reservation\": {\"reason\": \"resume\", \"until\": \"2027-01-01T00:00:00Z\"},\n      \"launch\": {",
                1,
            );
        fs::write(&path, &text).unwrap();
        let before = lane_doc(&path, "KEN-4437");
        let terminal = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
            item: "KEN-4437".into(),
            terminal: Some(Terminal {
                verdict: TerminalVerdict::Completed,
                source: "linear".into(),
            }),
            no_landing: None,
            ended: None,
            identity: None,
            cycle: None,
            disposed: None,
            box_gap: None,
            box_gap_delivery: None,
            box_check_delivery: None,
        }));
        let id = intend(&path, &terminal);
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let after = lane_doc(&path, "KEN-4437");
        assert_eq!(after["status"], Value::from("done"));
        assert!(!after.contains_key("pending_pr"));
        assert!(!after.contains_key("parked"));
        assert!(!after.contains_key("reservation"));
        let expected: Vec<String> = keys(&before)
            .into_iter()
            .filter(|k| k != "pending_pr" && k != "parked" && k != "reservation")
            .collect();
        assert_eq!(keys(&after), expected);
        let log = fleet(&path).fleet_log;
        let row = log.last().unwrap();
        assert_eq!(row["kind"], json!("close"));
        assert_eq!(row["verdict"], json!("completed"));
        assert_eq!(row["source"], json!("linear"));
    }

    /// A confirmed `restart-recovery` close marks its stopped lane with its
    /// intent id, and a later confirmed close on any other ground takes the
    /// mark off, so a lane no restart relaunch left down is never relaunched
    /// as one.
    #[test]
    fn a_restart_recovery_mark_stands_only_until_a_close_on_another_ground() {
        let closing = |no_landing: Option<&str>, terminal: Option<Terminal>| {
            Request::CloseOwnedResources(Box::new(CloseOwnedResources {
                item: "KEN-4468".into(),
                terminal,
                no_landing: no_landing.map(|reason| NoLanding {
                    reason: reason.into(),
                    source: "overseer".into(),
                    interrupt: false,
                    park: None,
                }),
                ended: None,
                identity: None,
                cycle: None,
                disposed: None,
                box_gap: None,
                box_gap_delivery: None,
                box_check_delivery: None,
            }))
        };
        let closed = |path: &Path, request: &Request| {
            let id = intend(path, request);
            run(path, &outcome(&id, Outcome::Confirmed)).unwrap();
            id
        };
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &launch("KEN-4468"));
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let rows = [
            (
                "another no-landing reason",
                closing(Some("usage-limit"), None),
            ),
            (
                "terminal",
                closing(
                    None,
                    Some(Terminal {
                        verdict: TerminalVerdict::Completed,
                        source: "linear".into(),
                    }),
                ),
            ),
        ];
        for (row, later) in rows {
            let restart = closed(&path, &closing(Some("restart-recovery"), None));
            assert_eq!(
                lane(&path, "KEN-4468").restart_closed(),
                Some(restart.as_str()),
                "{row}"
            );
            closed(&path, &later);
            assert_eq!(
                lane_doc(&path, "KEN-4468").get(state::RESTART_CLOSED),
                None,
                "{row}"
            );
        }
    }

    /// `park-lane` records the park `close-lane` writes after the
    /// sandbox stop: on a stopped hosted lane, `parked {head, repo, at, pr?,
    /// until_pr?, until_repo?}` with `pending_pr` dropped and the status
    /// parked; a local lane refuses `park-refused reason=local`; a running
    /// lane refuses `lane-live`; a parked lane is left as it is; a given
    /// reservation is written beside it.
    #[test]
    fn park_lane_records_a_stopped_hosted_lane_s_park_and_refuses_a_local_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let hosted = |status: &str| {
            let mut rec = record("KEN-H", status, None);
            rec["host"] = json!("fleet-a");
            rec["kind"] = json!("ssh");
            rec
        };
        let park = |reservation: Option<Reservation>| {
            Request::ParkLane(ParkLane {
                item: "KEN-H".into(),
                head: "abc123".into(),
                repo: "o/r".into(),
                hold: false,
                pr: Some(5814),
                until_pr: Some(5820),
                until_repo: Some("o/dep".into()),
                ask: None,
                reservation,
                owed: false,
            })
        };
        fleet_with(&path, &[record("KEN-H", "stopped", None)]);
        let err = run(&path, &park(None)).unwrap_err();
        assert_eq!(err.key(), "park-refused");
        assert_eq!(err.fields()[1], ("reason".to_owned(), "local".to_owned()));
        fleet_with(&path, &[hosted("running")]);
        assert_eq!(run(&path, &park(None)).unwrap_err().key(), "lane-live");
        fleet_with(&path, &[hosted("stopped")]);
        let Report::ParkLane(p) = run(
            &path,
            &park(Some(Reservation {
                reason: "merge-wait".into(),
                until: "2027-01-01T00:00:00Z".into(),
            })),
        )
        .unwrap()
        .report
        else {
            panic!()
        };
        assert!(p.parked_now);
        assert_eq!(p.lane.status, LaneStatus::Parked);
        let after = lane_doc(&path, "KEN-H");
        assert_eq!(
            after["parked"],
            json!({"head": "abc123", "repo": "o/r", "at": "2026-01-29T15:20:00Z", "pr": 5814, "until_pr": 5820, "until_repo": "o/dep"})
        );
        assert!(!after.contains_key("pending_pr"));
        assert_eq!(after["reservation"]["reason"], json!("merge-wait"));
        let Report::ParkLane(p) = run(&path, &park(None)).unwrap().report else {
            panic!()
        };
        assert!(!p.parked_now);
        assert_eq!(
            lane_doc(&path, "KEN-H"),
            after,
            "a parked lane is left as it is"
        );
    }

    /// A hosted relaunch whose own run took up the sandbox and whose create
    /// then failed naming no other holder gives the record back the root
    /// its host confirmed, so its close reads that box. A failure with no
    /// such reading (a reconcile's or a close's settle, a fresh sandbox, a
    /// create answering `item-owned`, a failure after the create answered),
    /// a relaunch on another host, or one over a root no host confirmed
    /// leaves the pending placeholder.
    #[test]
    fn a_failed_hosted_relaunch_gives_back_only_the_root_its_host_confirmed() {
        use crate::state::CloseMail;
        use crate::watch::hosted;

        const PROVIDER: &str = "/opt/provider";
        const HOST_ROOT: &str = "/srv/sandbox/KEN-H";
        const CHECKOUT: &str = "/w/KEN-H";
        for (case, confirmed, host, sandbox_kept, gives_back) in [
            ("same host, sandbox kept", true, PROVIDER, true, true),
            ("same host, no reading", true, PROVIDER, false, false),
            ("another host", true, "/opt/other", true, false),
            ("unconfirmed root", false, PROVIDER, true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let mut prior = record("KEN-H", "stopped", None);
            prior["host"] = json!(PROVIDER);
            prior["kind"] = json!("ssh");
            prior["checkout"] = json!(CHECKOUT);
            prior["mail_root"] = json!(HOST_ROOT);
            prior["mail_root_confirmed"] = json!(confirmed);
            fleet_with(&path, &[prior]);
            let relaunch = Request::LaunchLane(Box::new(LaunchLane {
                host: Some(host.into()),
                ..launch_fields("KEN-H")
            }));
            let id = intend(&path, &relaunch);
            let Request::RecordOutcome(mut failed) = outcome(&id, Outcome::Failed) else {
                unreachable!("outcome builds a record-outcome request")
            };
            let mut observation =
                json!({"cause": "host-create-failed exit=1 create-failed item=KEN-H"});
            if sandbox_kept {
                observation[SANDBOX_KEPT] = json!(true);
            }
            failed.observation = Some(observation);
            run(&path, &Request::RecordOutcome(failed)).unwrap();
            let view = lane(&path, "KEN-H");
            assert_eq!(view.status, LaneStatus::Stopped, "{case}");
            if gives_back {
                assert_eq!(hosted::mail_root(&view), Ok(HOST_ROOT), "{case}");
                assert!(view.mail_root_confirmed, "{case}");
                assert!(!view.pending_host_ownership(), "{case}");
                assert_eq!(view.close_mail(), CloseMail::Read, "{case}");
            } else {
                assert_eq!(view.mail_root.as_deref(), Some(CHECKOUT), "{case}");
                assert_eq!(hosted::mail_root(&view), Err("root-pending"), "{case}");
            }
        }
    }

    #[test]
    fn recovery_keeps_approved_triage_scope_through_locked_launch() {
        use crate::watch::lanes::{Composed, Composition, compose_relaunch};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = fleet_file(&root);
        let settings = admission::registered_fixture_settings(&root);
        let item = "KEN-8201";
        let mut record = record(item, "running", None);
        record["tracker"] = json!("linear");
        record["repo"] = json!("owner/repo");
        record["class"] = json!("standard");
        record["class_reason"] = json!("general implementation work");
        record["model"] = json!("claude-opus-4-7");
        record["effort"] = json!("high");
        record["mail_root"] = json!(root);
        fleet_with(&path, &[record]);
        let mut doc = object(&path);
        let scope = json!({
            "uuid": "mirror-uuid",
            "ask": "take-over-ask",
            "answer": "owner-answer",
            "body": "**Location**: `src/approved.rs`\n## Requirements\nKeep the approved scope."
        });
        let mut launch = scope.as_object().unwrap().clone();
        launch.remove("uuid");
        launch.extend([
            ("kind".to_owned(), json!("approved")),
            ("repo".to_owned(), json!("owner/repo")),
            ("number".to_owned(), json!(92)),
        ]);
        doc.insert(
            "triage_decisions".into(),
            json!({item: {"uuid": scope["uuid"], "phase": "applying", "launch": launch}}),
        );
        let mut fleet = Value::Object(doc);
        let composition = Composition {
            stem: "recovery",
            account: None,
            exclude: None,
            brief: |_, _| Ok("Continue the lane.".to_owned()),
            ground: RecoveryReason::RestartRecovery,
        };
        let lane = lane_doc(&path, item);
        let lane = serde_json::from_value(Value::Object(lane)).unwrap();
        for (phase, repo, cause) in [
            ("applying", "owner/repo", "triage-decision-pending"),
            ("verified", "other/repo", "triage-approved-scope-unverified"),
        ] {
            fleet["triage_decisions"][item]["phase"] = json!(phase);
            fleet["triage_decisions"][item]["launch"]["repo"] = json!(repo);
            let before = fleet.to_string();
            fs::write(&path, &before).unwrap();
            let result = compose_relaunch(&lane, Harness::Claude, &composition, &root, &path);
            assert_eq!(result.err().as_deref(), Some(cause));
            assert!(!root.join("recovery-KEN-8201.close.json").exists());
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        }
        fleet["triage_decisions"][item]["launch"]["repo"] = json!("owner/repo");
        fs::write(&path, fleet.to_string()).unwrap();
        let Composed { launch, close, .. } =
            compose_relaunch(&lane, Harness::Claude, &composition, &root, &path).unwrap();
        assert!(close.is_file());
        let launch = fs::read_to_string(launch).unwrap();
        let launch_json: Value = serde_json::from_str(&launch).unwrap();
        let brief_path = launch_json["brief_file"].as_str().unwrap();
        let brief = fs::read_to_string(brief_path).unwrap();
        let scope_line = brief
            .lines()
            .find_map(|line| line.strip_prefix("Approved Triage scope: "));
        assert_eq!(
            scope_line.and_then(|line| serde_json::from_str::<Value>(line).ok()),
            Some(scope)
        );

        // The recovery effect confirmed its close before applying launch-lane.
        let request: Request = serde_json::from_str(&launch).unwrap();
        fleet["lanes"][0]["status"] = json!("stopped");
        let stopped = fleet.to_string();
        fs::write(&path, &stopped).unwrap();
        fs::write(brief_path, brief.replace("owner-answer", "other-answer")).unwrap();
        let refused = run_registered_launch(&path, request, &settings).unwrap_err();
        assert!(
            matches!(
                &refused,
                Error::TouchedUnreadable { read: "triage-decision", cause, .. }
                    if cause == "approved-triage-scope-missing-or-changed"
            ),
            "{refused:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), stopped);

        fs::write(brief_path, brief).unwrap();
        let request: Request = serde_json::from_str(&launch).unwrap();
        let Report::LaunchLane(launched) = run_registered_launch(&path, request, &settings)
            .unwrap()
            .report
        else {
            panic!("expected the locked launch to accept the composed brief");
        };
        assert_eq!(launched.lane.status, LaneStatus::Preparing);
    }

    /// A relaunch over a record whose word came from another harness's
    /// launch keeps that word only where its own harness carries it: the
    /// recovery the watch composes from the persisted record then launches.
    /// A confirmed move onto Pi, which has no word, leaves a Pi recovery
    /// that runs its own posture; a move onto Pi that fails leaves the
    /// codex record its word for the codex recovery after it, as a codex
    /// relaunch naming no word does. A move onto Claude that names Claude's
    /// own word and fails leaves the codex record its codex word too. KVM
    /// stays with the worker across these recoveries.
    #[test]
    fn a_recovery_from_the_relaunched_record_launches_under_a_word_its_harness_carries() {
        use crate::watch::lanes::{Composed, Composition, compose_relaunch};
        const CODEX_BYPASS: &str = "--dangerously-bypass-approvals-and-sandbox";
        // (relaunch harness, model, effort, its word, its outcome, the
        // record's harness after it, the recovery's word)
        let rows = [
            (
                "pi",
                "openai/gpt-5.5:high",
                None,
                None,
                Outcome::Confirmed,
                Harness::Pi,
                Value::Null,
            ),
            (
                "pi",
                "openai/gpt-5.5:high",
                None,
                None,
                Outcome::Failed,
                Harness::Codex,
                Value::from(CODEX_BYPASS),
            ),
            (
                "claude",
                "claude-opus-5-5",
                Some("high"),
                Harness::Claude.bypass_words().first().copied(),
                Outcome::Failed,
                Harness::Codex,
                Value::from(CODEX_BYPASS),
            ),
            (
                "codex",
                "gpt-5.5-codex",
                Some("high"),
                None,
                Outcome::Confirmed,
                Harness::Codex,
                Value::from(CODEX_BYPASS),
            ),
        ];
        for (harness, model, effort, word, ended, recovered_on, permission) in rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let settings = admission::registered_fixture_settings(&root);
            let mail_root = root.display().to_string();
            let path = fleet_file(&root);
            let mut rec = record("KEN-8201", "stopped", None);
            rec["harness"] = json!("codex");
            rec["model"] = json!("gpt-5.5-codex");
            rec["effort"] = json!("high");
            rec["class"] = json!("standard");
            rec["class_reason"] = json!("general implementation work");
            rec["permission"] = json!(CODEX_BYPASS);
            rec["kvm"] = json!(true);
            rec["mail_root"] = json!(mail_root);
            fleet_with(&path, &[rec]);
            // The wall walk's move across harnesses names the new harness's
            // own bypass word, or none where it has none; a move within the
            // harness names none.
            let moved = Request::LaunchLane(Box::new(LaunchLane {
                harness: harness.into(),
                model: Some(model.into()),
                effort: effort.map(str::to_owned),
                permission: word.map(str::to_owned),
                mail_root: mail_root.clone(),
                ..launch_fields("KEN-8201")
            }));
            let id = intent_id(&run_registered_launch(&path, moved, &settings).unwrap());
            run(&path, &outcome(&id, ended)).unwrap();
            let running = lane(&path, "KEN-8201");
            assert_eq!(
                running.harness.as_deref(),
                Some(recovered_on.name()),
                "{harness} {ended:?}"
            );
            let Composed { launch, .. } = compose_relaunch(
                &running,
                recovered_on,
                &Composition {
                    stem: "recovery",
                    account: None,
                    exclude: None,
                    brief: |_, _| Ok(String::new()),
                    ground: RecoveryReason::UsageLimit,
                },
                &root,
                &path,
            )
            .unwrap();
            // The recovery's close has retired the predecessor.
            let mut retired = lane_doc(&path, "KEN-8201");
            retired.insert("status".into(), json!("stopped"));
            retired.insert("launch".into(), Value::Null);
            fleet_with(&path, &[Value::Object(retired)]);
            let recovery: Value =
                serde_json::from_str(&fs::read_to_string(&launch).unwrap()).unwrap();
            assert!(recovery.get("kvm").is_none());
            let recovery: Request = serde_json::from_value(recovery).unwrap();
            let Report::LaunchLane(l) = run_registered_launch(&path, recovery, &settings)
                .unwrap()
                .report
            else {
                panic!("{harness} {ended:?}")
            };
            assert_eq!(l.lane.status, LaneStatus::Preparing, "{harness} {ended:?}");
            let record = lane_doc(&path, "KEN-8201");
            assert_eq!(
                record.get("permission"),
                Some(&permission),
                "{harness} {ended:?}"
            );
            assert_eq!(
                record.get("kvm"),
                Some(&Value::Bool(true)),
                "{harness} {ended:?}"
            );
        }
    }
}
