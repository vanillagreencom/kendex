//! The stop effect: end a lane's recorded harness exactly, the detached
//! wake turn it names and its window, by the identity recorded or the one
//! read in its pane's foreground, on the ground the close intent recorded. A
//! live harness is asked for its unanswered asks first, a `no-landing`
//! disposition stops only the attempt's own identity and only idle, unless
//! it interrupts a turn (a model switch), where the ask guard alone stands,
//! and keeps the worktree and its validation runs for the session that takes
//! the item over; on every other ground the worktree's validation runs are
//! ended before the window closes, and the worktree itself is released after
//! it, or kept with its reason on the lane record. Every
//! handle the lane records is an obligation of the close intent's set, read
//! and discharged through the operation handle, which acts only on a standing
//! token. The lane's launch record is read once, at the open's bootstrap; the
//! harness and the pane are the set's, by role, from then on. A lane whose
//! stamp or launch keys are not the intent's is a moved lane the close acts
//! on only through its own recorded set. Also the close cells of the
//! reconcile matrix.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_runtime::controller::Overseer;
use agent_runtime::harness::Harness;
use agent_runtime::host::PANE_DEAD;
use serde_json::{Value, json};

use super::close::{FailedLaunchClose, StopRead, read_stop};
use super::grants;
use super::lane_operation::{
    BranchKept, CloseStep, HostCloseDispatch, KeptBranch, LaneOperation, Unread, ViewCheckout,
    WorktreeRelease,
};
use super::{
    LaneIntentSnapshot, Run, Target, lane_snapshot_for_intent, launch_intents_of, pane_harness,
    read_intent,
};
use crate::error::Result;
use crate::ops::{LaneObligation, LaneObligationRecord};
use crate::settings::Settings;
use crate::state::{
    self, CloseGround, CloseKind, CloseMail, DoneSandbox, Lane, LaneMembers, LaneStatus,
    LaunchCheckout, TerminalVerdict,
};
use crate::watch::hosted::{self, Asked, HostClosed, HostOwnership};
use crate::watch::lanes::{self, LaneState};
use agent_runtime::effects::{
    EffectOutcome, Foreground, Identity, Observed, ProcessRead, ProcessReading, Reading, State,
    Stop, Word,
};
use agent_runtime::intent::Intent;

fn close_view_checkout(
    settings: &Settings,
    lane: &Lane,
    launch: &Intent,
    recorded: Option<&LaunchCheckout>,
    bindings: &[Option<LaunchCheckout>],
    view: &Path,
) -> Result<LaunchCheckout> {
    let overseer = &settings.roots.common;
    let legacy = LaunchCheckout::legacy(lane, overseer, launch, view)
        .filter(|c| recorded.is_none_or(|original| original.root == c.root));
    if let Some(checkout) = legacy.as_ref().filter(|c| c.common.is_some()) {
        return Ok(checkout.clone());
    }
    let fallback = recorded.or(legacy.as_ref());
    let matches = |root: &Path| match fallback {
        Some(checkout) => checkout.root == root,
        None => grants::seat_view_path(root, &lane.item) == view,
    };
    let mut candidates = bindings
        .iter()
        .flatten()
        .filter(|c| c.common.is_some() && matches(&c.root));
    if let Some(candidate) = candidates.next() {
        if candidates.all(|other| other == candidate) {
            return Ok(candidate.clone());
        }
        return Err(grants::view_remove_failed(view, "checkout-unproved"));
    }

    // The item marker may already name a different checkout. A checkout
    // still registered under a known common Git directory can be recovered
    // from that directory without trusting the view's path as a Git root.
    let commons = std::iter::once(overseer.join(".git"))
        .chain(
            lane.extra
                .get(crate::ops::lane::CHECKOUT_COMMON)
                .and_then(Value::as_str)
                .map(PathBuf::from),
        )
        .chain(bindings.iter().flatten().filter_map(|c| c.common.clone()))
        .collect::<BTreeSet<_>>();
    let mut found = None;
    for common in commons {
        let Some(main) = LaneOperation::mailbox_main(&common, view)? else {
            continue;
        };
        let trees = crate::archive::linked_worktrees(main)
            .map_err(|e| grants::view_remove_failed(view, &e.to_string()))?;
        for tree in trees {
            let root = crate::archive::resolve(&tree.path);
            if matches(&root) {
                if found.is_some() {
                    return Err(grants::view_remove_failed(view, "checkout-unproved"));
                }
                found = Some(LaunchCheckout {
                    root,
                    common: Some(common.clone()),
                });
            }
        }
    }
    found
        .or_else(|| fallback.cloned())
        .ok_or_else(|| grants::view_remove_failed(view, "checkout-unproved"))
}

fn current_launch_index(launches: &[Intent]) -> Option<usize> {
    launches
        .iter()
        .position(Intent::open)
        .or_else(|| launches.len().checked_sub(1))
}

fn remove_local_grant_files(
    operation: &mut LaneOperation,
    settings: &Settings,
    fleet: &Path,
    lane: &Lane,
    launches: &[Intent],
    observation: &mut Value,
) -> Result<()> {
    let current = current_launch_index(launches);
    let mut cleaned = Vec::new();
    let mut recovered = BTreeSet::new();
    let bindings = launches
        .iter()
        .map(|launch| LaneMembers::of(fleet, launch).map(|members| members.launch_checkout))
        .collect::<Result<Vec<_>>>()?;
    // A historical mailbox can hold the close after the current process stops.
    // Remove the current view before judging any of those destinations.
    let ordered = current
        .into_iter()
        .chain((0..launches.len()).filter(|&index| Some(index) != current));
    for index in ordered {
        let launch = &launches[index];
        let Some(view) = state::pending_seat_view(launch) else {
            continue;
        };
        let item = crate::marker::item_name(&lane.item)?;
        let saved = bindings[index]
            .clone()
            .or_else(|| LaunchCheckout::legacy(lane, &settings.roots.common, launch, view));
        let mut checkout = match saved {
            Some(checkout) => checkout,
            None => close_view_checkout(settings, lane, launch, None, &bindings, view)?,
        };
        grants::remove_views(&checkout.root, item, view)?;
        let git = LaneOperation::view_checkout(&checkout.root, view)?;
        if checkout.common.is_none()
            && matches!(git, ViewCheckout::Linked(_) | ViewCheckout::Absent)
        {
            checkout =
                close_view_checkout(settings, lane, launch, Some(&checkout), &bindings, view)?;
        }
        // An ancestor answers for its repository, without identifying the
        // recorded checkout. Only the launch's saved common can link them.
        let common = if matches!(git, ViewCheckout::Ancestor(_)) {
            bindings[index]
                .as_ref()
                .and_then(|saved| saved.common.as_deref())
        } else {
            checkout.common.as_deref()
        };
        // Worktree release moves the mailbox before unlinking its checkout.
        // Check its bounded destination even while the source checkout stands.
        if let Some(main) =
            LaneOperation::view_mailbox_destination(&checkout.root, common, &git, view)?
            && recovered.insert(main.to_path_buf())
        {
            operation.recover_view_mailbox(main, item, view)?;
            grants::remove_views(main, item, &grants::seat_view_path(main, item))?;
        }
        cleaned.push(&launch.id);
    }
    if !cleaned.is_empty() {
        observation[state::CLEANED_SEAT_VIEWS] = json!(cleaned);
    }
    if lane.host.is_none()
        && let Some(root) = lane.mail_root.as_deref().map(Path::new)
    {
        let private = grants::folder(root, &lane.item);
        grants::remove_token(&private.join(grants::GH_TOKEN_FILE))?;
    }
    Ok(())
}

