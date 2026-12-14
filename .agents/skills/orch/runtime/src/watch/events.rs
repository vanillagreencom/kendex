//! The event log the controller session follows: typed events rendered to
//! the `EVENT` line grammar a follower parses, byte for byte, and
//! appended, one line each, to the log beside the fleet state. A line's
//! number is its position in the file, which is what a handoff names and
//! what `watch log --since` reads from.
//!
//! The log is appended and synced before the baseline row the event moves
//! is written (`watch::commit`), so a crash between the two leaves the line
//! on disk and the row where it was: the duty finds the same news on its
//! next run and prints the line again, and no event is ever lost.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::record::{self, Locking};
use serde::Serialize;

use super::ended::{Stop, Wait};
use crate::error::{Error, Result, WatchError};
use crate::schedule::Duty;
use crate::state::LaneStatus;
use agent_runtime::settings::Succession;

/// Why a runner took a standing claim over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    /// The claim's identity read gone: a dead pid, or its pid reused by a
    /// process with another start.
    Gone,
}

impl Takeover {
    fn word(self) -> &'static str {
        match self {
            Takeover::Gone => "gone",
        }
    }
}

/// Which reading of the overseer's own session an `overseer-*` line reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverseerCase {
    Dead,
    Walled,
    Reserve,
}

impl OverseerCase {
    fn word(self) -> &'static str {
        match self {
            OverseerCase::Dead => "dead",
            OverseerCase::Walled => "walled",
            OverseerCase::Reserve => "reserve",
        }
    }
}

pub(super) const ACCOUNT_RESET_STEP: &str = "account-reset";