/// `stale` is what the reconcile of the same request already read stale,
/// counted no second time here.
pub(super) fn stop_effect(
    run: &Run,
    intent_id: &str,
    stale: &[Identity],
    done_sandbox: Option<hosted::ListedSandbox>,
) -> Result<EffectOutcome> {
    let LaneIntentSnapshot {
        lane,
        intent,
        fleet_log,
        overseer,
        ..
    } = lane_snapshot_for_intent(run.engine.path, intent_id)?;
    let item = &intent.target;
    let members = LaneMembers::of(run.engine.path, &intent)?;
    if let Some(target) = members.close.as_ref().and_then(CloseGround::done_sandbox) {
        let mut reads = run.close_reads.for_lane(&lane);
        if let Some(sandbox) = done_sandbox {
            reads.sandbox = Some(Ok(Some(sandbox)));
        }
        return done_close(run, &intent, &lane, target, reads);
    }
    let launches = launch_intents_of(run.engine.path, item)?;
    let launch = current_launch_index(&launches).map(|index| &launches[index]);
    let harness = pane_harness(run.engine.path, &lane, launch)?;
    // The lane's recorded handles as the durable set, read from the intent
    // where it stands, else bootstrapped from the lane's launch record and
    // written before the first signal. This is the one read of the launch
    // record; from here identity and pane come from the set.
    let mut operation = LaneOperation::open_close(run, &intent, &lane)?;
    operation.engine().already_read_stale(stale);
    let close = Close::new(
        run,
        &intent,
        &lane,
        &members,
        overseer.as_ref(),
        &launches,
        harness
            .map(|h| Target::new(&run.settings.engine.harness_binaries, h))
            .transpose()?,
    );
    // A lane whose stamp or launch keys are not the intent's is a moved lane
    // (the one judgement the store applies too): before any signal the close
    // refuses with no effect; after one it retries on the recorded set alone
    // and never acts on the new session.
    if operation.lane_moved(&lane)
        || close.close_attempt.is_some_and(|proof| {
            !proof.matches(&lane, crate::ops::cycle::phase_window(&lane, &fleet_log))
        })
    {
        return moved_lane(run, operation, close.overseer, close.observed(json!({})));
    }
    if members.checklist_pending == Some(true) {
        return Ok(close.hold(operation, json!({"cause": "close-checklist-pending"})));
    }
    if let Err(cause) = members.delivery_key(lane.repo.as_deref()) {
        return Ok(close.hold(operation, json!({"cause": cause})));
    }
    operation.seed_close_reads(run.close_reads.for_lane(&lane));
    if let Err(cause) = operation.restore_mail_power(&lane)? {
        return Ok(close.hold(operation, json!({"mail_power_restore": cause})));
    }
    // The worktree's validation runs and the worktree itself are owed from
    // the close's start, acquired before the first signal, except under a
    // `no-landing` disposition: it retires the attempt for the session that
    // takes the item over, which keeps the worktree and its runs with their
    // stage bindings and end notices.
    if !close.no_landing() {
        operation.owe_validation()?;
        operation.owe_worktree(&lane)?;
    }
    // The harness is the set's, by role, never the lane's launch record.
    let Some(identity) = operation.engine_ref().harness_identity() else {
        // A viewer's window runs no harness, whatever its foreground shows
        // while a person watches: nothing in it is read or stopped, and the
        // finish closes the window. Wherever `provider_stops` owes it, the
        // harness its sandbox runs is the provider's to stop, after the guard
        // its provider's reading of the lane answers; a close with no stated
        // ground goes on only where that reading is the harness gone.
        if lane.viewer() {
            let provider = close.provider_stops();
            let stop = if provider { "provider" } else { "window-only" };
            let mut observation = json!({"identity": "none", "stop": stop});
            if provider && let Err((cause, fields)) = close.guard_hosted(run, &mut operation) {
                return Ok(close.refuse_or_hold(operation, cause, fields));
            }
            if close.progress.close.is_none()
                && provider_reads_gone(close.ground, &lane)
                && let Err((cause, fields)) = close.hosted_gone(run)
            {
                return Ok(close.refuse_or_hold(operation, cause, fields));
            }
            if close.wake_held(&mut operation, &mut observation)? {
                return Ok(close.hold(operation, observation));
            }
            return close.finish(operation, observation);
        }
        // No recorded process identity: an earlier launcher's record may name a pid with
        // no start, read by that pid and discharged gone where nothing holds
        // it; then the pane the record names is the one handle left, and what
        // it holds is stopped by the identity read there.
        if let Some(pid) = operation.engine_ref().harness_pid() {
            let _ = operation.engine().read_pid(pid)?;
        }
        return close.by_pane(operation, None, json!({"identity": "none"}));
    };
    // What the recorded harness reads as before anything is signalled.
    match operation.engine().read_process(&identity)? {
        ProcessRead::Live => {
            if let Err((cause, fields)) = close.guard_live(&mut operation, &identity)? {
                return Ok(close.refuse_or_hold(operation, cause, fields));
            }
        }
        // The recorded process ended, by this read of its own identity. The
        // pane it ran in may hold another process now: the pane route reads
        // and stops what stands there by its own identity.
        ProcessRead::Gone => {
            local_writer_ended(&mut operation, &lane);
            return close.by_pane(operation, None, json!({"identity": "gone"}));
        }
        ProcessRead::Stale { other } => {
            local_writer_ended(&mut operation, &lane);
            return close.by_pane(
                operation,
                Some(&identity),
                json!({"identity": "stale", "observed_start": other.start}),
            );
        }
        ProcessRead::Unreadable { cause } => {
            return Ok(close.hold(
                operation,
                json!({"identity": "unreadable", "pid": identity.pid, "cause": cause}),
            ));
        }
    }
    // The recorded identity read live: it must stand in the set to be
    // stopped. One the set no longer names is a moved lane, taken by the pane
    // route.
    let Some(token) = operation.engine_ref().standing_process(&identity) else {
        return close.by_pane(operation, None, json!({"identity": "none"}));
    };
    // Copilot writes its session totals on `/exit`; give it that before the
    // signal. Best effort: the stop below handles a pane that did not exit.
    if close.harness() == Some(Harness::Copilot)
        && let Some(Observed::Present(pane)) =
            operation.engine().observe_target_pane(close.overseer)?
    {
        operation.engine().copilot_exit(&pane)?;
    }
    let stop = operation
        .engine()
        .stop_process(token, &|name| close.owns(name))?;
    match stop.answer() {
        Stop::Stopped { .. } | Stop::AlreadyGone => {
            let mut observation = json!({"identity": "stopped"});
            if close.wake_held(&mut operation, &mut observation)? {
                return Ok(close.hold(operation, observation));
            }
            close.finish(operation, observation)
        }
        // The pid now holds another process: never a name-based kill. The
        // signal already sent is recorded, so a stale pid takes the pane
        // route holding, not refusing.
        Stop::IdentityStale => {
            close.by_pane(operation, Some(&identity), json!({"identity": "stale"}))
        }
        Stop::Timeout { pid } => {
            Ok(close.hold(operation, json!({"identity": "live", "timeout_pid": pid})))
        }
        Stop::Unreadable { pid, cause, .. } => Ok(close.hold(
            operation,
            json!({"identity": "unreadable", "pid": pid, "cause": cause}),
        )),
    }
}

/// A local guard protects the harness that can answer its pending ask.
fn local_writer_ended(operation: &mut LaneOperation, lane: &Lane) {
    if lane.host.is_none() {
        operation.close_step_answered(CloseStep::Ask);
    }
}

fn note_mail_unread(operation: &mut LaneOperation, observation: &mut Value, unread: &Unread) {
    operation.close_step_failed(
        CloseStep::Mail,
        observation,
        json!({"mail": "unread", "cause": unread.to_string()}),
    );
}

fn note_mail_guard_refusal(
    operation: &mut LaneOperation,
    observation: &mut Value,
    unread: &Unread,
) {
    let mut fields = json!({"mail": "unread", "cause": unread.to_string()});
    match unread {
        Unread::Busy { step } => {
            fields["mail_guard_refusal"] = json!(hosted::BUSY);
            fields["mail_step"] = json!(step);
        }
        Unread::Failed { cause } | Unread::Stopped { cause, .. } | Unread::Gone { cause } => {
            fields["mail_guard_refusal"] = json!("mail-read-failed");
            fields["mail_detail"] = json!(cause);
        }
    }
    operation.close_step_failed(CloseStep::Ask, observation, fields);
}

fn restore_power(
    operation: &mut LaneOperation,
    lane: &Lane,
    observation: &mut Value,
) -> Result<bool> {
    match operation.restore_mail_power(lane)? {
        Ok(()) => Ok(true),
        Err(cause) => {
            observation["mail_power_restore"] = json!(cause);
            Ok(false)
        }
    }
}

fn hosted_absent(operation: &mut LaneOperation, lane: &Lane, observation: &mut Value) {
    for step in [
        CloseStep::Ask,
        CloseStep::Mail,
        CloseStep::Stop,
        CloseStep::Ownership,
        CloseStep::Preserve,
        CloseStep::ProviderClose,
    ] {
        operation.close_step_answered(step);
    }
    observation["host_close"] = json!(format!("closed=absent item={}", lane.item));
}

/// One provider teardown for both a session close and a retry of a
/// settled lane. Preserve the mailbox and map the provider's receipt here.
fn hosted_teardown(
    operation: &mut LaneOperation,
    lane: &Lane,
    asked: FailedLaunchClose,
    observation: &mut Value,
    merged: bool,
    landed: bool,
) -> Result<bool> {
    let proof = match &asked {
        FailedLaunchClose::Absent => {
            hosted_absent(operation, lane, observation);
            operation.set_mail_power(None)?;
            return Ok(true);
        }
        FailedLaunchClose::Unstarted(proof) => {
            operation.close_step_answered(CloseStep::Mail);
            operation.close_step_answered(CloseStep::Stop);
            Some(proof)
        }
        FailedLaunchClose::Ordinary(root) => {
            if lane.close_mail() == CloseMail::Read && observation["host_mail_drained"] != true {
                match operation.last_mail(lane, root.as_deref())? {
                    Ok(mail) => {
                        observation["host_mail_drained"] = json!(true);
                        operation.close_step_answered(CloseStep::Mail);
                        if let Some(mail) = mail {
                            observation["mail"] = json!(mail);
                        }
                    }
                    Err(Unread::Gone { .. }) => {
                        hosted_absent(operation, lane, observation);
                        operation.set_mail_power(None)?;
                        return Ok(true);
                    }
                    Err(unread) => {
                        note_mail_unread(operation, observation, &unread);
                        return Ok(false);
                    }
                }
            } else {
                operation.close_step_answered(CloseStep::Mail);
            }
            None
        }
    };
    match operation.host_close(lane, merged, landed, proof, observation)? {
        HostCloseDispatch::PreserveBlocked(cause) => {
            operation.close_step_failed(
                CloseStep::Preserve,
                observation,
                json!({"host_close": "failed", "cause": cause}),
            );
            Ok(false)
        }
        HostCloseDispatch::Provider(Ok(HostClosed::Closed { line })) => {
            operation.close_step_answered(CloseStep::ProviderClose);
            observation["host_close"] = json!(line);
            operation.set_mail_power(None)?;
            Ok(true)
        }
        HostCloseDispatch::Provider(Ok(HostClosed::Refused { path, cause })) => {
            operation.close_step_failed(
                CloseStep::ProviderClose,
                observation,
                json!({"host_close": "refused", "path": path, "cause": cause}),
            );
            Ok(false)
        }
        HostCloseDispatch::Provider(Err(Asked::Failed(cause))) => {
            operation.close_step_failed(
                CloseStep::ProviderClose,
                observation,
                json!({"host_close": "failed", "cause": cause}),
            );
            Ok(false)
        }
        HostCloseDispatch::Provider(Err(Asked::Unknown(cause))) => {
            operation.close_step_failed(
                CloseStep::ProviderClose,
                observation,
                json!({"host_close": "unanswered", "cause": cause}),
            );
            Ok(false)
        }
    }
}

pub(super) type HostListings = BTreeMap<String, std::result::Result<String, String>>;

/// Who reconciles a close, which decides what may settle a hosted
/// sandbox's teardown. On a held full close, only the fleet reconcile lists
/// the provider, and only the watch's resume of the intent that listing held
/// takes its handoff; a done sandbox's close lists it on every route.
pub(super) enum ReconcileBy<'a> {
    /// The fleet reconcile, reading each host's listing once.
    Fleet(&'a mut HostListings),
    /// The watch's resume, naming the open intent its reconcile read.
    WatchResume(&'a str),
    /// A repeated close request or a launch's supersession.
    Close,
}

fn observe_sandbox_listing(
    run: &Run,
    operation: &mut LaneOperation,
    lane: &Lane,
    listings: Option<&mut HostListings>,
) -> std::result::Result<Option<hosted::ListedSandbox>, String> {
    let scripts = crate::watch::overseer::scripts_dir(&run.settings.roots.project);
    let host = hosted::host_of(lane);
    let read = || hosted::listing(&scripts, host);
    let fresh;
    let listing = if let Some(listings) = listings {
        listings.entry(host.to_owned()).or_insert_with(read)
    } else {
        fresh = read();
        &fresh
    };
    let listed = listing
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|listing| hosted::lane_sandbox(listing, lane));
    operation.observe_list(&listed);
    listed
}

/// Observe a settled attempt without dispatching provider effects. A
/// foreground repeat can take the same matching row into its own effect.
fn reconcile_done(
    run: &Run,
    intent: &Intent,
    lane: &Lane,
    target: &DoneSandbox,
    listings: Option<&mut HostListings>,
    observed: &mut Option<hosted::ListedSandbox>,
) -> Result<EffectOutcome> {
    let mut operation = LaneOperation::open_close(run, intent, lane)?;
    if !target.matches(lane) {
        return Ok(operation.refuse("lane-moved", json!({"item": lane.item})));
    }
    match observe_sandbox_listing(run, &mut operation, lane, listings) {
        Ok(None) => settle_absent(operation, lane),
        Ok(Some(sandbox)) => {
            *observed = Some(sandbox);
            Ok(operation.hold(reconcile_observation(
                &lane.item,
                json!({"close_out": "owed"}),
            )))
        }
        Err(_) => Ok(operation.hold(reconcile_observation(&lane.item, json!({})))),
    }
}

fn settle_absent(mut operation: LaneOperation, lane: &Lane) -> Result<EffectOutcome> {
    let mut observation = json!({"item": lane.item});
    hosted_absent(&mut operation, lane, &mut observation);
    operation.set_mail_power(None)?;
    Ok(operation.settle(Word::Confirmed, observation))
}

/// The explicit close effect for the provider disk of a settled attempt.
fn done_close(
    run: &Run,
    intent: &Intent,
    lane: &Lane,
    target: &DoneSandbox,
    reads: super::lane_operation::CloseReads,
) -> Result<EffectOutcome> {
    let mut operation = LaneOperation::open_close(run, intent, lane)?;
    let item = &lane.item;
    if !target.matches(lane) {
        return Ok(operation.refuse("lane-moved", json!({"item": item})));
    }
    operation.seed_close_reads(reads);
    match operation.observe_sandbox(lane) {
        Ok(None) => return settle_absent(operation, lane),
        Ok(Some(_)) => {}
        Err(_) => return Ok(operation.hold(json!({}))),
    }
    if let Err(cause) = operation.restore_mail_power(lane)? {
        return Ok(operation.hold(json!({"mail_power_restore": cause})));
    }
    let mut observation = json!({"item": item});
    let caps = match operation.host_capabilities(lane) {
        Ok(caps) => caps,
        Err(cause) => {
            operation.close_step_failed(
                CloseStep::Ownership,
                &mut observation,
                json!({"host_close": "capabilities-unread", "cause": cause}),
            );
            return Ok(operation.hold(observation));
        }
    };
    let scripts = crate::watch::overseer::scripts_dir(&run.settings.roots.project);
    let host = hosted::host_of(lane);
    let asked = if caps.admission {
        let Some(repo) = lane.repo.as_deref().filter(|repo| !repo.is_empty()) else {
            return Ok(operation.settle(
                Word::Failed,
                json!({"host_close": "ownership-unread", "cause": "repo-unrecorded"}),
            ));
        };
        match hosted::ownership(&scripts, host, item, repo) {
            Ok(HostOwnership::Absent) => FailedLaunchClose::Absent,
            Ok(HostOwnership::Started | HostOwnership::Legacy) => FailedLaunchClose::Ordinary(None),
            Ok(HostOwnership::Unstarted(proof)) => FailedLaunchClose::Unstarted(proof),
            Ok(HostOwnership::Refused) => {
                return Ok(operation.settle(
                    Word::Failed,
                    json!({"host_close": "ownership-unread", "cause": "host-ownership-unproved"}),
                ));
            }
            Ok(HostOwnership::Foreign(cause)) => {
                return Ok(operation.settle(
                    Word::Failed,
                    json!({"host_close": "ownership-unread", "cause": cause}),
                ));
            }
            Err(cause) => {
                operation.close_step_failed(
                    CloseStep::Ownership,
                    &mut observation,
                    json!({"host_close": "ownership-unread", "cause": cause}),
                );
                return Ok(operation.hold(observation));
            }
        }
    } else {
        FailedLaunchClose::Ordinary(None)
    };
    operation.close_step_answered(CloseStep::Ownership);
    if matches!(asked, FailedLaunchClose::Ordinary(_)) {
        match operation.observe_sandbox(lane) {
            Ok(None) => return settle_absent(operation, lane),
            Ok(Some(sandbox)) if sandbox.state == "stopped" => {
                operation.close_step_answered(CloseStep::Stop)
            }
            Ok(Some(_)) => {
                if !done_writer_ended(&mut operation, lane, caps, &mut observation)? {
                    return Ok(operation.hold(observation));
                }
            }
            Err(_) => return Ok(operation.hold(observation)),
        }
    }
    match hosted_teardown(&mut operation, lane, asked, &mut observation, false, false) {
        Ok(true) => return Ok(operation.settle(Word::Confirmed, observation)),
        Ok(false) => {}
        Err(cause) => observation["cause"] = json!(cause.to_string()),
    }
    restore_power(&mut operation, lane, &mut observation)?;
    Ok(operation.hold(observation))
}

/// A Done fleet row can outlive its provider writer. Read the named
/// harness before teardown and require its provider to prove exit.
fn done_writer_ended(
    operation: &mut LaneOperation,
    lane: &Lane,
    caps: hosted::Capabilities,
    observation: &mut Value,
) -> Result<bool> {
    let Some(harness) = lane.harness.as_deref().and_then(Harness::parse) else {
        operation.close_step_failed(
            CloseStep::Stop,
            observation,
            json!({"cause": "harness-unrecorded"}),
        );
        return Ok(false);
    };
    if caps.status != hosted::Status::Verb {
        operation.close_step_failed(
            CloseStep::Stop,
            observation,
            json!({"cause": "host-status-unsupported"}),
        );
        return Ok(false);
    }
    match operation.host_status(lane, harness.name()) {
        Ok(hosted::HostStatus::Exited) => {
            operation.close_step_answered(CloseStep::Stop);
            Ok(true)
        }
        Ok(hosted::HostStatus::Running) => {
            if !matches!(
                caps.stop,
                Some(hosted::StopKind::Verb | hosted::StopKind::Window)
            ) {
                operation.close_step_failed(
                    CloseStep::Stop,
                    observation,
                    json!({"cause": "host-stop-unsupported"}),
                );
                return Ok(false);
            }
            stop_host_harness(operation, lane, harness.name(), true, true, observation)
        }
        Err(cause) => {
            operation.close_step_failed(
                CloseStep::Stop,
                observation,
                json!({"host_stop": "harness-unreadable", "cause": cause}),
            );
            Ok(false)
        }
    }
}

/// Provider steps already confirmed by this admitted close. Keep the
/// receipts on held outcomes so a later retry can finish local obligations.
#[derive(Default)]
struct CloseProgress<'a> {
    mail_drained: bool,
    mail: Option<&'a Value>,
    stop: Option<&'a str>,
    close: Option<&'a str>,
}