/// One line of the log. Every field is one word: an item key, a lane name,
/// a count, a stamp; the grammar has no quoting, and a follower parses each
/// variant's shape. A line whose tail is free-form carries the tail as one
/// string field, and a line whose whole body its duty composes
/// (`usage-limit*`, `report-due`, `tracker-quota`) carries that body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The one periodic line.
    Heartbeat {
        loops: u32,
        interval: Duration,
        since: Option<String>,
    },
    /// Heads the launch verdicts from a read at a scheduled account reset.
    AccountReset {
        at: u64,
    },
    /// A detached job whose completion the launching overseer follows.
    JobEnded {
        name: String,
        unit: Option<String>,
        exit: i32,
        run_dir: PathBuf,
    },
    /// A claim taken over, naming the identity it read;
    /// `start` is `None` on a record that carries no start, rendered `none`.
    WatchTakenOver {
        pid: u32,
        start: Option<String>,
        reason: Takeover,
    },
    /// The runner replaced its program in place, from the program keyed
    /// `from` to the one its checkout's sources key `to`, keeping its claim
    /// and its log (`watch::program`).
    WatchReplaced {
        from: String,
        to: String,
    },
    /// The checkout's sources key `checkout`, not the running `program`,
    /// and the runner cannot replace itself, `cause` why; printed once per
    /// checkout key.
    WatchStale {
        program: String,
        checkout: String,
        cause: String,
    },
    /// A duty's body failed `count` times in a row; the run goes on
    /// (`watch::Thread`).
    WatchStepFailed {
        step: Duty,
        count: u64,
    },
    AccountResetFailed {
        count: u64,
    },
    /// The reconcile duty could not complete or mark an
    /// open intent, `refusal` the refusal's key; printed when the key
    /// changes, as `main-workflow-absent` is.
    ReconcileRefused {
        intent: String,
        refusal: String,
    },
    /// An owed notice was sent and the store refused
    /// its mark, `cause` the refusal's key.
    NoticeUnmarked {
        intent: String,
        cause: String,
    },
    /// A session send recorded
    /// owed on the lane `item` that no kept receipt settles, `cause` the
    /// settle's word; printed when the cause is new or changed, as
    /// `reconcile-refused` is.
    DirectiveSendUnsettled {
        item: String,
        cause: String,
    },
    LaneClosed {
        item: String,
    },
    /// A lane whose harness ended while no read says its item ended, said on
    /// each heartbeat (`watch::ended`), with the provider's stop of its
    /// sandbox where one ended its current session; ` tracker=unread` where
    /// no tracker read answered for the item.
    LaneEnded {
        item: String,
        lane: LaneStatus,
        waits: Wait,
        stop: Option<Stop>,
        tracker_read: bool,
    },
    LaneCloseRefused {
        item: String,
    },
    /// The park a stopped record owes, asked again;
    /// `result` is `parked`, or the refusal's key with its fields, printed
    /// when it changes.
    ParkOwed {
        item: String,
        result: String,
    },
    Triage {
        id: String,
    },
    Handoff {
        item: String,
    },
    WindowGone {
        lane: String,
    },
    LaneExited {
        lane: String,
    },
    DirectiveRead {
        item: String,
        id: String,
    },
    /// `age` in seconds.
    DirectiveUnread {
        item: String,
        id: String,
        age: u64,
    },
    /// A lane that never started its workflow: `age` is seconds since its
    /// `running_at`, or since its attempt's start (`session_since`, else
    /// `launched_at`) for a lane left `preparing` after its launch ended.
    StartStalled {
        item: String,
        age: u64,
    },
    /// A lead or lane read idle with unread mail, which
    /// the wake duty delivers to; `lane` is the item key, or `overseer`.
    IdleUnread {
        lane: String,
    },
    // The wake duty's own lines; `resume` is the cause of the resume the
    // wake typed (`usage-limit`), none for a mail wake.
    /// The wake's line confirmed by
    /// a new user turn in its bound session file or a hosted prompt digest.
    WakeDelivered {
        target: String,
        resume: Option<String>,
    },
    /// No matching receipt confirms the wake's line,
    /// `cause` the verb's word (`turn-pending`, `pane-gone`,
    /// `pane-unreadable`), or the hosted rows read's `rows-host-unread`;
    /// nothing is typed again for that unread state.
    WakeUnconfirmed {
        target: String,
        cause: String,
        resume: Option<String>,
    },
    /// The target read idle with
    /// unread mail and no confirmable route for its harness; nothing typed.
    WakeLimit {
        target: String,
        harness: String,
        cause: String,
        resume: Option<String>,
    },
    LaneReady {
        item: String,
    },
    /// `age` in seconds, printed with its unit; `reason` is
    /// `relaunch-pending` on a relaunch.
    LanePrepareStuck {
        item: String,
        age: u64,
        log: String,
        reason: Option<String>,
    },
    /// `exit` is a relaunch's exit status, on a relaunch.
    LanePrepareFailed {
        item: String,
        reason: String,
        exit: Option<i32>,
        log: String,
    },
    ParkedMerged {
        item: String,
        pr: String,
        repo: String,
    },
    ParkedClosed {
        item: String,
        pr: String,
        repo: String,
    },
    /// The hit line as the search composed it.
    Merged {
        line: String,
    },
    MainWorkflowAbsent {
        repo: String,
        workflow: String,
        cause: String,
    },
    /// `range`, a push run's alone: its head and the head of the last green
    /// push run before it, `none` where the watch knows of none, so the
    /// merges between the two are the ones that can have turned it red.
    MainPushFailing {
        repo: String,
        workflow: String,
        event: String,
        run: String,
        range: Option<(String, String)>,
        jobs: String,
        cause: String,
    },
    /// The workflow is fixed, `warnings` the JSON
    /// array text.
    MainPushBudget {
        repo: String,
        run: String,
        warnings: String,
    },
    /// `runs=2` is fixed.
    RefreshFailing {
        repo: String,
        last: String,
        since: String,
        report: String,
        cause: String,
    },
    /// `age` in seconds, `state` the cloud lane's `finished` or
    /// `out-of-credit` where its pull request or account read one.
    LaneStalled {
        item: String,
        age: u64,
        state: Option<String>,
    },
    // The hosted readings' lines.
    /// A stalled cloud lane the watch closed once its directive stood
    /// unanswered past the bound,
    /// `directive_age` the seconds since that directive was sent.
    CloudStallClosed {
        item: String,
        directive_age: u64,
    },
    OwnerAskResolved {
        re: String,
        by: String,
        id: String,
    },
    OwnerAskClosed {
        re: String,
        by: String,
    },
    /// A tracker effect the mailbox could not confirm for the owner ask.
    OwnerAskUnmarked {
        ask: String,
        issue: String,
        step: String,
        cause: String,
    },
    /// The owner's tracker answers did not read, `cause` the read's word:
    /// owner comments may not have reached the mailbox, and no due tracker
    /// ask closed. Said once per standing cause: the cause is kept as the
    /// watch's `owner-tracker-unread` row, a changed cause is said again,
    /// and a whole read clears the row with no line.
    OwnerTrackerUnread {
        cause: String,
    },
    OwnerNote {
        id: String,
    },
    /// Text a program wrote into the overseer's box, `source` the program or
    /// origin it names: data, never an owner's instruction.
    DataNote {
        id: String,
        source: String,
    },
    /// The repository with its `overseer:` prefix
    /// dropped, and `re=` where the note answers something.
    PeerNote {
        repository: String,
        id: String,
        kind: String,
        re: Option<String>,
    },
    LaneQuestion {
        item: String,
        id: String,
    },
    LaneNotice {
        item: String,
        id: String,
    },
    OverseerMark {
        pane: String,
        kind: String,
        value: String,
        mark: String,
        succession: Succession,
    },
    /// `age` in seconds.
    OverseerContextStale {
        pane: String,
        age: u64,
    },
    OverseerContextUnmeasured {
        pane: String,
        gap: String,
    },
    /// The watch's GitHub sign-in was refused and the
    /// credential ladder renewed none, `cause` the renewal's word.
    GitHubAuthFailed {
        cause: String,
    },
    /// `overseer-dead`, `overseer-walled` or
    /// `overseer-reserve`, with `cause=` only on a death the watch read the
    /// cause of (`memory-cap`), and `record=` only on a death judged with no
    /// recorded line (`none`, or `<generation>:<pane>`).
    OverseerSession {
        case: OverseerCase,
        pane: String,
        window: String,
        passes: u32,
        succession: Succession,
        source: String,
        cause: Option<&'static str>,
        record: Option<String>,
    },
    LaneRelaunched {
        item: String,
        lane: String,
        from: String,
    },
    /// `note` the Copilot session note where one
    /// stands.
    LaneAsking {
        lane: String,
        note: Option<String>,
    },
    ModelCapacity {
        lane: String,
    },
    /// `note` as for `lane-asking`, or
    /// `cause=<word>` where the lane's own Stop row named a stop reason
    /// that is not the harness's ordinary end.
    IdleAfterReturn {
        lane: String,
        note: Option<String>,
    },
    /// `fields` is the roster's own field text,
    /// `change` the comma-joined kinds.
    Account {
        fields: String,
        change: String,
        was_status: String,
        was_verdict: String,
    },
    /// `row` is `boxes=0`, or the due row.
    VerifyingDeadline {
        id: String,
        row: String,
    },
    /// A Verifying item whose checklist cannot be judged: an open
    /// branch-provable box or invalid post-merge metadata.
    VerifyingInvalid {
        id: String,
    },
    /// A GitHub item an outside author wrote, `<repo>#<n>`, which the
    /// watch neither judges nor writes.
    VerifyingUnjudged {
        id: String,
    },
    // The observation duty's lines.
    /// `usage-limit` or `usage-limit-passed`, then the body composed from
    /// its optional parts, the lane, the
    /// claimed account, `resets=` and `wall_kind=auth`, as one line.
    UsageLimit {
        passed: bool,
        line: String,
    },
    /// A window of the fleet
    /// session that no lane record, controller record, open intent or
    /// receipt names, reported and never adopted or closed.
    StrayWindow {
        pane: String,
        window: String,
        server: u64,
        name: String,
    },
    /// A lane whose pane, process or
    /// screen could not be read this pass, with the reader's cause; never
    /// `window-gone` or `lane-exited`.
    LaneUnreadable {
        lane: String,
        cause: String,
    },
    LaneSettingsLapse {
        path: PathBuf,
        unread: bool,
        lanes: Vec<String>,
    },
    /// One line of a pane tail or a banner window under a lane or overseer
    /// line: the text itself, unindented; one variant per physical line.
    Tail(String),
    // The mail duty's lines.
    /// One line of a message's payload
    /// under its `lane-question`, `lane-notice`, `owner-note`, `data-note`,
    /// `owner-ask-resolved` or `peer-note` line (the text, line by line,
    /// then `options: a, b`), indented two spaces so only a watch record
    /// begins with `EVENT`. One variant per physical line, since the
    /// follow numbers lines.
    Payload {
        line: String,
    },
    // The tracker and GitHub read duty's lines.
    /// The tracker's quota refusal, the one limit event, its body composed
    /// from the receipt: `tracker-quota status=<future|elapsed|
    /// missing|invalid> reset=<ISO|unavailable> limit=<requests|complexity|
    /// endpoint|unknown>`.
    TrackerQuota {
        line: String,
    },
    // The local-lane readings' lines.
    /// A running or parked lane past the
    /// age bound, once per age interval; each count is a number or
    /// `unread`, `stage` the status file's `Step` line, `parked`, `unread`
    /// or `none`.
    LaneLong {
        item: String,
        age: u64,
        review_rounds: String,
        review_rounds_with_findings: String,
        review_rounds_without_findings: String,
        review_round_coverage: &'static str,
        fix_receipts: String,
        validation_runs: String,
        restacks: String,
        repeated_class_rounds: String,
        stage: String,
    },
    // The GitHub duty's readings' lines.
    /// The reducer pass found a new attention key; `rc` the highest status
    /// any repository's reducer returned. The reducer lines and the pass's
    /// stderr follow as `Tail` lines.
    PrWatch {
        rc: i32,
    },
    /// One open alert, its optional fields in the line's fixed order,
    /// `report=repeat` on a pass that lists an alert already reported with
    /// no verdict recorded.
    SecurityAlert {
        repo: String,
        kind: String,
        number: u64,
        severity: Option<String>,
        /// `package` or `rule`.
        subject_key: String,
        subject: String,
        manifest: Option<String>,
        scope: Option<String>,
        advisory: Option<String>,
        validity: Option<String>,
        url: String,
        pr: Option<u64>,
        repeat: bool,
    },
    /// `reads` the comma-joined `<source>:<cause>` set, printed when the
    /// set changes.
    SecurityAlertsUnread {
        reads: String,
    },
    /// `key` is `<repo>#<number>`, `head` present on a pull request alone.
    OutsideContribution {
        key: String,
        kind: String,
        author: String,
        head: Option<String>,
    },
    // The report and heartbeat duties' lines.
    /// The report's due line, `report-due reason=<minutes|issues>
    /// since=<UTC> [landed=<N>]`.
    ReportDue {
        line: String,
    },
    /// A line of the heartbeat's body or of the report's under its `EVENT`
    /// line: the text unprefixed; one variant per physical line, since
    /// the follow numbers lines.
    Body {
        line: String,
    },
}