impl CloseProgress<'_> {
    fn carry(&self, observation: &mut Value) {
        if self.mail_drained {
            observation["host_mail_drained"] = json!(true);
            if let Some(mail) = self.mail {
                observation["mail"] = mail.clone();
            }
        }
        if let Some(stop) = self.stop {
            observation["host_stop"] = json!(stop);
        }
    }
}

fn close_progress<'a>(members: &LaneMembers, intent: &'a Intent) -> CloseProgress<'a> {
    let Some(prior) = intent.observation.as_ref().filter(|observation| {
        members.close_attempt.is_some()
            || observation["close_out"] == super::CLOSE_PROVIDER_ABSENT
            || observation["preserve_file"].is_object()
    }) else {
        return CloseProgress::default();
    };
    CloseProgress {
        mail_drained: prior["host_mail_drained"] == true,
        mail: prior.get("mail"),
        stop: prior["host_stop"].as_str().filter(|line| {
            line.starts_with("stopped processes=") || line.starts_with("stop-skipped ")
        }),
        close: prior["host_close"]
            .as_str()
            .filter(|line| hosted::close_receipt(&intent.target, line)),
    }
}

/// One close in progress: the lane, its recorded harness and the ground the
/// close stands on.
struct Close<'a> {
    settings: &'a Settings,
    fleet: &'a Path,
    item: &'a str,
    lane: &'a Lane,
    launches: &'a [Intent],
    target: Option<Target>,
    ground: Option<&'a CloseGround>,
    close_attempt: Option<&'a crate::state::CloseAttempt>,
    held_delivery: Option<&'a crate::state::HeldDelivery>,
    completion: Option<TerminalVerdict>,
    progress: CloseProgress<'a>,
    /// The merge cycle this close records on the lane when it confirms.
    cycle: Option<&'a Value>,
    /// The controller record, whose tmux socket the lane's pane is looked
    /// for on before the ambient one, as the close's own read looks.
    overseer: Option<&'a Overseer>,
    mail_guard: bool,
}

impl<'a> Close<'a> {
    fn new(
        run: &'a Run,
        intent: &'a Intent,
        lane: &'a Lane,
        members: &'a LaneMembers,
        overseer: Option<&'a Overseer>,
        launches: &'a [Intent],
        target: Option<Target>,
    ) -> Self {
        Self {
            settings: run.settings,
            fleet: run.engine.path,
            item: &intent.target,
            lane,
            launches,
            target,
            ground: members.close.as_ref(),
            close_attempt: members.close_attempt.as_ref(),
            held_delivery: members.held_delivery.as_ref(),
            completion: members.close_completion,
            progress: close_progress(members, intent),
            cycle: members.cycle.as_ref().map(|row| &row.cycle),
            overseer,
            mail_guard: members.mail_guard == Some(true),
        }
    }

    fn provider_stops(&self) -> bool {
        if self.progress.stop.is_some() || self.progress.close.is_some() {
            return false;
        }
        self.close_attempt.map_or_else(
            || provider_stops(self.ground, self.lane),
            |proof| proof.stop_host,
        )
    }

    fn owns(&self, name: &str) -> bool {
        self.target.as_ref().is_some_and(|t| t.owns(name))
    }

    fn harness(&self) -> Option<Harness> {
        self.target.as_ref().map(Target::harness)
    }

    fn no_landing(&self) -> bool {
        matches!(self.ground, Some(CloseGround::NoLanding { .. }))
    }

    fn current_attempt_landed(&self) -> bool {
        self.close_attempt.is_some_and(|attempt| {
            attempt.merge_recovery() == Some(false)
                && self.held_delivery.is_none_or(|held| {
                    attempt
                        .proven_delivery()
                        .is_some_and(|proved| held.proof.key.request() == *proved)
                })
        })
    }

    /// Whether the provider's close takes `--merged`, which lets it cut the
    /// item's archive: only for a Completed item with independent proof
    /// that this attempt landed, or a local checkout whose branch passes
    /// `worktree merged`. An unread local merge keeps the full archive.
    fn merged(&self, operation: &LaneOperation, observation: &mut Value) -> bool {
        let completed = self.completion.map_or_else(
            || {
                matches!(
                    self.ground,
                    Some(CloseGround::Terminal {
                        verdict: TerminalVerdict::Completed,
                        ..
                    })
                )
            },
            |verdict| verdict == TerminalVerdict::Completed,
        );
        if !completed {
            return false;
        }
        if self.lane.provider_hosted() {
            return self.current_attempt_landed();
        }
        if self.current_attempt_landed() {
            return true;
        }
        match operation.worktree_merged(self.item) {
            Ok(merged) => merged,
            Err(cause) => {
                observation["merged"] = json!(format!("merged-unjudged {cause}"));
                false
            }
        }
    }

    /// Whether the close needs a live harness idle before it is stopped: a
    /// `no-landing` disposition that does not interrupt, whose item stays
    /// open for the next attempt. A close on any other ground stops the
    /// harness whatever its turn.
    fn needs_idle(&self) -> bool {
        self.no_landing() && !self.interrupts()
    }

    /// Whether the disposition stops the harness mid-turn, asking no idle
    /// proof of it.
    fn interrupts(&self) -> bool {
        matches!(
            self.ground,
            Some(CloseGround::NoLanding {
                interrupt: true,
                ..
            })
        )
    }

    fn observed(&self, mut observation: Value) -> Value {
        observation["item"] = json!(self.item);
        self.progress.carry(&mut observation);
        observation
    }

    /// Nothing is settled: the intent stays open with what stands.
    fn hold(&self, operation: LaneOperation, observation: Value) -> EffectOutcome {
        let observation = with_pane(&operation, self.observed(observation));
        operation.hold(observation)
    }

    /// The close is complete once every obligation is discharged, else
    /// `unconfirmed` with what stands.
    fn judged(&self, operation: LaneOperation, observation: Value) -> EffectOutcome {
        let observation = with_pane(&operation, self.observed(observation));
        operation.settle(Word::Confirmed, observation)
    }

    /// A refusal where the set says nothing was signalled, else the same
    /// cause held `unconfirmed` with everything standing.
    fn refuse_or_hold(
        &self,
        operation: LaneOperation,
        cause: &str,
        fields: Value,
    ) -> EffectOutcome {
        let observation = with_pane(&operation, self.observed(fields));
        operation.refuse(cause, observation)
    }

    /// What must hold before a live harness is signalled: the asks it holds
    /// unanswered, and a `no-landing` disposition needs the harness idle in
    /// its pane under its recorded identity. The inner `Err` is the refusal's
    /// cause and fields; `Ok(())` lets the stop proceed.
    fn guard_live(
        &self,
        operation: &mut LaneOperation,
        identity: &Identity,
    ) -> Result<std::result::Result<(), (&'static str, Value)>> {
        if self.needs_idle() {
            let Some(target) = &self.target else {
                return Ok(Err(("harness-unknown", json!({}))));
            };
            let pane = match operation.engine().observe_target_pane(self.overseer)? {
                Some(Observed::Present(pane)) => pane,
                Some(Observed::Gone { cause } | Observed::Unobservable { cause }) => {
                    return Ok(Err(("idle-unproved", json!({"pane_cause": cause}))));
                }
                None => {
                    return Ok(Err(("idle-unproved", json!({"pane_cause": "unrecorded"}))));
                }
            };
            match operation.engine().read_pane(
                pane.key(),
                target.harness(),
                &|name| target.owns(name),
                Some(identity),
            )? {
                Reading::Live((
                    Foreground {
                        reading: ProcessReading::Harness { .. },
                        ..
                    },
                    // A walled harness takes no turn either: the wall route
                    // retires it on this ground before its replacement.
                    State::Idle | State::Walled { .. },
                )) => {}
                Reading::Live((foreground, state)) => {
                    return Ok(Err((
                        "not-idle",
                        json!({
                            "process": serde_json::to_value(&foreground.reading).unwrap_or(Value::Null),
                            "state": serde_json::to_value(&state).unwrap_or(Value::Null),
                        }),
                    )));
                }
                Reading::Gone => {
                    return Ok(Err(("idle-unproved", json!({"pane_cause": "pane-gone"}))));
                }
                Reading::Unreadable { cause } => {
                    return Ok(Err(("idle-unproved", json!({"pane_cause": cause}))));
                }
            }
        }
        Ok(self.no_ask(operation))
    }

    /// What must hold before a viewer's hosted harness is stopped through
    /// its provider, read as the close before its transition reads the lane:
    /// a harness read exited or gone needs nothing; a live one is asked for
    /// its unanswered asks, and one [`Self::needs_idle`] names needs it idle
    /// by its provider's screen. The `Err` is the refusal's cause and fields.
    fn guard_hosted(
        &self,
        run: &Run,
        operation: &mut LaneOperation,
    ) -> std::result::Result<(), (&'static str, Value)> {
        if self.close_attempt.is_some() || self.ground.is_some_and(CloseGround::merged) {
            return self.no_ask(operation);
        }
        let state = self.hosted_state(run);
        match &state {
            LaneState::Exited | LaneState::Gone => {
                operation.close_step_answered(CloseStep::Ask);
                return Ok(());
            }
            // A walled harness takes no turn either, as `guard_live` reads it.
            LaneState::Idle { .. } | LaneState::Walled { .. } => {}
            LaneState::Working
            | LaneState::Asking
            | LaneState::RateLimitSwitch
            | LaneState::Unreadable { .. }
            | LaneState::Unjudged { .. }
                if !self.needs_idle() => {}
            // The state's own word, as `lane status` prints it.
            LaneState::Working | LaneState::Asking | LaneState::RateLimitSwitch => {
                return Err((
                    "not-idle",
                    serde_json::to_value(&state).unwrap_or(Value::Null),
                ));
            }
            LaneState::Unreadable { cause } | LaneState::Unjudged { cause } => {
                return Err(("idle-unproved", json!({"pane_cause": cause})));
            }
        }
        self.no_ask(operation)
    }

    /// A hosted viewer's harness read gone before a close with no stated
    /// ground goes on, as the op reads a recorded identity gone for any
    /// other lane: the provider's status exited, or a host that holds no
    /// lane of the item. A live harness refuses `lane-live` with its state,
    /// a status read that failed `harness-unreadable` with its cause.
    fn hosted_gone(&self, run: &Run) -> std::result::Result<(), (&'static str, Value)> {
        let state = self.hosted_state(run);
        match &state {
            LaneState::Exited | LaneState::Gone => Ok(()),
            LaneState::Unjudged { cause } if hosted::status_unowned(cause, self.item) => Ok(()),
            LaneState::Unreadable { cause } => {
                Err(("harness-unreadable", json!({"harness_read": cause})))
            }
            LaneState::Unjudged { cause } if cause.starts_with("harness-probe-failed") => {
                Err(("harness-unreadable", json!({"harness_read": cause})))
            }
            // The provider read it running: its screen's state, judged or not.
            LaneState::Unjudged { .. }
            | LaneState::Idle { .. }
            | LaneState::Walled { .. }
            | LaneState::Working
            | LaneState::Asking
            | LaneState::RateLimitSwitch => Err((
                "lane-live",
                serde_json::to_value(&state).unwrap_or(Value::Null),
            )),
        }
    }

    /// The lane as the close before its transition reads it: its provider
    /// first, then the screen.
    fn hosted_state(&self, run: &Run) -> LaneState {
        let socket = self
            .overseer
            .and_then(agent_runtime::effects::overseer_socket);
        lanes::judge(
            run.settings,
            run.engine.path,
            self.lane,
            socket.as_deref(),
            None,
        )
    }

    /// The live harness's mailbox holds no unanswered ask; the `Err` is the
    /// refusal's cause and fields.
    fn no_ask(
        &self,
        operation: &mut LaneOperation,
    ) -> std::result::Result<(), (&'static str, Value)> {
        let full_hosted_close = provider_closes(self.ground, self.lane);
        let (cause, fields) = match operation.unanswered_ask(self.lane, full_hosted_close) {
            Ok(None) => {
                operation.close_step_answered(CloseStep::Ask);
                return Ok(());
            }
            Ok(Some(ask)) => (
                "ask-unanswered",
                json!({"ask": ask, "cause": "ask-unanswered"}),
            ),
            Err(detail) => (
                "ask-check-failed",
                json!({"detail": detail, "cause": "ask-check-failed"}),
            ),
        };
        operation.record_close_failure(CloseStep::Ask, fields.clone());
        Err((cause, fields))
    }

    /// Stop the lane's detached wake turn and every other process the set
    /// still holds, and note a handle that outlived its grace or could not be
    /// read: `true`, with `wake: live` and the cause, and the repeat stops it
    /// again.
    fn wake_held(&self, operation: &mut LaneOperation, observation: &mut Value) -> Result<bool> {
        Ok(
            match operation.stop_wake(self.lane, &|name| self.owns(name))? {
                None => false,
                Some(cause) => {
                    observation["wake"] = json!("live");
                    observation["cause"] = json!(cause);
                    true
                }
            },
        )
    }

    /// The provider's stop of a lane [`provider_stops`] names, asked after a
    /// window lane's exit, then its status read exited within the close
    /// bound, as the close before its transition asks it of every other
    /// hosted lane:
    /// `true` once stopped or skipped, written under `host_stop`; `false`
    /// with the refusal's key under `host_stop` and its fields beside it,
    /// `exit-timeout` or `pane-read-failed` among them, which the repeat
    /// asks again (the provider's stop of a group already ended signals
    /// nothing).
    fn host_stopped(&self, operation: &mut LaneOperation, observation: &mut Value) -> Result<bool> {
        let harness = self.lane.harness.as_deref().unwrap_or_default();
        let bound_pane =
            if self.close_attempt.is_some() || self.ground.is_some_and(CloseGround::merged) {
                match operation.host_capabilities(self.lane) {
                    Ok(caps) => {
                        operation.close_step_answered(CloseStep::Ownership);
                        Some(caps.pane)
                    }
                    Err(cause) => {
                        operation.close_step_failed(
                            CloseStep::Ownership,
                            observation,
                            json!({"host_close": "capabilities-unread", "cause": cause}),
                        );
                        return Ok(false);
                    }
                }
            } else {
                None
            };
        if harness == "copilot" && bound_pane == Some(hosted::PaneKind::Verb) {
            match operation.host_status(self.lane, harness) {
                Ok(hosted::HostStatus::Exited) => {
                    operation.close_step_answered(CloseStep::Stop);
                    observation["host_stop"] = json!("stopped processes=0");
                    return Ok(true);
                }
                Ok(hosted::HostStatus::Running) => {
                    if operation.host_copilot_exit(self.lane)?
                        && matches!(operation.host_exited(self.lane, harness)?, Ok(true))
                    {
                        operation.close_step_answered(CloseStep::Stop);
                        observation["host_stop"] = json!("stopped processes=0");
                        return Ok(true);
                    }
                }
                Err(cause) => {
                    operation.close_step_failed(
                        CloseStep::Stop,
                        observation,
                        json!({"host_stop": "pane-read-failed", "cause": cause}),
                    );
                    return Ok(false);
                }
            }
        }
        // A merge close with neither a local pane nor a provider pane has
        // no exit screen to wait on after the provider confirms the stop.
        let await_exit = bound_pane.is_none_or(|pane| pane == hosted::PaneKind::Verb)
            || self
                .lane
                .launch
                .as_ref()
                .is_some_and(|launch| launch.pane.is_some());
        stop_host_harness(
            operation,
            self.lane,
            harness,
            self.no_landing(),
            await_exit,
            observation,
        )
    }

    /// The close of what remains once every process the close names has
    /// ended: the worktree's validation runs are stopped, whose answer
    /// discharges that obligation, unless a `no-landing` disposition keeps
    /// them, then the set's standing window is closed, then the worktree is
    /// released or kept with its reason, then the obligations are judged. A
    /// validation stop or a handle that did not settle leaves the lane, with
    /// the cause, for a repeated close.
    fn finish(
        &self,
        mut operation: LaneOperation,
        mut observation: Value,
    ) -> Result<EffectOutcome> {
        let finished = self.finish_resources(&mut operation, &mut observation);
        if !matches!(finished, Ok(true)) {
            if let Err(error) = &finished {
                observation["cause"] = json!(error.to_string());
            }
            if restore_power(&mut operation, self.lane, &mut observation)? {
                finished?;
                if observation.get("mail_guard_refusal").is_some() {
                    // No local validations stand for a hosted lane.
                    let _ = operation.stop_validations(self.lane)?;
                    return Ok(operation.settle(Word::Failed, self.observed(observation)));
                }
            }
            return Ok(self.hold(operation, observation));
        }
        let window = operation.engine().close_target_window(self.overseer)?;
        observation["window"] = json!(window.word());
        // The run's diagnostic of the release; the set's discharge word and
        // the lane's `kept` and `kept_mail` are the reading.
        match operation.release_worktree(self.lane)? {
            None => {}
            Some(WorktreeRelease::Gone) => observation["worktree"] = json!("gone"),
            Some(WorktreeRelease::Released { .. }) => observation["worktree"] = json!("released"),
            Some(WorktreeRelease::Kept { .. }) => observation["worktree"] = json!("kept"),
            Some(WorktreeRelease::Held { cause }) => {
                observation["worktree"] = json!("unreadable");
                observation["cause"] = json!(cause);
            }
        }
        // What the branch release leaves holds nothing: a branch it could
        // not delete stays on origin, named.
        let mut unmerged = Vec::new();
        if self.item_ended() {
            match operation.release_branches(self.lane)? {
                Ok(release) if release.deleted.is_empty() && release.kept.is_empty() => {}
                Ok(release) => {
                    let kept: Vec<Value> = release
                        .kept
                        .iter()
                        .map(|k| json!({"branch": k.branch, "tip": k.tip, "cause": k.cause.word()}))
                        .collect();
                    observation["branches"] = json!({"deleted": release.deleted, "kept": kept});
                    unmerged = release
                        .kept
                        .into_iter()
                        .filter(|k| matches!(k.cause, BranchKept::Unmerged))
                        .collect();
                }
                Err(cause) => observation["branches"] = json!({"unread": cause}),
            }
        }
        // After a recorded landing the base checkout follows it; a refusal
        // is noted and holds nothing.
        if self.cycle.is_some() {
            observation["base"] = json!(operation.follow_base());
        }
        let mut outcome = self.judged(operation, observation);
        // Told once, by the run that ends the close.
        if outcome.ended() && !unmerged.is_empty() {
            let posted = self.tell_unmerged(&unmerged);
            outcome.annotate("branches_comment", json!(posted));
        }
        Ok(outcome)
    }