fn with_unit(secs: u64) -> String {
    format!("{secs}s")
}

/// A wake line's ` resume=<cause>` field, empty for a mail wake.
fn resumed(resume: Option<&str>) -> String {
    resume
        .map(|cause| format!(" resume={cause}"))
        .unwrap_or_default()
}

fn step_failed(step: &str, count: u64) -> String {
    format!("EVENT watch-step-failed step={step} count={count}")
}

impl Event {
    /// The line without its newline.
    pub fn render(&self) -> String {
        match self {
            Event::Heartbeat {
                loops,
                interval,
                since,
            } => format!(
                "EVENT heartbeat loops={loops} interval={} since={}",
                with_unit(interval.as_secs()),
                since.as_deref().unwrap_or("none")
            ),
            Event::AccountReset { at } => {
                format!(
                    "EVENT account-reset at={}",
                    agent_runtime::clock::iso_utc(*at)
                )
            }
            Event::JobEnded {
                name,
                unit,
                exit,
                run_dir,
            } => format!(
                "EVENT job-ended {}",
                serde_json::json!({
                    "name": name,
                    "unit": unit,
                    "exit": exit,
                    "run_dir": run_dir.to_string_lossy(),
                })
            ),
            Event::WatchTakenOver { pid, start, reason } => {
                format!(
                    "EVENT watch-taken-over pid={pid} start={} reason={}",
                    start.as_deref().unwrap_or("none"),
                    reason.word()
                )
            }
            Event::WatchReplaced { from, to } => {
                format!("EVENT watch-replaced from={from} to={to}")
            }
            Event::WatchStale {
                program,
                checkout,
                cause,
            } => format!("EVENT watch-stale program={program} checkout={checkout} cause={cause}"),
            Event::WatchStepFailed { step, count } => step_failed(step.word(), *count),
            Event::AccountResetFailed { count } => step_failed(ACCOUNT_RESET_STEP, *count),
            Event::ReconcileRefused { intent, refusal } => {
                format!("EVENT reconcile-refused intent={intent} refusal={refusal}")
            }
            Event::NoticeUnmarked { intent, cause } => {
                format!("EVENT notice-unmarked intent={intent} cause={cause}")
            }
            Event::DirectiveSendUnsettled { item, cause } => {
                format!("EVENT directive-send-unsettled item={item} cause={cause}")
            }
            Event::LaneClosed { item } => format!("EVENT lane-closed {item}"),
            Event::LaneEnded {
                item,
                lane,
                waits,
                stop,
                tracker_read,
            } => {
                let stop = stop
                    .as_ref()
                    .map(|s| format!(" stop={} why={}", s.at, s.why))
                    .unwrap_or_default();
                let tracker = if *tracker_read { "" } else { " tracker=unread" };
                format!(
                    "EVENT lane-ended {item} lane={} waits={}{stop}{tracker}",
                    lane.word(),
                    waits.word()
                )
            }
            Event::LaneCloseRefused { item } => format!("EVENT lane-close-refused {item}"),
            Event::ParkOwed { item, result } => format!("EVENT park-owed {item} result={result}"),
            Event::Triage { id } => format!("EVENT triage {id}"),
            Event::Handoff { item } => format!("EVENT handoff {item}"),
            Event::WindowGone { lane } => format!("EVENT window-gone {lane}"),
            Event::LaneExited { lane } => format!("EVENT lane-exited {lane}"),
            Event::DirectiveRead { item, id } => format!("EVENT directive-read {item} {id}"),
            Event::DirectiveUnread { item, id, age } => {
                format!("EVENT directive-unread {item} {id} age={age}")
            }
            Event::StartStalled { item, age } => format!("EVENT start-stalled {item} age={age}"),
            Event::IdleUnread { lane } => format!("EVENT idle-unread {lane}"),
            // The wake duty's own lines.
            Event::WakeDelivered { target, resume } => {
                format!(
                    "EVENT wake-delivered {target}{}",
                    resumed(resume.as_deref())
                )
            }
            Event::WakeUnconfirmed {
                target,
                cause,
                resume,
            } => format!(
                "EVENT wake-unconfirmed {target} cause={cause}{}",
                resumed(resume.as_deref())
            ),
            Event::WakeLimit {
                target,
                harness,
                cause,
                resume,
            } => format!(
                "EVENT wake-limit {target} harness={harness} cause={cause}{}",
                resumed(resume.as_deref())
            ),
            Event::LaneReady { item } => format!("EVENT lane-ready {item}"),
            Event::LanePrepareStuck {
                item,
                age,
                log,
                reason,
            } => {
                let reason = reason
                    .as_deref()
                    .map(|r| format!(" reason={r}"))
                    .unwrap_or_default();
                format!(
                    "EVENT lane-prepare-stuck {item} age={} log={log}{reason}",
                    with_unit(*age)
                )
            }
            Event::LanePrepareFailed {
                item,
                reason,
                exit,
                log,
            } => {
                let exit = exit.map(|rc| format!(" exit={rc}")).unwrap_or_default();
                format!("EVENT lane-prepare-failed {item} reason={reason}{exit} log={log}")
            }
            Event::ParkedMerged { item, pr, repo } => {
                format!("EVENT parked-merged {item} pr={pr} repo={repo}")
            }
            Event::ParkedClosed { item, pr, repo } => {
                format!("EVENT parked-closed {item} pr={pr} repo={repo}")
            }
            Event::Merged { line } => format!("EVENT merged {line}"),
            Event::MainWorkflowAbsent {
                repo,
                workflow,
                cause,
            } => format!("EVENT main-workflow-absent {repo} workflow={workflow} cause={cause}"),
            Event::MainPushFailing {
                repo,
                workflow,
                event,
                run,
                range,
                jobs,
                cause,
            } => {
                let range = range
                    .as_ref()
                    .map(|(head, since)| format!(" head={head} since={since}"))
                    .unwrap_or_default();
                format!(
                    "EVENT main-push-failing {repo} workflow={workflow} event={event} run={run}{range} jobs={jobs} cause={cause}"
                )
            }
            Event::MainPushBudget {
                repo,
                run,
                warnings,
            } => format!(
                "EVENT main-push-budget {repo} workflow=skill-tests.yml run={run} warnings={warnings}"
            ),
            Event::RefreshFailing {
                repo,
                last,
                since,
                report,
                cause,
            } => format!(
                "EVENT refresh-failing {repo} runs=2 last={last} since={since} report={report} cause={cause}"
            ),
            Event::LaneStalled { item, age, state } => {
                let state = state
                    .as_deref()
                    .map(|s| format!(" state={s}"))
                    .unwrap_or_default();
                format!("EVENT lane-stalled {item} age={age}{state}")
            }
            // The hosted readings' render arm.
            Event::CloudStallClosed {
                item,
                directive_age,
            } => {
                format!("EVENT cloud-stall-closed {item} directive_age={directive_age}")
            }
            Event::OwnerAskResolved { re, by, id } => {
                format!("EVENT owner-ask-resolved {re} by={by} id={id}")
            }
            Event::OwnerAskClosed { re, by } => format!("EVENT owner-ask-closed {re} by={by}"),
            Event::OwnerAskUnmarked {
                ask,
                issue,
                step,
                cause,
            } => format!("EVENT owner-ask-unmarked {ask} issue={issue} step={step} cause={cause}"),
            Event::OwnerTrackerUnread { cause } => {
                format!("EVENT owner-tracker-unread cause={cause}")
            }
            Event::OwnerNote { id } => format!("EVENT owner-note {id}"),
            Event::DataNote { id, source } => format!("EVENT data-note {id} source={source}"),
            Event::PeerNote {
                repository,
                id,
                kind,
                re,
            } => {
                let re = re
                    .as_deref()
                    .map(|r| format!(" re={r}"))
                    .unwrap_or_default();
                format!("EVENT peer-note {repository} {id} kind={kind}{re}")
            }
            Event::LaneQuestion { item, id } => format!("EVENT lane-question {item} {id}"),
            Event::LaneNotice { item, id } => format!("EVENT lane-notice {item} {id}"),
            Event::OverseerMark {
                pane,
                kind,
                value,
                mark,
                succession,
            } => format!(
                "EVENT overseer-mark {pane} kind={kind} value={value} mark={mark} succession={}",
                succession.word()
            ),
            Event::OverseerContextStale { pane, age } => {
                format!("EVENT overseer-context-stale {pane} age={age}")
            }
            Event::OverseerContextUnmeasured { pane, gap } => {
                format!("EVENT overseer-context-unmeasured {pane} gap={gap}")
            }
            Event::GitHubAuthFailed { cause } => {
                format!("EVENT github-auth-failed cause={cause}")
            }
            Event::OverseerSession {
                case,
                pane,
                window,
                passes,
                succession,
                source,
                cause,
                record,
            } => {
                let cause = cause.map(|c| format!(" cause={c}")).unwrap_or_default();
                let record = record
                    .as_deref()
                    .map(|r| format!(" record={r}"))
                    .unwrap_or_default();
                format!(
                    "EVENT overseer-{} {pane} window={window} passes={passes} succession={} source={source}{cause}{record}",
                    case.word(),
                    succession.word()
                )
            }
            Event::LaneRelaunched { item, lane, from } => {
                format!("EVENT lane-relaunched {item} lane={lane} from={from}")
            }
            Event::LaneAsking { lane, note } => {
                let note = note.as_deref().map(|n| format!(" {n}")).unwrap_or_default();
                format!("EVENT lane-asking {lane}{note}")
            }
            Event::ModelCapacity { lane } => format!("EVENT model-capacity {lane}"),
            Event::IdleAfterReturn { lane, note } => {
                let note = note.as_deref().map(|n| format!(" {n}")).unwrap_or_default();
                format!("EVENT idle-after-return {lane}{note}")
            }
            Event::Account {
                fields,
                change,
                was_status,
                was_verdict,
            } => format!("EVENT account {fields} change={change} was={was_status}/{was_verdict}"),
            Event::VerifyingDeadline { id, row } => format!("EVENT verifying-deadline {id} {row}"),
            Event::VerifyingInvalid { id } => format!("EVENT verifying-invalid {id}"),
            Event::VerifyingUnjudged { id } => format!("EVENT verifying-unjudged {id}"),
            // The observation duty's render arms.
            Event::UsageLimit { passed, line } => {
                let event = if *passed {
                    "usage-limit-passed"
                } else {
                    "usage-limit"
                };
                format!("EVENT {event} {line}")
            }
            Event::StrayWindow {
                pane,
                window,
                server,
                name,
            } => format!("EVENT stray-window {pane} window={window} server={server} name={name}"),
            Event::LaneUnreadable { lane, cause } => {
                format!("EVENT lane-unreadable {lane} cause={cause}")
            }
            Event::LaneSettingsLapse {
                path,
                unread,
                lanes,
            } => format!(
                "EVENT lane-settings-lapse {}",
                serde_json::json!({"path": path, "status": if *unread { "unread" } else { "replaced" }, "lanes": lanes})
            ),
            Event::Tail(line) => line.clone(),
            // The mail duty's render arms.
            Event::Payload { line } => format!("  {line}"),
            // The tracker and GitHub read duty's render arms.
            Event::TrackerQuota { line } => format!("EVENT {line}"),
            // The local-lane readings' render arms.
            Event::LaneLong {
                item,
                age,
                review_rounds,
                review_rounds_with_findings,
                review_rounds_without_findings,
                review_round_coverage,
                fix_receipts,
                validation_runs,
                restacks,
                repeated_class_rounds,
                stage,
            } => format!(
                "EVENT lane-long {item} age={age} review_rounds={review_rounds} fix_receipts={fix_receipts} validation_runs={validation_runs} restacks={restacks} repeated_class_rounds={repeated_class_rounds} review_rounds_with_findings={review_rounds_with_findings} review_rounds_without_findings={review_rounds_without_findings} review_round_coverage={review_round_coverage} stage={stage}"
            ),
            // The GitHub duty's readings' render arms.
            Event::PrWatch { rc } => format!("EVENT pr-watch rc={rc}"),
            Event::SecurityAlert {
                repo,
                kind,
                number,
                severity,
                subject_key,
                subject,
                manifest,
                scope,
                advisory,
                validity,
                url,
                pr,
                repeat,
            } => {
                let mut line = format!("EVENT security-alert {repo} kind={kind} number={number}");
                if let Some(severity) = severity {
                    line.push_str(&format!(" severity={severity}"));
                }
                line.push_str(&format!(" {subject_key}={subject}"));
                for (name, value) in [
                    ("manifest", manifest),
                    ("scope", scope),
                    ("advisory", advisory),
                    ("validity", validity),
                ] {
                    if let Some(value) = value {
                        line.push_str(&format!(" {name}={value}"));
                    }
                }
                line.push_str(&format!(" url={url}"));
                if let Some(pr) = pr {
                    line.push_str(&format!(" pr={pr}"));
                }
                if *repeat {
                    line.push_str(" report=repeat");
                }
                line
            }
            Event::SecurityAlertsUnread { reads } => {
                format!("EVENT security-alerts-unread reads={reads}")
            }
            Event::OutsideContribution {
                key,
                kind,
                author,
                head,
            } => {
                let head = head
                    .as_deref()
                    .map(|h| format!(" head={h}"))
                    .unwrap_or_default();
                format!("EVENT outside-contribution {key} kind={kind} author={author}{head}")
            }
            // The report and heartbeat duties' render arms.
            Event::ReportDue { line } => format!("EVENT {line}"),
            Event::Body { line } => line.clone(),
        }
    }
}