    /// Check the deferred ask before acting, then finish the resource work
    /// that can hold the close before the provider tears down its disk.
    fn finish_resources(
        &self,
        operation: &mut LaneOperation,
        observation: &mut Value,
    ) -> Result<bool> {
        self.progress.carry(observation);
        let asked = if self.mail_guard
            && !self.progress.mail_drained
            && self.progress.close.is_none()
        {
            let mut asked = match operation.failed_launch_close(self.lane) {
                Ok(asked) => asked,
                Err(unread) => {
                    note_mail_guard_refusal(operation, observation, &unread);
                    return Ok(false);
                }
            };
            if let FailedLaunchClose::Ordinary(root) = &asked {
                match operation.close_ask(self.lane, root.as_deref())? {
                    Ok(None) => {}
                    Ok(Some(ask)) => {
                        operation.close_step_failed(
                            CloseStep::Ask,
                            observation,
                            json!({"mail_guard_refusal": "ask-unanswered", "cause": "ask-unanswered", "ask": ask}),
                        );
                        return Ok(false);
                    }
                    Err(Unread::Gone { .. }) => asked = FailedLaunchClose::Absent,
                    Err(unread) => {
                        note_mail_guard_refusal(operation, observation, &unread);
                        return Ok(false);
                    }
                }
            }
            operation.close_step_answered(CloseStep::Ask);
            Some(asked)
        } else {
            None
        };
        // The provider's stop settles before anything of the lane is
        // removed: a stop refused or unanswered leaves the harness running,
        // and a running lane keeps its files for the repeat.
        if self.provider_stops() && !self.host_stopped(operation, observation)? {
            return Ok(false);
        }
        if !self.no_landing()
            && let Err(cause) = operation.stop_validations(self.lane)?
        {
            observation["validate"] = json!("stop-failed");
            observation["cause"] = json!(cause);
            return Ok(false);
        }
        // The close-out and worktree release can carry the mailbox into
        // the main checkout. The lane's credential must leave first.
        remove_local_grant_files(
            operation,
            self.settings,
            self.fleet,
            self.lane,
            self.launches,
            observation,
        )?;
        // The item's files leave before the provider's close, so a close
        // that stops past this point repeats whole, the removal included.
        let ends_item = self.ground.is_some_and(CloseGround::ends_item);
        let delivered = self
            .cycle
            .and_then(|cycle| cycle["commit"].as_str())
            .filter(|sha| {
                !self.no_landing()
                    && !self
                        .close_attempt
                        .and_then(crate::state::CloseAttempt::merge_recovery)
                        .unwrap_or(false)
                    && sha.len() == 40
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
            });
        if ends_item || delivered.is_some() {
            match operation.close_out_files(self.lane, ends_item, delivered)? {
                Ok(archive) if ends_item => {
                    observation["item_files"] = json!("removed");
                    if let Some(archive) = archive {
                        observation["archive"] = json!(archive.display().to_string());
                    }
                }
                Ok(_) => {}
                Err(cause) => {
                    observation["item_files"] = json!("failed");
                    observation["cause"] = json!(cause);
                    return Ok(false);
                }
            }
        }
        if !provider_closes(self.ground, self.lane) || self.progress.close.is_some() {
            return Ok(true);
        }
        let asked = match asked {
            Some(asked) => asked,
            None => match operation.failed_launch_close(self.lane) {
                Ok(asked) => asked,
                Err(unread) => {
                    note_mail_unread(operation, observation, &unread);
                    return Ok(false);
                }
            },
        };
        let merged = self.merged(operation, observation);
        let landed = self.current_attempt_landed();
        hosted_teardown(operation, self.lane, asked, observation, merged, landed)
    }

    /// Whether the close also releases the item's pushed branches.
    fn item_ended(&self) -> bool {
        CloseKind::of(self.ground) == CloseKind::Full
            && (self.ground.is_some_and(CloseGround::ends_item)
                || self.current_attempt_landed()
                || self.held_named_cycle())
    }

    /// A named delivery's admitted cycle permits the existing containment
    /// check for origin branches. Provider teardown requires attempt proof.
    fn held_named_cycle(&self) -> bool {
        let Some(held) = self
            .held_delivery
            .filter(|held| held.proof.named == Some(true))
        else {
            return false;
        };
        self.cycle.is_some_and(|cycle| {
            crate::state::DeliveryKey::cycle(cycle, Some(&held.proof.key.repo)).as_ref()
                == Some(&held.proof.key)
        })
    }

    /// The one comment on a Linear item naming each branch the close kept
    /// because the base lacks its work, and its tip: the poster's word, or
    /// `unposted tracker=T` for an item the Linear CLI does not hold.
    fn tell_unmerged(&self, kept: &[KeptBranch]) -> String {
        let tracker = self.lane.tracker.as_deref().filter(|t| !t.is_empty());
        let linear = match tracker {
            Some(tracker) => tracker == "linear",
            None => !self.item.starts_with("issue-"),
        };
        if !linear {
            return format!("unposted tracker={}", tracker.unwrap_or("github"));
        }
        let mut text = String::from(
            "The lane close kept these origin branches because the base branch lacks their work. Merge or delete each one by hand.\n\n",
        );
        for k in kept {
            text.push_str(&format!("- `{}` at `{}`\n", k.branch, k.tip));
        }
        crate::ops::boxes::post(self.settings, self.item, &text).to_owned()
    }

    /// The pane route: the set's standing pane present is stopped by the
    /// harness identity read in its foreground now, by that identity's own
    /// stop, or closed alone when no harness holds it. `stale` is the recorded
    /// identity this run read stale, counted one reading towards the stale
    /// count where the pane is read, never on a pane the host did not answer
    /// for. A `no-landing` disposition stops only the attempt's recorded
    /// identity. A route entered after a signal holds instead of refusing.
    fn by_pane(
        &self,
        mut operation: LaneOperation,
        stale: Option<&Identity>,
        mut observation: Value,
    ) -> Result<EffectOutcome> {
        let count = |operation: &mut LaneOperation, observation: &mut Value| -> Result<()> {
            if let Some(id) = stale {
                operation.engine().count_stale(id, observation)?;
            }
            Ok(())
        };
        let pane = match operation.engine().observe_target_pane(self.overseer)? {
            // No addressable pane stands: the wake and validation runs are
            // what remains to end.
            None => {
                local_writer_ended(&mut operation, self.lane);
                observation["observed"] = json!("unrecorded");
                count(&mut operation, &mut observation)?;
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                return self.finish(operation, observation);
            }
            Some(Observed::Gone { cause }) => {
                local_writer_ended(&mut operation, self.lane);
                observation["observed"] = json!("gone");
                observation["cause"] = json!(cause);
                count(&mut operation, &mut observation)?;
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                return self.finish(operation, observation);
            }
            // A recorded pane the host did not answer for is a handle still
            // held: nothing confirms on it, and no reading is counted.
            Some(Observed::Unobservable { cause }) => {
                observation["observed"] = json!("unobservable");
                observation["cause"] = json!(cause);
                return Ok(self.hold(operation, observation));
            }
            Some(Observed::Present(pane)) => pane,
        };
        let pane_pid = match operation.engine().pane_pid(pane.key())? {
            Reading::Live(pid) => pid,
            // The pane went between the two reads.
            Reading::Gone => {
                local_writer_ended(&mut operation, self.lane);
                observation["observed"] = json!("gone");
                count(&mut operation, &mut observation)?;
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                return self.finish(operation, observation);
            }
            // tmux proved the pane's process ended. The pane still stands
            // and must be discharged by the exact close in finish.
            Reading::Unreadable { cause: PANE_DEAD } => {
                local_writer_ended(&mut operation, self.lane);
                observation["observed"] = json!("dead");
                count(&mut operation, &mut observation)?;
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                observation["stop"] = json!("window-only");
                return self.finish(operation, observation);
            }
            Reading::Unreadable { cause } => {
                observation["observed"] = json!("unobservable");
                observation["cause"] = json!(cause);
                return Ok(self.hold(operation, observation));
            }
        };
        count(&mut operation, &mut observation)?;
        // The identity read in the pane is an obligation from here, written
        // before anything is done with it.
        let foreground =
            operation
                .engine()
                .foreground_of(pane_pid, &|name| self.owns(name), None)?;
        observation["process"] = serde_json::to_value(&foreground.reading).unwrap_or(Value::Null);
        match foreground.reading {
            ProcessReading::Harness { identity } => {
                if self.no_landing() {
                    return Ok(self.refuse_or_hold(operation, "identity-unrecorded", observation));
                }
                if let Err((cause, fields)) = self.no_ask(&mut operation) {
                    observation
                        .as_object_mut()
                        .expect("close observation is an object")
                        .extend(
                            fields
                                .as_object()
                                .expect("ask failure fields are an object")
                                .clone(),
                        );
                    return Ok(self.refuse_or_hold(operation, cause, observation));
                }
                if self.harness() == Some(Harness::Copilot) {
                    operation.engine().copilot_exit(&pane)?;
                }
                observation["stop"] = json!("pane-foreground");
                let Some(token) = operation.engine_ref().standing_process(&identity) else {
                    return Ok(self.hold(operation, observation));
                };
                let stop = operation
                    .engine()
                    .stop_process(token, &|name| self.owns(name))?;
                let ended = matches!(stop.answer(), Stop::Stopped { .. } | Stop::AlreadyGone);
                match stop.answer() {
                    Stop::Stopped { .. } | Stop::AlreadyGone => {}
                    Stop::IdentityStale => observation["result"] = json!("identity-stale"),
                    Stop::Timeout { pid } => observation["timeout_pid"] = json!(pid),
                    Stop::Unreadable { pid, cause, .. } => {
                        observation["result"] = json!("identity-unreadable");
                        observation["unread_pid"] = json!(pid);
                        observation["cause"] = json!(cause);
                    }
                }
                if !ended {
                    return Ok(self.hold(operation, observation));
                }
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                self.finish(operation, observation)
            }
            // No harness holds the pane: the window is closed alone.
            ProcessReading::ShellsOnly
            | ProcessReading::HarnessUp
            | ProcessReading::ForegroundShell { .. }
            | ProcessReading::ForegroundOther { .. } => {
                local_writer_ended(&mut operation, self.lane);
                if self.wake_held(&mut operation, &mut observation)? {
                    return Ok(self.hold(operation, observation));
                }
                observation["stop"] = json!("window-only");
                self.finish(operation, observation)
            }
            // Who holds the pane could not be read: nothing is stopped and
            // nothing closed on a reading that is not one.
            ProcessReading::Unread { cause } => {
                observation["stop"] = json!("none");
                observation["cause"] = json!(cause);
                Ok(self.hold(operation, observation))
            }
        }
    }
}