/// One numbered line of the log, as `watch log` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Numbered {
    pub n: u64,
    pub line: String,
}

/// The log open for appending. The lock beside it also serializes detached
/// job writers, whose lines the watch has no in-memory count of.
pub struct EventLog {
    path: PathBuf,
    file: File,
}

fn record_error(path: &Path, op: &'static str, e: std::io::Error) -> WatchError {
    WatchError::Record {
        path: path.to_path_buf(),
        op,
        cause: e.to_string(),
    }
}

/// The number of lines the log holds, the number of its last line; none
/// where no log stands yet.
pub fn line_count(path: &Path) -> Result<u64> {
    read_lines(path, |_, _| Ok(()))
}

/// The lines from number `since` (1-based) on; none where no log stands.
pub fn read_since(path: &Path, since: u64) -> Result<Vec<Numbered>> {
    let mut out = Vec::new();
    read_lines(path, |n, bytes| {
        let line = std::str::from_utf8(bytes).map_err(io::Error::other)?;
        if n >= since {
            out.push(Numbered {
                n,
                line: line.to_owned(),
            });
        }
        Ok(())
    })?;
    Ok(out)
}

/// Read only through a newline, so a cursor never advances past a line
/// that an independent writer has yet to finish.
fn read_lines(path: &Path, mut visit: impl FnMut(u64, &[u8]) -> io::Result<()>) -> Result<u64> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(record_error(path, "read", e).into()),
    };
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut n = 0;
    loop {
        reader
            .read_until(b'\n', &mut line)
            .map_err(|e| record_error(path, "read", e))?;
        let Some(bytes) = line.strip_suffix(b"\n") else {
            return Ok(n);
        };
        n += 1;
        visit(n, bytes.strip_suffix(b"\r").unwrap_or(bytes))
            .map_err(|e| record_error(path, "read", e))?;
        line.clear();
    }
}