/// Whether the close's effect asks the provider's stop: a lane that exits
/// in its window ([`Lane::exits_in_window`]), on any ground but a
/// host-absent close, which has no host to ask. A hosted `ended` close also
/// stops through the effect, a viewer's and any other lane's alike, since
/// no stop on this machine reaches a harness its sandbox runs; a merge
/// close asks it after the transition binds the proven attempt.
/// A hosted viewer's no-landing close stops the harness its window never
/// ran, leaving the sandbox standing. Its terminal close stops that harness
/// too, since no stop on this machine reaches it and a provider may refuse
/// to close a sandbox whose harness runs (`close-harness-running`), unless
/// the lane is parked: its park already stopped the harness and the sandbox.
pub(super) fn provider_stops(ground: Option<&CloseGround>, lane: &Lane) -> bool {
    let viewer = lane.viewer()
        && lane.provider_hosted()
        && match ground {
            Some(CloseGround::NoLanding { .. }) => true,
            Some(CloseGround::Terminal { .. }) => lane.status != LaneStatus::Parked,
            _ => false,
        };
    let ended = lane.provider_hosted() && matches!(ground, Some(CloseGround::Ended { .. }));
    (lane.exits_in_window() || viewer || ended) && !ground.is_some_and(CloseGround::host_absent)
}

/// Whether the close's effect needs a hosted viewer's harness read gone
/// before it acts: a close with no stated ground, which the op admits on a
/// viewer's lane with no identity to read, while the provider's close it
/// asks would end a live harness and its sandbox.
fn provider_reads_gone(ground: Option<&CloseGround>, lane: &Lane) -> bool {
    lane.viewer() && lane.provider_hosted() && matches!(ground, Some(CloseGround::Exited))
}

/// Whether the provider's close ends the lane's sandbox on `ground`: a
/// hosted lane's close on any ground but `no-landing`, which keeps it, and
/// a host-absent close, which has none to close.
fn provider_closes(ground: Option<&CloseGround>, lane: &Lane) -> bool {
    lane.provider_hosted()
        && !matches!(ground, Some(CloseGround::NoLanding { .. }))
        && !ground.is_some_and(CloseGround::host_absent)
}

/// Whether a cycle object carries a delivery: a merged pull request, or a
/// direct push whose merged stamp was read.
fn cycle_merged(cycle: &Value) -> bool {
    cycle.get("pr").is_some_and(Value::is_number)
        || (cycle
            .get("commit")
            .and_then(Value::as_str)
            .is_some_and(|c| !c.is_empty())
            && cycle
                .pointer("/stamps/merged")
                .and_then(Value::as_str)
                .is_some_and(|m| !m.is_empty()))
}

/// A resumed row can keep a delivery from an earlier session.
pub(super) fn attempt_landed(lane: &Lane, cycle: &Value) -> bool {
    attempt_start(lane)
        .zip(merge_epoch(cycle))
        .is_some_and(|(start, end)| end >= start)
}

fn attempt_start(lane: &Lane) -> Option<u64> {
    lane.session_since
        .as_deref()
        .or(lane.launched_at.as_deref())
        .and_then(agent_runtime::clock::epoch_secs)
}

pub(super) fn merge_epoch(cycle: &Value) -> Option<u64> {
    if !cycle_merged(cycle) {
        return None;
    }
    cycle
        .pointer("/stamps/merged")
        .and_then(Value::as_str)
        .and_then(agent_runtime::clock::epoch_secs)
}

/// `observation` with the pane the set records under the harness role.
fn with_pane(operation: &LaneOperation, mut observation: Value) -> Value {
    observation["pane"] = json!(operation.engine_ref().harness_pane_id());
    observation
}

/// A moved lane: before any signal the close refuses
/// `lane-moved` with no effect; after one it retries on the recorded set
/// alone, every standing process stopped by its own token and the set's own
/// pane closed by its full key, the worktree and its validation runs released
/// to the session that now holds the lane, then settles by
/// that set. The processes a stop may signal below a recorded root are
/// named by the harness kind the set recorded at its bootstrap, never by
/// the harness the relaunched session runs. Nothing
/// the lane names now is read or acted on. A handle still standing holds
/// the intent with `stop: pending`, so the repeat retries again.
fn moved_lane(
    run: &Run,
    mut operation: LaneOperation,
    overseer: Option<&Overseer>,
    mut observation: Value,
) -> Result<EffectOutcome> {
    observation["lane"] = json!("moved");
    if !operation.engine_ref().signalled() {
        return Ok(operation.refuse("lane-moved", observation));
    }
    let target = operation
        .engine_ref()
        .recorded_harness()
        .map(|h| Target::new(&run.settings.engine.harness_binaries, h))
        .transpose()?;
    let owns = |name: &str| target.as_ref().is_some_and(|t| t.owns(name));
    operation.engine().read_standing(overseer)?;
    operation.release_validation_moved()?;
    operation.release_worktree_moved()?;
    if let Some(cause) = operation.engine().stop_standing_processes(&owns, None)? {
        observation["cause"] = json!(cause);
    }
    operation.engine().close_standing_panes(overseer)?;
    let mut outcome = operation.settle(Word::Confirmed, observation);
    if !outcome.ended() {
        outcome.annotate("stop", json!("pending"));
    }
    Ok(outcome)
}

/// Stop the provider harness and read its exit. The Done route requires
/// exact exit proof, so an unowned or removed worktree answer cannot pass.
fn stop_host_harness(
    operation: &mut LaneOperation,
    lane: &Lane,
    harness: &str,
    require_stop: bool,
    await_exit: bool,
    observation: &mut Value,
) -> Result<bool> {
    let answer = operation.host_stop(lane, harness)?;
    let processes = match read_stop(answer, require_stop) {
        StopRead::Stopped(processes) => processes,
        StopRead::Skipped(cause) => {
            operation.close_step_answered(CloseStep::Stop);
            observation["host_stop"] = json!(format!(
                "stop-skipped item={} harness={harness} cause={cause}",
                lane.item
            ));
            return Ok(true);
        }
        StopRead::Refused(key, fields) => {
            let mut refusal = json!({"host_stop": key});
            for (name, value) in fields {
                refusal[name] = json!(value);
            }
            operation.close_step_failed(CloseStep::Stop, observation, refusal);
            return Ok(false);
        }
    };
    let exited = if await_exit {
        operation.host_exited(lane, harness)?
    } else {
        Ok(true)
    };
    match exited {
        Ok(true) => {
            operation.close_step_answered(CloseStep::Stop);
            observation["host_stop"] = json!(format!("stopped processes={processes}"));
            Ok(true)
        }
        Ok(false) => {
            operation.close_step_failed(CloseStep::Stop, observation, json!({"host_stop": "exit-timeout", "processes": processes, "cause": "exit-timeout"}));
            Ok(false)
        }
        Err(cause) => {
            operation.close_step_failed(
                CloseStep::Stop,
                observation,
                json!({"host_stop": "pane-read-failed", "cause": cause}),
            );
            Ok(false)
        }
    }
}

fn reconcile_observation(item: &str, mut observation: Value) -> Value {
    observation["reconcile"] = json!("close");
    observation["item"] = json!(item);
    observation
}

/// The close cells of the reconcile matrix. The durable set the close
/// recorded is read by its own keys, not rebuilt: a validation stop or a wake
/// turn it owes stands until the repeated close answers it. A recorded
/// identity live is a stop still owed, `unconfirmed` with `stop: pending`
/// built from the standing `Process`; one read gone confirms when the
/// recorded pane is gone with it or none stands; a live pid under another
/// start is an identity change, confirmed on the second independent reading
/// where no pane stands. A recorded pane present is `unconfirmed`, which a
/// repeated close closes through the pane route. A reconcile of a lane that
/// still holds its set stops and closes nothing. Hosted absence answers
/// teardown, but only a foreground close can finish delivery. A lane moved under
/// the intent retries on the recorded set alone, stopping its standing
/// processes by token and closing its own panes.
pub(super) fn reconcile_close(
    run: &Run,
    queued: &Intent,
    by: ReconcileBy,
    observed: &mut Option<hosted::ListedSandbox>,
) -> Result<EffectOutcome> {
    let LaneIntentSnapshot {
        lane,
        intent,
        fleet_log,
        overseer,
        ..
    } = lane_snapshot_for_intent(run.engine.path, &queued.id)?;
    let intent = &intent;
    let item = &intent.target;
    let members = LaneMembers::of(run.engine.path, intent)?;
    if let Some(target) = members.close.as_ref().and_then(CloseGround::done_sandbox) {
        let listings = match by {
            ReconcileBy::Fleet(listings) => Some(listings),
            ReconcileBy::WatchResume(_) | ReconcileBy::Close => None,
        };
        return reconcile_done(run, intent, &lane, target, listings, observed);
    }
    let overseer = overseer.as_ref();
    let mut operation = LaneOperation::open_close(run, intent, &lane)?;
    let progress = close_progress(&members, intent);
    let ground = members.close.as_ref();
    let closes_sandbox = provider_closes(ground, &lane);
    // A resume naming another intent, or one no longer waiting for the
    // watch, takes no handoff: it is a repeated close like any other.
    let by = match by {
        ReconcileBy::WatchResume(id) if super::close_resumes(intent, Some(id)) => {
            ReconcileBy::WatchResume(id)
        }
        ReconcileBy::WatchResume(_) | ReconcileBy::Close => ReconcileBy::Close,
        ReconcileBy::Fleet(listings) => ReconcileBy::Fleet(listings),
    };
    // With no recorded handle, only the fleet listing or its recorded
    // handoff can settle hosted teardown.
    let teardown_judged = closes_sandbox && !matches!(by, ReconcileBy::Close);
    let hold = |operation: LaneOperation, mut observation: Value| {
        progress.carry(&mut observation);
        operation.hold(reconcile_observation(item, observation))
    };
    // Every standing handle is read by its own key first: a wake the lane's
    // writer replaced, or a replacement foreground whose pane is gone, is read
    // here whatever the lane record names now.
    operation.engine().read_standing(overseer)?;
    if operation.lane_moved(&lane)
        || members.close_attempt.as_ref().is_some_and(|proof| {
            !proof.matches(&lane, crate::ops::cycle::phase_window(&lane, &fleet_log))
        })
    {
        return moved_lane(
            run,
            operation,
            overseer,
            reconcile_observation(item, json!({})),
        );
    }
    if members.checklist_pending == Some(true) {
        return Ok(hold(operation, json!({"cause": "close-checklist-pending"})));
    }
    if let Err(cause) = members.delivery_key(lane.repo.as_deref()) {
        return Ok(hold(operation, json!({"cause": cause})));
    }
    if operation.owes_mail_power() {
        return Ok(hold(operation, json!({"close_out": "owed"})));
    }
    if members.checklist_pending == Some(false)
        && CloseKind::of(members.close.as_ref()) == CloseKind::Full
        && LaneObligationRecord::of(run.engine.path, intent)?.is_none_or(|record| {
            !record.standing.contains(&LaneObligation::Validation)
                && !record
                    .discharged
                    .iter()
                    .any(|entry| entry.obligation == LaneObligation::Validation)
        })
    {
        // The checklist's admission can leave a standing old pane or process
        // record. The first resource pass still owns acquiring the close's
        // validation and worktree obligations.
        return Ok(hold(operation, json!({"close_out": "owed"})));
    }
    // The set's recorded pane as it stands, written on the observation; a
    // pane gone or none stands is what the close judges beside the recorded
    // process's end, a pane present or unobservable settles nothing here.
    let pane = |operation: &mut LaneOperation, observation: &mut Value| -> Result<bool> {
        let (word, cause, judged) = match operation.engine().observe_target_pane(overseer)? {
            None => ("unrecorded", None, true),
            Some(Observed::Gone { cause }) => {
                local_writer_ended(operation, &lane);
                ("gone", Some(cause), true)
            }
            Some(Observed::Present(_)) => ("present", None, false),
            Some(Observed::Unobservable { cause }) => ("unobservable", Some(cause), false),
        };
        observation["pane"] = json!(word);
        observation["observed"] = json!(word);
        observation["cause"] = json!(cause);
        Ok(judged)
    };
    // The close judged once what stands beside the process and the pane is
    // read: a validation stop owed holds; the wake is read through the one
    // identity reader and discharged where gone. Absence can settle provider
    // teardown, but not the terminal close's item files or a stop that keeps
    // the sandbox.
    let settled = |mut operation: LaneOperation, mut observation: Value| -> Result<EffectOutcome> {
        if operation.owes_validation() {
            observation["validate"] = json!("stop-failed");
            observation["cause"] = json!("validation-stop-owed");
            return Ok(hold(operation, observation));
        }
        match operation.read_wake(&lane)? {
            None | Some(Reading::Gone) => {}
            Some(Reading::Live(_)) => {
                observation["wake"] = json!("live");
                return Ok(hold(operation, observation));
            }
            Some(Reading::Unreadable { cause }) => {
                observation["wake"] = json!("unreadable");
                observation["cause"] = json!(cause);
                return Ok(hold(operation, observation));
            }
        }
        if ground.is_some_and(CloseGround::ends_item)
            || (!closes_sandbox && provider_stops(ground, &lane))
        {
            observation["close_out"] = json!("owed");
            return Ok(hold(operation, observation));
        }
        if closes_sandbox {
            let owing = || -> Result<bool> {
                let recorded = read_intent(run.engine.path, &intent.id)?;
                Ok(recorded
                    .obligations
                    .as_ref()
                    .is_none_or(|set| !set.standing.is_empty())
                    || LaneObligationRecord::of(run.engine.path, &recorded)?
                        .is_some_and(|set| !set.standing.is_empty()))
            };
            match by {
                ReconcileBy::Close => {
                    observation["close_out"] = json!("owed");
                }
                ReconcileBy::Fleet(listings) => {
                    if !matches!(
                        observe_sandbox_listing(run, &mut operation, &lane, Some(listings)),
                        Ok(None)
                    ) {
                        observation["close_out"] = json!("owed");
                    } else if owing()? {
                        observation["stop"] = json!("pending");
                    } else {
                        observation["close_out"] = json!(super::CLOSE_WAITS_FOR_WATCH);
                    }
                }
                ReconcileBy::WatchResume(_) => {
                    if owing()? {
                        observation["stop"] = json!("pending");
                    }
                    // The normal stop effect consumes the receipt without
                    // asking the provider to close again.
                    hosted_absent(&mut operation, &lane, &mut observation);
                    observation["close_out"] = json!(super::CLOSE_PROVIDER_ABSENT);
                }
            }
            return Ok(hold(operation, observation));
        }
        let launches = launch_intents_of(run.engine.path, item)?;
        remove_local_grant_files(
            &mut operation,
            run.settings,
            run.engine.path,
            &lane,
            &launches,
            &mut observation,
        )?;
        let mut outcome =
            operation.settle(Word::Confirmed, reconcile_observation(item, observation));
        if !outcome.ended() {
            outcome.annotate("stop", json!("pending"));
        }
        Ok(outcome)
    };
    // The harness is the set's, by role, never the lane's launch record.
    match operation.engine_ref().harness_identity() {
        None => {
            let mut observation = json!({"identity": "none"});
            let judged = pane(&mut operation, &mut observation)?;
            if judged
                && (teardown_judged
                    || observation["pane"] != "unrecorded"
                    || !operation.recorded_nothing())
            {
                settled(operation, observation)
            } else {
                Ok(hold(operation, observation))
            }
        }
        Some(id) => match operation.engine().read_process(&id)? {
            ProcessRead::Live => Ok(hold(operation, json!({"stop": "pending"}))),
            ProcessRead::Unreadable { cause } => Ok(hold(
                operation,
                json!({"identity": "unreadable", "cause": cause}),
            )),
            // The recorded process ended: confirmed gone when the pid holds
            // nothing, a reused pid when it holds another process.
            ProcessRead::Gone => {
                local_writer_ended(&mut operation, &lane);
                let mut observation = json!({"identity": "gone"});
                if pane(&mut operation, &mut observation)? {
                    settled(operation, observation)
                } else {
                    Ok(hold(operation, observation))
                }
            }
            ProcessRead::Stale { other } => {
                local_writer_ended(&mut operation, &lane);
                let mut observation = json!({
                    "identity": "stale",
                    "observed_start": other.start,
                });
                // A present pane is the repeated close's route; a pane gone or
                // none stands is one reading towards the stale count, never a
                // confirm alone; a recorded pane the host did not answer for
                // is a handle still held.
                if pane(&mut operation, &mut observation)? {
                    operation.engine().count_stale(&id, &mut observation)?;
                    settled(operation, observation)
                } else {
                    Ok(hold(operation, observation))
                }
            }
        },
    }
}