/// Whether the open log ends in a partial line: a last byte that is no
/// newline, which an append cut short (ENOSPC, a kill mid-write) leaves.
fn ends_unterminated(file: &mut File) -> std::io::Result<bool> {
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

fn terminate_partial_line(file: &mut File) -> std::io::Result<()> {
    if ends_unterminated(file)? {
        file.write_all(b"\n")?;
        file.sync_data()?;
    }
    Ok(())
}

impl EventLog {
    /// Open the log for appending, creating it where none stands, terminate
    /// a trailing partial line so the next append starts a line of its
    /// own.
    #[allow(
        clippy::disallowed_methods,
        reason = "repairing the fleet event log's tail takes the same lock as a writer"
    )]
    pub fn open(path: &Path) -> Result<EventLog> {
        let mut file = open_live(path)?;
        record::locked(path, Locking::FLOCK, || {
            terminate_partial_line(&mut file)
                .map_err(|e| Error::from(record_error(path, "terminate", e)))
        })?;
        Ok(EventLog {
            path: path.to_path_buf(),
            file,
        })
    }

    /// Append one line per event and sync the file, so every line is on disk
    /// when this returns.
    #[allow(
        clippy::disallowed_methods,
        reason = "the watch and detached job writers serialize tail repair and append on the fleet event log"
    )]
    pub fn append(&mut self, events: &[Event]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut text = String::new();
        for event in events {
            text.push_str(&event.render());
            text.push('\n');
        }
        record::locked(&self.path, Locking::FLOCK, || {
            terminate_partial_line(&mut self.file)
                .and_then(|()| self.file.write_all(text.as_bytes()))
                .and_then(|()| self.file.sync_data())
                .map_err(|e| record_error(&self.path, "append", e).into())
        })
    }
}

/// Empty the log, creating it where none stands: its next line is line 1.
#[allow(
    clippy::disallowed_methods,
    reason = "the fleet's first start empties its event log under the same lock as its writers"
)]
pub fn empty(path: &Path) -> Result<()> {
    record::locked(path, Locking::FLOCK, || {
        File::create(path)
            .map(drop)
            .map_err(|e| record_error(path, "empty", e).into())
    })
}

/// The log open for appending, created where none stands.
#[allow(
    clippy::disallowed_methods,
    reason = "the event log's one open for appending: the runner's own record beside the fleet state"
)]
fn open_live(path: &Path) -> Result<File> {
    std::fs::OpenOptions::new()
        .append(true)
        .read(true)
        .create(true)
        .open(path)
        .map_err(|e| record_error(path, "open", e).into())
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the row plants the log file it opens"
)]
mod tests {
    use super::*;

    /// A trailing partial line (an append cut short) counted as a line and
    /// joined by the next append would carry two events on one line and put
    /// the follow's numbering off by one. The open terminates it: the partial line keeps its number, and the next
    /// append is the line after it.
    #[test]
    fn a_trailing_partial_line_is_terminated_at_open_and_the_next_line_follows_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversee-watch.log");
        std::fs::write(&path, "EVENT handoff KEN-1\nEVENT tri").unwrap();
        assert_eq!(line_count(&path).unwrap(), 1);
        assert_eq!(read_since(&path, 2).unwrap(), Vec::new());
        let mut log = EventLog::open(&path).unwrap();
        assert_eq!(line_count(&path).unwrap(), 2);
        log.append(&[Event::Triage { id: "KEN-2".into() }]).unwrap();
        assert_eq!(line_count(&path).unwrap(), 3);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "EVENT handoff KEN-1\nEVENT tri\nEVENT triage KEN-2\n"
        );
        assert_eq!(
            read_since(&path, 3).unwrap(),
            vec![Numbered {
                n: 3,
                line: "EVENT triage KEN-2".into()
            }]
        );
        // A terminated log and an empty one are left as they are.
        EventLog::open(&path).unwrap();
        assert_eq!(line_count(&path).unwrap(), 3);
        let empty = dir.path().join("empty.log");
        EventLog::open(&empty).unwrap();
        assert_eq!(line_count(&empty).unwrap(), 0);
        assert_eq!(std::fs::read(&empty).unwrap(), b"");
    }
}
