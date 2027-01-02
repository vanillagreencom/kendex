//! Lane mail and owner mail run on separate threads. The lane duty batches
//! local and hosted reads. Each duty renders envelopes to `EVENT` lines
//! with payloads and moves its recorded position after the runner syncs
//! the lines.
//!
//! The overseer's box is announced and never acknowledged here: the duty reads
//! it by logical line and records the line it announced through; only the
//! controller session's handler moves `to-lane.cursor`. So a note landing
//! between a handoff and its successor's start is in the log past the line
//! the handoff names and still unread in the box, and nothing here gates on
//! the controller's state: the log is the durable channel. A watch with no
//! row of that box yet starts from the lead's `to-lane.cursor`, so mail the
//! lead has read is not announced again; with no cursor the box is
//! announced whole.
//!
//! A directive's receipt is the lane's own cursor (`drain --receipts`):
//! `directive-read` only once the lane's read moved it, `directive-unread`
//! while it stands past `ORCH_DIRECTIVE_UNREAD_SECS`, repeated after
//! `ORCH_OVERSEER_MARK_REPEAT` mail intervals of eligible read time. A box
//! whose count and first id are unchanged emits no line and asks no change.
//!
//! The wake's slot ([`UNREAD_KIND`]): for each target read,
//! a row of that kind, identity the target, stands while the target's box
//! holds lines past the target's own read cursor, its value the newest
//! unread envelope's id. For the overseer, an envelope with an outbound
//! reply also counts as read. The cursor is
//! read where `lane-mail` keeps it and never moved: a lane's through the
//! drain's receipts, the lead's from its `to-lane.cursor` file, since the
//! verbs that read it either move a stale one (`inbox --peek`) or read
//! another box's envelopes (`drain`).
//!
//! A target whose individual drain refuses, or an owner ask whose default close fails,
//! stops that target alone: every other box's
//! lines and rows are delivered, the refused target's rows stay where they
//! were so the next turn reads it again, and the turn is reported failed,
//! `watch-step-failed step=mail count=N` for lane mail or
//! `watch-step-failed step=owner-mail count=N` for owner mail. Each refused
//! target and its cause goes to stderr. No box is ever read as empty. A hosted
//! box the host did not serve (`mail-read-failed`) is judged by the
//! provider's list first ([`Unread::listed`]): a sandbox it no longer lists
//! took its box with it, so nothing of that lane is delivered and it is
//! not refused; it is read again each turn until the overseer's close.
//! A busy short pool defers that host's whole snapshot to the next full
//! lane turn. The first busy observation starts the host's reporting timer.
//!
//! A provider's `sandbox-stopped` notice from a sender on the owner's
//! channel, or in a `data` envelope whose `source` is `reap`, in the
//! overseer's box is kept as its item's stop row
//! (`watch::ended::notice`) when it is announced, and a full
//! turn clears the row once no record of the item stands short of `done`.
//!
//! Between full turns the body asks to run each second and reads the
//! overseer box alone when its inbound or outbound byte size moved. Owner
//! notes and overseer replies take effect on the next poll.
//!
//! A verified hosted publication ask is answered in its lane's box on the
//! full turn that drains it. A failed reply leaves the watch's position so
//! the next drain can retry, and the turn still announces ordinary mail.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::journal::Env;
use agent_runtime::protocol::Outcome;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::mailbox::{
    BoxEvents, Cursor, Drain, Drained, Envelope, MAIL_RECONCILE_INTERVAL, Mailbox,
    PUBLICATION_WAIT, PublicationRequest, PublicationTransport, Receipts, Refusal, Resolved,
    publication_branch, publication_oid, publication_wait,
};
use crate::ops::admission::{holder_branch, shared_publication_evidence};
use crate::ops::mail::MailCursor;
use crate::schedule::Duty;
use crate::settings::Settings;
use crate::state::{self, FleetState, Lane, LaneStatus};
use crate::verify::segment;
use crate::watch::ended;
use crate::watch::hosted::{self, Unread, WatchChanges};
use crate::watch::wake::{OVERSEER_TARGET, UNREAD_KIND};
use crate::watch::{Baseline, Change, Event, Paths, Produced, Runner, Tick};

/// The baseline row kinds of the `.mail` rows.
const LANE_MAIL: &str = "lane-mail";
const DIRECTIVE: &str = "directive";
const MAIL_SOURCE: &str = "mail-source";
const MAIL_BINDING: &str = "mail-binding";
// Fleet emits heartbeats every 15 seconds. Two missed heartbeats and the
// provider's allowance put a report outside the trustworthy window.
const HEARTBEAT_MAX_AGE: u64 = 35;
/// The overseer box's identity among the `lane-mail` rows, and its item
/// for `lane-mail`.
const OVERSEER: &str = "overseer";

/// How often the overseer box's size is read between full owner turns.
const POLL: Duration = Duration::from_secs(1);

/// The files of a lane's box a hosted drain reads, under
/// `<root>/tmp/lane-mail/<item>/`: the snapshot holds each, present or
/// absent, so the drain never reconnects for one.
const SNAPSHOT_FILES: [&str; 6] = [
    "to-overseer.jsonl",
    "to-overseer.jsonl.numbering",
    "to-lane.jsonl",
    "to-lane.jsonl.numbering",
    "to-lane.cursor",
    "to-lane.cursor.lock",
];
/// The tag the mail pass's provider reads are counted under.
const SNAPSHOT_TAG: &str = "mail";

/// What the duty runs with.
#[derive(Debug, Clone)]
pub struct Config {
    /// The fleet state whose running lanes are read.
    pub fleet: PathBuf,
    /// The main checkout, which holds the overseer's box.
    pub common_root: PathBuf,
    /// The request file of the batched read, beside the watch's records.
    pub request: PathBuf,
    /// The pass's provider snapshots, one directory per host, beside it.
    pub snapshots: PathBuf,
    pub interval: Duration,
    pub mark_repeat: u32,
    pub unread: Duration,
    /// The projection is selected. The tracker duty closes due decisions
    /// after reading the owner's answers.
    pub tracker_asks: bool,
}

impl Config {
    /// The configuration `watch run` builds from its settings and records.
    pub fn of(settings: &Settings, paths: &Paths) -> Result<Config> {
        let watch = settings.watch.get()?;
        Ok(Config {
            fleet: paths.state.clone(),
            common_root: crate::effects::fleet_reach(settings)?.mail_root,
            request: paths.dir.join("oversee-watch.mail-request"),
            snapshots: paths.dir.join("oversee-watch.mail-snapshots"),
            interval: watch.mail_interval,
            mark_repeat: watch.mark_repeat,
            unread: watch.directive_unread,
            tracker_asks: settings.reads.owner_asks.selected(),
        })
    }

    fn overseer_dir(&self) -> PathBuf {
        overseer_dir(&self.common_root)
    }

    /// The overseer's box, `to-lane.jsonl` under its mailbox directory.
    pub fn overseer_box(&self) -> PathBuf {
        self.overseer_dir().join("to-lane.jsonl")
    }

    /// The lead's read cursor on its box, `to-lane.cursor`, the file
    /// `lane-mail inbox --item overseer` keeps.
    pub fn overseer_cursor(&self) -> PathBuf {
        overseer_cursor(&self.common_root)
    }
}

/// The overseer's mailbox directory, `<common root>/tmp/lane-mail/overseer`.
pub fn overseer_dir(common_root: &Path) -> PathBuf {
    common_root.join("tmp").join("lane-mail").join(OVERSEER)
}

fn overseer_cursor(root: &Path) -> PathBuf {
    overseer_dir(root).join("to-lane.cursor")
}

/// A standalone wake reads only its controller's inbox, not the fleet's
/// announcements or due asks.
pub(super) fn read_controller_unread(
    mailbox: &Mailbox,
    root: &Path,
) -> std::result::Result<Option<String>, String> {
    let read = cursor_count(&overseer_cursor(root))?;
    let events = mailbox.box_events(root, read).map_err(|e| e.to_string())?;
    Ok(controller_unread(read, &events))
}

fn controller_unread(read: u64, events: &BoxEvents) -> Option<String> {
    // Skip answered tail rows. An absent logical line uses the index fallback.
    let mut count = events.count;
    let mut newest = None;
    for envelope in events.envelopes.iter().rev() {
        if count <= read || envelope.line != Some(count) {
            break;
        }
        if !envelope.answered {
            newest = Some((count, envelope.id()));
            break;
        }
        count -= 1;
    }
    (count > read).then(|| unread_value(newest, count))
}

/// Register the mail duty on `runner` for the fleet state at `fleet`, with
/// the mailbox program the fleet's reach names.
pub fn register(runner: &mut Runner<'_>, fleet: &Path, settings: &Settings) -> Result<()> {
    let mut duty = MailDuty::new(
        Mailbox::new(crate::effects::fleet_reach(settings)?.mail_program),
        Config::of(settings, &Paths::of(fleet)?)?,
    );
    duty.publication_gh = settings.reconcile_gh_cli.clone();
    register_duty(runner, duty);
    Ok(())
}

/// Register the two mail bodies with the mailbox program they share.
pub fn register_duty(runner: &mut Runner<'_>, mut duty: MailDuty) {
    let mut owner = MailDuty::new(duty.mailbox.clone(), duty.config.clone());
    let mut prefetch = Prefetch::default();
    let reports = Arc::clone(&duty.reports);
    runner.register_owner_mail(Box::new(move |tick| {
        prefetch.kick(&reports, tick);
        Ok(owner.run_owner(tick))
    }));
    runner.register_with_reads(
        Duty::Mail,
        Box::new(move |tick, reads| duty.run_lanes(tick, reads)),
    );
}

/// The mail bodies, run on separate copies when registered.
pub struct MailDuty {
    mailbox: Mailbox,
    config: Config,
    publication_gh: PathBuf,
    /// The start of the last full owner turn.
    last_full: Option<Instant>,
    /// The overseer box's inbound and outbound byte sizes at the last read.
    box_sizes: Option<[Option<u64>; 2]>,
    busy_hosts: BTreeMap<String, Instant>,
    last_lane_turn: Option<Instant>,
    reports: Arc<Mutex<Reports>>,
    reconciled: Option<Instant>,
}

#[derive(Default)]
struct Reports {
    due: Option<Instant>,
    hosts: BTreeSet<String>,
    supported: BTreeMap<String, bool>,
    ready: BTreeMap<String, (Instant, Option<WatchChanges>)>,
}

type Requests = Vec<(String, Option<bool>, Option<String>)>;

fn requests(reports: &Mutex<Reports>, tick: &Tick) -> Option<(Instant, Requests)> {
    let reports = super::lock(reports);
    let due = reports.due.filter(|&due| {
        tick.now.saturating_duration_since(due) <= POLL
            && due.saturating_duration_since(tick.now) <= hosted::WATCH_CHANGES_BOUND
    })?;
    let inputs = reports
        .hosts
        .iter()
        .filter_map(|host| {
            let supported = reports.supported.get(host).copied();
            (supported != Some(false)).then(|| {
                let source = Source::read(tick.baseline, host);
                (host.clone(), supported, source.position)
            })
        })
        .collect();
    Some((due, inputs))
}

fn observe(reports: &Mutex<Reports>, requests: Requests, due: Instant) {
    thread::scope(|scope| {
        for (host, supported, since) in requests {
            scope.spawn(move || {
                let supported = supported.or_else(|| hosted::watch_changes_supported(&host));
                let answer = (supported == Some(true))
                    .then(|| hosted::watch_changes(&host, since.as_deref()))
                    .flatten();
                let mut reports = super::lock(reports);
                if let Some(supported) = supported {
                    reports.supported.insert(host.clone(), supported);
                }
                if supported == Some(true) {
                    reports.ready.insert(host, (due, answer));
                }
            });
        }
    });
}

/// The owner timer starts one bounded batch ahead of the ordinary mail
/// decision. Neither duty waits for it. The owner joins it on shutdown.
#[derive(Default)]
struct Prefetch {
    worker: Option<JoinHandle<()>>,
    queued: Option<Instant>,
}

impl Prefetch {
    fn kick(&mut self, reports: &Arc<Mutex<Reports>>, tick: &Tick) {
        let Some((due, inputs)) = requests(reports, tick) else {
            return;
        };
        if self.queued == Some(due) || self.worker.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        if inputs.is_empty() {
            return;
        }
        // The worker above has completed if one was assigned.
        drop(self.worker.take());
        self.queued = Some(due);
        let reports = Arc::clone(reports);
        self.worker = thread::Builder::new()
            .name("mail-observation".into())
            .spawn(move || observe(&reports, inputs, due))
            .ok();
    }
}

impl Drop for Prefetch {
    #[allow(
        clippy::disallowed_methods,
        reason = "owner shutdown reaps the bounded provider observation batch it owns"
    )]
    fn drop(&mut self) {
        if let Some(job) = self.worker.take() {
            let _ = job.join();
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Source {
    position: Option<String>,
    as_of: Option<u64>,
    wall: Option<u64>,
    fallback: bool,
}

impl Source {
    fn read(baseline: &Baseline, host: &str) -> Self {
        baseline
            .get(MAIL_SOURCE, host)
            .and_then(|stored| serde_json::from_str(stored).ok())
            .unwrap_or_default()
    }

    fn changes(&mut self, report: WatchChanges, wall: u64) -> Option<BTreeSet<String>> {
        let position = |value: &str| {
            let (generation, seq) = value.split_once(':')?;
            (!generation.is_empty()
                && generation.bytes().all(|byte| byte.is_ascii_graphic())
                && seq.bytes().all(|byte| byte.is_ascii_digit()))
            .then_some((generation.to_owned(), seq.parse::<u64>().ok()?))
        };
        let (generation, seq) = position(&report.position)?;
        if report.since != self.position {
            return None;
        }
        let same_generation = match self.position.as_deref().and_then(position) {
            Some((prior, sequence)) if prior == generation => {
                if seq < sequence {
                    return None;
                }
                true
            }
            _ => false,
        };
        let as_of = report.mail.as_of?;
        if wall.checked_sub(as_of)? > HEARTBEAT_MAX_AGE || self.as_of.is_some_and(|t| as_of < t) {
            return None;
        }
        if !same_generation && report.mail.complete {
            return None;
        }
        self.position = Some(report.position);
        self.as_of = Some(as_of);
        report.mail.complete.then_some(report.mail.items)
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    len: u64,
    modified_secs: i64,
    modified_nanos: i64,
}

type MailboxStamp = [Option<FileStamp>; SNAPSHOT_FILES.len()];

#[derive(Deserialize, Serialize)]
struct Binding {
    host: Option<String>,
    root: PathBuf,
    attempt: Option<String>,
    stamp: Option<MailboxStamp>,
    pending: bool,
}

impl Binding {
    fn stamps(drain: &Drain) -> Option<MailboxStamp> {
        use std::os::unix::fs::MetadataExt;

        let root = drain.root.join("tmp/lane-mail").join(&drain.item);
        let mut stamps = [const { None }; SNAPSHOT_FILES.len()];
        for (name, stamp) in SNAPSHOT_FILES.into_iter().zip(&mut stamps) {
            match std::fs::metadata(root.join(name)) {
                Ok(meta) => {
                    *stamp = Some(FileStamp {
                        device: meta.dev(),
                        inode: meta.ino(),
                        len: meta.len(),
                        modified_secs: meta.mtime(),
                        modified_nanos: meta.mtime_nsec(),
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        Some(stamps)
    }

    fn matches(&self, old: &Self) -> bool {
        !old.pending
            && self.host == old.host
            && self.root == old.root
            && self.attempt == old.attempt
            && self.stamp == old.stamp
    }
}

/// One target a turn could not read: the item key, [`OVERSEER_TARGET`] or
/// the batched verb for a host-wide refusal, and the cause as the
/// mailbox client or the record reader stated it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub target: String,
    pub cause: String,
}

/// The lines, row changes and refusals one turn collects.
#[derive(Default)]
struct Turn {
    events: Vec<Event>,
    changes: Vec<Change>,
    refused: Vec<Refused>,
}

impl Turn {
    fn deliver(self, next_due: Option<Instant>, unjudged: bool) -> (Produced, Vec<Refused>) {
        (
            Produced {
                events: self.events,
                changes: self.changes,
                next_due,
                unjudged,
                ..Produced::default()
            },
            self.refused,
        )
    }

    fn report((mut produced, refused): (Produced, Vec<Refused>)) -> Produced {
        if !refused.is_empty() {
            let causes: Vec<String> = refused
                .iter()
                .map(|r| format!("  item={} {}", r.target, r.cause))
                .collect();
            produced.failed = Some(causes.join("\n"));
        }
        produced
    }

    /// Set a row where its value differs from the baseline's.
    fn set(&mut self, baseline: &Baseline, kind: &str, identity: &str, value: String) {
        if baseline.get(kind, identity) != Some(value.as_str()) {
            self.changes.push(Change::Set {
                kind: kind.to_owned(),
                identity: identity.to_owned(),
                value,
            });
        }
    }

    /// Clear a row where the baseline holds one.
    fn clear(&mut self, baseline: &Baseline, kind: &str, identity: &str) {
        if baseline.get(kind, identity).is_some() {
            self.changes.push(Change::Clear {
                kind: kind.to_owned(),
                identity: identity.to_owned(),
            });
        }
    }

    fn refuse(&mut self, target: &str, cause: impl Display) {
        self.refused.push(Refused {
            target: target.to_owned(),
            cause: cause.to_string(),
        });
    }

    /// Keep ordinary mail and leave the lane's baseline eligible for another
    /// drain when any technical reply failed to land.
    fn route_publications(
        &mut self,
        item: &str,
        envelopes: &mut Vec<Envelope>,
        mut answer: impl FnMut(&Envelope) -> Result<bool>,
    ) -> bool {
        let mut retry = false;
        envelopes.retain(|envelope| match answer(envelope) {
            Ok(answered) => !answered,
            Err(error) => {
                retry = true;
                self.refuse(item, format!("ask={} {error}", envelope.id()));
                true
            }
        });
        retry
    }

    /// One read of a lane's box said, each envelope as its line with its
    /// payload, and the lane's cursor moved to the read's count.
    fn say_lane(&mut self, baseline: &Baseline, item: &str, read: &Read<'_>) {
        for envelope in read.envelopes {
            // A lane writes asks and notices; any other kind is a line to
            // show rather than a line to drop silently.
            if let Ok(Some(event)) = classify(item, envelope) {
                self.events.push(event);
                payload(envelope, &mut self.events);
            }
        }
        // A read shorter than what was drained moves no position: lowering
        // it would report the lines between again once the file reads whole.
        if !read.publication_retry && (read.replaced || read.count >= read.prior) {
            self.set(
                baseline,
                LANE_MAIL,
                item,
                MailCursor {
                    announced: read.count,
                    first: read.first.to_owned(),
                }
                .render(),
            );
        }
    }
}

/// What one read of a lane's box drained, against the cursor it was read
/// past (`prior`, 0 for a replaced box read from its start).
struct Read<'a> {
    prior: u64,
    replaced: bool,
    count: u64,
    first: &'a str,
    envelopes: &'a [Envelope],
    publication_retry: bool,
}

/// Each physical line of text and options must render as payload so it
/// cannot start a watch event.
fn payload(envelope: &Envelope, events: &mut Vec<Event>) {
    if let Some(text) = envelope.text.as_deref()
        && !text.is_empty()
    {
        for line in text.lines() {
            events.push(Event::Payload {
                line: line.to_owned(),
            });
        }
    }
    if !envelope.options.is_empty() {
        let options = format!("options: {}", envelope.options.join(", "));
        for line in options.lines() {
            events.push(Event::Payload {
                line: line.to_owned(),
            });
        }
    }
}

/// The class table: the line
/// one envelope renders to, by the box it came from and, for the overseer's
/// box, the class the shared mailbox rule gave it; `None` for a stray
/// answer, which is nobody's.
///
/// | box, class or kind | line |
/// |---|---|
/// | overseer, `resolution` | `owner-ask-resolved <re> by=<by> id=<id>` |
/// | overseer, `close` | `owner-ask-closed <re> by=<by>` |
/// | overseer, `owner-note` | `owner-note <id>` |
/// | overseer, `data` | `data-note <id> source=<source>` |
/// | overseer, `peer` | `peer-note <from without overseer:> <id> kind=<kind>[ re=<re>]` |
/// | overseer, `stray` | nothing |
/// | lane, kind `ask` | `lane-question <item> <id>` |
/// | lane, any other kind | `lane-notice <item> <id>` |
pub fn classify(item: &str, envelope: &Envelope) -> Result<Option<Event>> {
    let id = envelope.id().to_owned();
    if item == OVERSEER {
        let re = envelope.re.clone().unwrap_or_default();
        let by = envelope.by.clone().unwrap_or_default();
        return match envelope.mail_class.as_deref() {
            Some("resolution") => Ok(Some(Event::OwnerAskResolved { re, by, id })),
            Some("close") => Ok(Some(Event::OwnerAskClosed { re, by })),
            Some("owner-note") => Ok(Some(Event::OwnerNote { id })),
            // `lane-mail` refuses a data notice whose source is not one
            // printable word before it appends, so the line keeps one field.
            Some("data") => Ok(Some(Event::DataNote {
                id,
                source: envelope.source.clone().unwrap_or_default(),
            })),
            Some("peer") => {
                let from = envelope.from.clone().unwrap_or_default();
                Ok(Some(Event::PeerNote {
                    repository: from
                        .strip_prefix("overseer:")
                        .map(str::to_owned)
                        .unwrap_or(from),
                    id,
                    kind: envelope.kind().to_owned(),
                    re: envelope.re.clone().filter(|r| !r.is_empty()),
                }))
            }
            Some("stray") => Ok(None),
            other => Err(invalid(item, format!("class={}", other.unwrap_or("")))),
        };
    }
    Ok(Some(if envelope.kind() == "ask" {
        Event::LaneQuestion {
            item: item.to_owned(),
            id,
        }
    } else {
        Event::LaneNotice {
            item: item.to_owned(),
            id,
        }
    }))
}

/// The `mail-read-invalid` refusal: a reply the duty cannot read.
fn invalid(item: &str, value: String) -> Error {
    Error::Runtime(agent_runtime::Error::External {
        program: "lane-mail",
        operation: "read",
        cause: format!("mail-read-invalid item={item} value={value}"),
    })
}

/// The `directive` row: the cursor `directive-read` was last reported up
/// to, the last line reported `directive-unread` with eligible time since
/// unread lines were last reported, and the id `to-lane.jsonl` opened with.
struct DirectiveRow {
    read_at: u64,
    unread_at: u64,
    eligible_ms: u128,
    first: String,
}

impl DirectiveRow {
    /// `None` for no row or one whose counts do not read, which reads as a
    /// lane having read up to its cursor.
    fn parse(row: Option<&str>, interval: Duration) -> Option<DirectiveRow> {
        let row = row?;
        let mut fields = row.splitn(3, ' ');
        let read_at = fields.next()?.parse().ok()?;
        let unread = fields.next()?;
        let first = fields.next().unwrap_or("").to_owned();
        let (unread_at, eligible_ms) = match unread.split_once(':') {
            Some((at, time)) => {
                let ms = match time.strip_suffix("ms") {
                    Some(ms) => ms.parse().ok()?,
                    None => interval.as_millis() * u128::from(time.parse::<u32>().ok()?),
                };
                (at.parse().ok()?, ms)
            }
            None => (unread.parse().ok()?, 0),
        };
        Some(DirectiveRow {
            read_at,
            unread_at,
            eligible_ms,
            first,
        })
    }

    fn render(&self) -> String {
        let time = if self.eligible_ms == 0 {
            "0".to_owned()
        } else {
            format!("{}ms", self.eligible_ms)
        };
        format!("{} {}:{time} {}", self.read_at, self.unread_at, self.first)
    }
}

/// The mail duty has reported a directive past the unread limit above the lane's cursor.
pub(super) fn has_overdue_directive(baseline: &Baseline, item: &str, interval: Duration) -> bool {
    DirectiveRow::parse(baseline.get(DIRECTIVE, item), interval)
        .is_some_and(|row| row.unread_at > row.read_at)
}

/// Whether a box whose row holds `prior` and `seen` reads as a replacement
/// when it opens with `first` and holds `count` lines: a mailbox opening
/// with another envelope than
/// the one recorded, or, with no first id recorded, one holding fewer lines
/// than were drained. A read finding no line is no replacement.
fn replaced(prior: u64, seen: &str, count: u64, first: &str) -> bool {
    if prior == 0 || count == 0 {
        return false;
    }
    if seen.is_empty() {
        count < prior
    } else {
        first != seen
    }
}

/// The watch's cursor on `item`'s box, from its baseline beside the fleet
/// state at `fleet`: the line through which that box reached the overseer.
/// A baseline that does not read is nothing announced, so a close reading
/// the box shows the overseer lines it saw again rather than none.
fn announced(fleet: &Path, item: &str) -> MailCursor {
    let baseline = Paths::of(fleet)
        .ok()
        .and_then(|paths| Baseline::load(&paths.baseline).ok());
    MailCursor::parse(baseline.as_ref().and_then(|b| b.get(LANE_MAIL, item)))
}

/// A hosted lane's box read once on its host past the watch's cursor, as a
/// full turn reads it, a box read replaced read whole: what the lane wrote
/// that the overseer has not seen, `None` where that is nothing.
pub fn last_mail(
    mailbox: &Mailbox,
    fleet: &Path,
    item: &str,
    root: &Path,
    host: &str,
) -> std::result::Result<Option<ClosingMail>, Refusal> {
    let cursor = announced(fleet, item);
    let read = |after: u64| {
        let drain = Drain {
            item: item.to_owned(),
            after,
            root: root.to_path_buf(),
        };
        mailbox.drain(&drain, Some(host), None)
    };
    let mut drained = read(cursor.announced)?;
    if replaced(
        cursor.announced,
        &cursor.first,
        drained.count,
        &drained.first,
    ) {
        drained = read(0)?;
    }
    Ok((!drained.envelopes.is_empty()).then_some(ClosingMail {
        count: drained.count,
        first: drained.first,
        envelopes: drained.envelopes,
    }))
}

/// A lane's box as a close read it from its host before the sandbox went,
/// on the close's observation under `mail`: the read's line count and first
/// id, the cursor the watch moves to once it says them, and each envelope
/// past the watch's cursor.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClosingMail {
    pub count: u64,
    pub first: String,
    pub envelopes: Vec<Envelope>,
}

/// The mail a close's observation carries ([`ClosingMail`]) said as the
/// duty says a lane's drain, and the lane's cursor moved past it, so no
/// later read says it again. An older snapshot without the positions a
/// partial replay needs says only `closing-mail-position-unread` and leaves
/// the cursor. An observation with no `mail` says nothing.
pub fn closing_mail(
    item: &str,
    observation: Option<&serde_json::Value>,
    baseline: &Baseline,
    events: &mut Vec<Event>,
    changes: &mut Vec<Change>,
) {
    let Some(mut mail) = observation
        .and_then(|o| o.get("mail"))
        .and_then(|m| serde_json::from_value::<ClosingMail>(m.clone()).ok())
    else {
        return;
    };
    let cursor = MailCursor::parse(baseline.get(LANE_MAIL, item));
    let replaced = replaced(cursor.announced, &cursor.first, mail.count, &mail.first);
    let prior = if replaced { 0 } else { cursor.announced };
    if prior >= mail.count {
        return;
    }
    if prior != 0 {
        // Old drains omitted positions and filtered answered asks. Keep
        // the saved mail and cursor intact when their overlap is unknown.
        if mail
            .envelopes
            .iter()
            .any(|envelope| envelope.line.is_none())
        {
            events.push(Event::Tail(format!(
                "closing-mail-position-unread item={item} cursor={prior} count={} saved=close-observation",
                mail.count
            )));
            return;
        }
        mail.envelopes
            .retain(|envelope| envelope.line.is_some_and(|line| line > prior));
    }
    let mut turn = Turn::default();
    turn.say_lane(
        baseline,
        item,
        &Read {
            prior,
            replaced,
            count: mail.count,
            first: &mail.first,
            envelopes: &mail.envelopes,
            publication_retry: false,
        },
    );
    events.append(&mut turn.events);
    changes.append(&mut turn.changes);
}

/// The wake slot's value for a box of `count` lines whose newest line past
/// the target's cursor the read carries as `newest` (its line and id): the
/// id where that is the box's last line and carries one, else the last
/// line's number as its index. A lane's drain carries its directives alone,
/// so an answer or a peer ask as the newest line is keyed by its number.
fn unread_value(newest: Option<(u64, &str)>, count: u64) -> String {
    match newest {
        Some((line, id)) if line == count && !id.is_empty() => id.to_owned(),
        Some(_) | None => count.to_string(),
    }
}

/// Each host's `list` reply, or its refusal, read at most once per turn.
type Listings = BTreeMap<String, std::result::Result<String, String>>;

/// Whether a drain refused because the host did not serve the box's files:
/// `lane-mail`'s `mail-read-failed` key, the one it gives a failed snapshot
/// or a failed row of one. Any other refusal judged files the host served,
/// which shows the sandbox stands, or never reached the host.
fn box_unfetched(refusal: &Refusal) -> bool {
    match refusal {
        Refusal::Exit {
            keyed: Some(keyed), ..
        } => keyed.split_once('=').map(|(key, _)| key) == Some("mail-read-failed"),
        Refusal::Exit { keyed: None, .. }
        | Refusal::NotStarted { .. }
        | Refusal::Unanswered { .. }
        | Refusal::Reply { .. } => false,
    }
}

/// Which lanes of the fleet have a mailbox the duty reads: a running lane
/// whose kind's channel is a mailbox,
/// with its recorded root and, for a lane on another host, that host, which
/// its drain runs under.
fn readable(lane: &Lane) -> Result<Option<(Option<String>, Drain)>> {
    if lane.status != LaneStatus::Running {
        return Ok(None);
    }
    if lane.session_channel() {
        return Ok(None);
    }
    let root = super::hosted::mail_root(lane).map_err(|cause| invalid(&lane.item, cause.into()))?;
    let hosted = lane.mail_host().map(str::to_owned);
    Ok(Some((
        hosted,
        Drain {
            item: lane.item.clone(),
            after: 0,
            root: PathBuf::from(root),
        },
    )))
}

fn unread_publication(cause: impl Display) -> Error {
    Error::Artifact {
        key: "publication-read-unavailable",
        cause: cause.to_string(),
    }
}

/// A round's review checkpoint or save recovers it on a lane-owned ref. The
/// publishing boundary checks the actual round ID and its bound head.
fn publication_recovery(request: &PublicationRequest) -> bool {
    let item = request.item.to_ascii_lowercase();
    ["review", "save"].iter().any(|kind| {
        request
            .reference
            .strip_prefix(&format!("refs/heads/recovery/{item}-{kind}-"))
            .and_then(|round| round.split_once('-'))
            .is_some_and(|(time, nonce)| {
                time.parse::<u128>().is_ok() && nonce.parse::<u32>().is_ok()
            })
    })
}

fn publication_destination(request: &PublicationRequest, attached_branch: &str) -> bool {
    match &request.transport {
        PublicationTransport::Branch => {
            request.reference == format!("refs/heads/{attached_branch}")
                || publication_recovery(request)
        }
        // Worktree binds this mode to the validated commit, its prepared
        // base OID and resolved base ref before the evidence request.
        PublicationTransport::PreparedBase { .. } => true,
    }
}

fn publication_time_left(stamp: Option<&str>, wall: u64, interval: Duration) -> Option<Duration> {
    let asked = agent_runtime::clock::epoch_secs(stamp?)?;
    if asked.saturating_sub(wall) > PUBLICATION_WAIT.as_secs() {
        return None;
    }
    // A host slightly ahead of the controller may still be waiting.
    // Treat that ask as age zero, with the sender's monotonic cutoff intact.
    let age = Duration::from_secs(wall.saturating_sub(asked));
    publication_wait(interval)
        .checked_sub(age)
        .filter(|left| !left.is_zero())
        .map(|left| left.min(PUBLICATION_WAIT))
}

fn pushed_holder_tip(
    scripts: &Path,
    gh: &super::github::BudgetedReader<'_>,
    repo: &str,
    lane: &Lane,
    recorded_ref: &str,
    intents: &[Intent],
    budget: (&super::hosted::PassReads, impl Fn() -> Option<Duration>),
) -> std::result::Result<Option<(String, String)>, String> {
    let (reads, remaining) = budget;
    let reference = if let Some(host) = lane.mail_host() {
        let rooted =
            super::hosted::publication_root_with_reads(lane, intents, &remaining, Some(reads))?;
        let root = super::hosted::mail_root(&rooted)?;
        let attached = super::hosted::worktree_head_evidence_bounded(
            scripts, host, &lane.item, root, false, remaining,
        )?
        .ok_or_else(|| "holder worktree detached".to_owned())?;
        format!("refs/heads/{}", attached.branch)
    } else {
        recorded_ref.to_owned()
    };
    let branch =
        publication_branch(&reference).ok_or_else(|| "invalid holder branch".to_owned())?;
    #[derive(Deserialize)]
    struct Reference {
        #[serde(rename = "ref")]
        name: String,
        object: Object,
    }
    #[derive(Deserialize)]
    struct Object {
        #[serde(rename = "type")]
        kind: String,
        sha: String,
    }
    // GitHub's list-matching endpoint returns an array of prefix matches.
    // Only a successful read with no exact match proves absence. A 404 can
    // also mean the credential could not read the repository.
    // https://docs.github.com/en/rest/git/refs#list-matching-references
    let path = format!("repos/{repo}/git/matching-refs/heads/{}", segment(branch));
    let refs: Vec<Reference> = gh
        .object("shared-publication-tip", &path)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("publication refs unavailable repo={repo} ref={reference}"))?;
    let mut matching = refs.into_iter().filter(|row| row.name == reference);
    match (matching.next(), matching.next()) {
        (None, _) => Ok(None),
        (Some(row), None) if row.object.kind == "commit" && publication_oid(&row.object.sha) => {
            Ok(Some((reference, row.object.sha)))
        }
        _ => Err(format!(
            "invalid publication ref repo={repo} ref={reference}"
        )),
    }
}

/// The fleet record's running lanes, read once per full turn.
#[allow(
    clippy::disallowed_methods,
    reason = "the mail duty's one read of the fleet record it serves: which lanes have a mailbox to read, judged on a snapshot and acted on nowhere"
)]
fn fleet(path: &Path, matches: impl FnMut(&Intent) -> bool) -> Result<FleetState> {
    let snapshot = state::load(path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing {
            path: path.to_path_buf(),
        })
    })?;
    snapshot.into_fleet_matching(path, matches)
}

/// After a refused host read, check whether this host still holds the lane.
pub(super) fn current_hosted_lane(
    path: &Path,
    item: &str,
    on_host: impl Fn(&Lane) -> bool,
) -> Result<Option<Lane>> {
    Ok(fleet(path, |_| false)?
        .lanes
        .into_iter()
        .find(|record| record.item == item && record.status.in_flight() && on_host(record)))
}

/// The overseer box's byte size: `None` for no box yet; a box that is
/// there and cannot be read is refused, never read
/// as absent.
fn box_size(path: &Path) -> Result<Option<u64>> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Runtime(agent_runtime::Error::io("size", path, e))),
    }
}

/// The count a `to-lane.cursor` file holds, read as `lane-mail`'s own
/// `lm_cursor_read` reads it and never written: its first line, an absent
/// file or an empty line 0, any other text `cursor-invalid`; a symlink is
/// refused before any read, as `lane-mail` refuses one (`mailbox-unsafe`); a
/// file that is there and cannot be read is refused, never read as 0.
fn cursor_count(path: &Path) -> std::result::Result<u64, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!("cursor-symlink={}", path.display()));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("file-unreadable={} {e}", path.display())),
    }
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let first = text.lines().next().unwrap_or("");
            if first.is_empty() {
                return Ok(0);
            }
            if !first.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("cursor-invalid={}", path.display()));
            }
            first
                .parse()
                .map_err(|_| format!("cursor-invalid={}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(format!("file-unreadable={} {e}", path.display())),
    }
}

impl MailDuty {
    pub fn new(mailbox: Mailbox, config: Config) -> MailDuty {
        MailDuty {
            mailbox,
            config,
            publication_gh: PathBuf::from("gh"),
            last_full: None,
            box_sizes: None,
            busy_hosts: BTreeMap::new(),
            last_lane_turn: None,
            reports: Arc::default(),
            reconciled: None,
        }
    }

    /// A combined turn, with any refused targets reported as a partial failure.
    pub fn run(&mut self, tick: &Tick) -> Result<Produced> {
        self.turn(tick).map(Turn::report)
    }

    /// A full turn reads every box. Between full turns, poll the owner box.
    pub fn turn(&mut self, tick: &Tick) -> Result<(Produced, Vec<Refused>)> {
        let mut turn = Turn::default();
        let full = self.full_due(tick.now);
        if full {
            self.lanes_turn(tick, &mut turn, &super::hosted::PassReads::default())?;
        } else if let Some((due, inputs)) = requests(&self.reports, tick) {
            // The combined caller drives the poll and the full turn itself.
            // The standing watch uses the same observation on a joined worker.
            observe(&self.reports, inputs, due);
        }
        self.poll_owner(tick, &mut turn, full);
        Ok(turn.deliver(self.next_poll(tick.now), !full))
    }

    fn run_lanes(&mut self, tick: &Tick, reads: &super::hosted::PassReads) -> Result<Produced> {
        let mut turn = Turn::default();
        let due = self.lanes_turn(tick, &mut turn, reads)?;
        Ok(Turn::report(turn.deliver(Some(due), false)))
    }

    fn full_due(&self, now: Instant) -> bool {
        self.last_full
            .is_none_or(|last| now >= last + self.config.interval)
    }

    fn next_poll(&self, now: Instant) -> Option<Instant> {
        (!self.config.interval.is_zero()).then_some(now + POLL)
    }

    fn run_owner(&mut self, tick: &Tick) -> Produced {
        let mut turn = Turn::default();
        let full = self.full_due(tick.now);
        let judged = self.poll_owner(tick, &mut turn, full);
        Turn::report(turn.deliver(self.next_poll(tick.now), !judged))
    }

    /// A full turn closes due asks and clears old stop rows. The same
    /// thread announces new stops, so cleanup cannot clear a newer notice.
    fn poll_owner(&mut self, tick: &Tick, turn: &mut Turn, full: bool) -> bool {
        if full {
            self.last_full = Some(tick.now);
            if !tick.baseline.identities(ended::STOP_ROW).is_empty() {
                match fleet(&self.config.fleet, |_| false) {
                    Ok(fleet) => turn
                        .changes
                        .extend(ended::stale_stops(tick.baseline, &fleet)),
                    Err(e) => turn.refuse(OVERSEER_TARGET, e),
                }
            }
        }
        let overseer = self.config.overseer_dir();
        let sizes = box_size(&self.config.overseer_box()).and_then(|inbound| {
            box_size(&overseer.join("to-overseer.jsonl")).map(|outbound| [inbound, outbound])
        });
        match sizes {
            Err(e) => turn.refuse(OVERSEER_TARGET, e),
            Ok(sizes) if full || self.box_sizes != Some(sizes) => {
                if full {
                    self.resolve_due_asks(turn);
                }
                self.overseer_turn(tick.baseline, tick.wall, turn);
                // A note landing during the read changes the saved size.
                // A refused read waits for the next full turn or size change.
                self.box_sizes = Some(sizes);
            }
            Ok(_) => return false,
        }
        true
    }

    /// The local lanes in as few batched reads as the refusals allow: the
    /// program stops its reply at the first lane it refuses, which is named
    /// here, and the lanes after it are asked again without it, so one
    /// unreadable mailbox holds no other lane's mail. A
    /// program that did not start or answer refuses every lane asked.
    fn drain_local(&self, lanes: &[Drain], turn: &mut Turn) -> Vec<(Drain, Drained)> {
        let mut out = Vec::new();
        let mut remaining = lanes;
        while !remaining.is_empty() {
            let batch = self.mailbox.drain_many(&self.config.request, remaining);
            let answered = batch.read.len();
            out.extend(remaining.iter().cloned().zip(batch.read));
            let Some(refusal) = batch.refused else {
                break;
            };
            match refusal {
                Refusal::NotStarted { .. } | Refusal::Unanswered { .. } => {
                    for lane in &remaining[answered..] {
                        turn.refuse(&lane.item, &refusal);
                    }
                    break;
                }
                Refusal::Exit { .. } | Refusal::Reply { .. } => match remaining.get(answered) {
                    Some(lane) => {
                        turn.refuse(&lane.item, &refusal);
                        remaining = &remaining[answered + 1..];
                    }
                    None => {
                        turn.refuse(refusal.verb(), &refusal);
                        break;
                    }
                },
            }
        }
        out
    }

    /// The cached lanes batched per host. Keep the individual cached route
    /// for boxes the batch could not answer, so a refusal or timeout holding
    /// one box cannot hold the others, and a client without hosted batching
    /// can still read the same snapshot. A box the host did not serve is
    /// judged by the host's listing, read once per host into `listings` for
    /// the whole turn, so one failed host is asked once however many of its
    /// lanes it refused. A failure that remains is judged against the
    /// current fleet record because native observation can close a lane
    /// while this duty is draining its opening snapshot.
    fn drain_hosted<'a>(
        &self,
        lanes: &'a [(Drain, String)],
        snapshots: &BTreeMap<String, PathBuf>,
        listings: &mut Listings,
        turn: &mut Turn,
    ) -> Vec<(&'a Drain, &'a str, Drained)> {
        let mut groups = BTreeMap::<&str, Vec<usize>>::new();
        for (index, (_, host)) in lanes.iter().enumerate() {
            if snapshots.contains_key(host) {
                groups.entry(host).or_default().push(index);
            }
        }
        let mut read: Vec<Option<_>> = (0..lanes.len()).map(|_| None).collect();
        for (host, indices) in groups {
            let snapshot = &snapshots[host];
            let mut answered = 0;
            if indices.len() > 1 {
                let batch_lanes: Vec<_> = indices.iter().map(|&i| lanes[i].0.clone()).collect();
                let batch =
                    self.mailbox
                        .drain_cached(&self.config.request, &batch_lanes, host, snapshot);
                // A refusal after the last section invalidates the whole
                // reply. Otherwise the complete prefix still stands.
                if batch.refused.is_none() || batch.read.len() < indices.len() {
                    answered = batch.read.len();
                    for (&index, drained) in indices.iter().zip(batch.read) {
                        read[index] = Some(Ok(drained));
                    }
                }
            }
            for &index in &indices[answered..] {
                read[index] = Some(
                    self.mailbox
                        .drain(&lanes[index].0, Some(host), Some(snapshot)),
                );
            }
        }
        lanes
            .iter()
            .zip(read)
            .filter_map(|((lane, host), drained)| match drained? {
                Ok(drained) => Some((lane, host.as_str(), drained)),
                Err(refusal) if box_unfetched(&refusal) => {
                    let unread = Unread::Failed {
                        cause: refusal.to_string(),
                    }
                    .listed(|| {
                        let scripts = super::overseer::scripts_dir(&self.config.common_root);
                        listings
                            .entry(host.clone())
                            .or_insert_with(|| super::hosted::listing(&scripts, host))
                            .as_ref()
                            .map(|rows| super::hosted::listed_in(rows, &lane.item))
                            .map_err(Clone::clone)
                    });
                    // The lane's own close-out can take its sandbox before
                    // the overseer's close. Its mail rows stand for that close.
                    if matches!(unread, Unread::Gone { .. }) {
                        return None;
                    }
                    match current_hosted_lane(&self.config.fleet, &lane.item, |record| {
                        record.mail_host() == Some(host.as_str())
                    }) {
                        Ok(Some(_)) => turn.refuse(&lane.item, unread),
                        Ok(None) => {}
                        Err(cause) => turn.refuse(
                            &lane.item,
                            format!("{unread} fleet-read-failed cause={cause}"),
                        ),
                    }
                    None
                }
                Err(refusal) => {
                    turn.refuse(&lane.item, refusal);
                    None
                }
            })
            .collect()
    }

    /// Every lane box: the local lanes batched, hosted lanes batched per
    /// host, a replaced box read whole once; a lane whose read refuses is
    /// named and left for the next turn.
    fn lanes_turn(
        &mut self,
        tick: &Tick,
        turn: &mut Turn,
        reads: &super::hosted::PassReads,
    ) -> Result<Instant> {
        // A failed fleet read leaves no evidence of consecutive saturation.
        let prior_busy = std::mem::take(&mut self.busy_hosts);
        let fleet = fleet(&self.config.fleet, |intent| {
            intent.op == EffectOp::LaunchSession
                && intent.outcome == Outcome::Confirmed
                && intent.reconciled.is_none()
        })?;
        let mut local = Vec::new();
        let mut hosted = Vec::new();
        let mut bindings = BTreeMap::new();
        let mut hosted_lanes = BTreeMap::new();
        let scripts = super::overseer::scripts_dir(&self.config.common_root);
        let hosts = super::hosted::Hosts::in_pass(
            reads,
            &scripts,
            fleet
                .lanes
                .iter()
                .filter(|lane| super::hosted::needs_mail_root(lane)),
        );
        for observed in &fleet.lanes {
            let lane = observed;
            let rooted;
            let lane = if super::hosted::needs_mail_root(lane) {
                match hosts
                    .of(lane)
                    .and_then(|caps| reads.with_session_root(lane, &fleet.intents, caps))
                {
                    Ok(resolved) => {
                        rooted = resolved;
                        rooted.as_ref()
                    }
                    Err(cause) => {
                        turn.refuse(&lane.item, invalid(&lane.item, cause));
                        continue;
                    }
                }
            } else {
                lane
            };
            match readable(lane) {
                Ok(None) => {}
                Ok(Some((host, mut drain))) => {
                    let cursor = MailCursor::parse(tick.baseline.get(LANE_MAIL, &drain.item));
                    drain.after = cursor.announced;
                    bindings.insert(
                        drain.item.clone(),
                        Binding {
                            stamp: host.is_none().then(|| Binding::stamps(&drain)).flatten(),
                            host: host.clone(),
                            root: drain.root.clone(),
                            attempt: lane
                                .launch_attempt()
                                .or(lane.launched_at.as_deref())
                                .map(str::to_owned),
                            pending: true,
                        },
                    );
                    match host {
                        Some(host) => {
                            hosted_lanes.insert(observed.item.as_str(), observed);
                            hosted.push((drain, host));
                        }
                        None => local.push(drain),
                    }
                }
                Err(e) => turn.refuse(&lane.item, e),
            }
        }
        let full = self
            .reconciled
            .is_none_or(|at| tick.now.saturating_duration_since(at) >= MAIL_RECONCILE_INTERVAL);
        if full {
            self.reconciled = Some(tick.now);
        }
        let changed = self.source_changes(tick, turn, &hosted);
        let can_skip = |item: &str, binding: &Binding| {
            !full
                && tick.baseline.get(UNREAD_KIND, item).is_none()
                && tick
                    .baseline
                    .get(MAIL_BINDING, item)
                    .and_then(|row| serde_json::from_str(row).ok())
                    .is_some_and(|old| binding.matches(&old))
        };
        let mut skipped = BTreeSet::new();
        local.retain(|drain| {
            let binding = &bindings[&drain.item];
            let skip = binding.stamp.is_some() && can_skip(&drain.item, binding);
            if skip {
                skipped.insert(drain.item.clone());
            }
            !skip
        });
        hosted.retain(|(drain, host)| {
            let skip = !prior_busy.contains_key(host)
                && changed
                    .get(host)
                    .is_some_and(|items| !items.contains(&drain.item))
                && can_skip(&drain.item, &bindings[&drain.item]);
            if skip {
                skipped.insert(drain.item.clone());
            }
            !skip
        });
        let mut read: Vec<(Drain, Drained, Option<String>)> = self
            .drain_local(&local, turn)
            .into_iter()
            .map(|(lane, drained)| (lane, drained, None))
            .collect();
        let snapshots = self.snapshots(&hosted, &prior_busy, tick.now, turn);
        let mut listings = Listings::new();
        read.extend(
            self.drain_hosted(&hosted, &snapshots, &mut listings, turn)
                .into_iter()
                .map(|(lane, host, drained)| (lane.clone(), drained, Some(host.to_owned()))),
        );
        // A replacement is read whole, once: a second mismatch would not end.
        let mut again_local = Vec::new();
        let mut again_hosted = Vec::new();
        for (lane, drained, host) in &read {
            let cursor = MailCursor::parse(tick.baseline.get(LANE_MAIL, &lane.item));
            if replaced(
                cursor.announced,
                &cursor.first,
                drained.count,
                &drained.first,
            ) {
                let whole = Drain {
                    after: 0,
                    ..lane.clone()
                };
                match host {
                    Some(host) => again_hosted.push((whole, host.clone())),
                    None => again_local.push(whole),
                }
            }
        }
        let replaced_items: BTreeSet<&str> = again_local
            .iter()
            .chain(again_hosted.iter().map(|(d, _)| d))
            .map(|d| d.item.as_str())
            .collect();
        let mut reread: BTreeMap<String, Drained> = self
            .drain_local(&again_local, turn)
            .into_iter()
            .map(|(lane, drained)| (lane.item, drained))
            .collect();
        reread.extend(
            self.drain_hosted(&again_hosted, &snapshots, &mut listings, turn)
                .into_iter()
                .map(|(lane, _, drained)| (lane.item.clone(), drained)),
        );
        for (lane, mut drained, host) in read {
            // The row read before this turn's read, and `prior` 0 for a
            // replaced box read from its start.
            let cursor = MailCursor::parse(tick.baseline.get(LANE_MAIL, &lane.item));
            let was_replaced = replaced_items.contains(lane.item.as_str());
            let prior = if was_replaced {
                // Refused on the re-read: named above, nothing delivered.
                let Some(whole) = reread.remove(&lane.item) else {
                    continue;
                };
                drained = whole;
                0
            } else {
                cursor.announced
            };
            // A missed inbox read cannot settle which asks were answered.
            let Cursor::Read(lane_read) = drained.receipts.cursor else {
                continue;
            };
            let publication_retry = host.is_some_and(|host| {
                let observed = hosted_lanes[lane.item.as_str()];
                turn.route_publications(&lane.item, &mut drained.envelopes, |envelope| {
                    self.answer_publication(tick, &scripts, &lane, &host, observed, envelope, reads)
                })
            });
            let settled = self.lane_turn(
                tick,
                turn,
                &lane.item,
                &Read {
                    prior,
                    replaced: was_replaced,
                    count: drained.count,
                    first: &drained.first,
                    envelopes: &drained.envelopes,
                    publication_retry,
                },
                &drained.receipts,
                lane_read,
            );
            if settled && !publication_retry {
                bindings
                    .get_mut(&lane.item)
                    .expect("drained mailbox binding")
                    .pending = false;
            }
        }
        for item in tick.baseline.identities(MAIL_BINDING) {
            if !bindings.contains_key(&item) {
                turn.clear(tick.baseline, MAIL_BINDING, &item);
            }
        }
        for (item, binding) in bindings {
            if !skipped.contains(&item)
                && (!binding.pending || tick.baseline.get(MAIL_BINDING, &item).is_some())
            {
                turn.set(
                    tick.baseline,
                    MAIL_BINDING,
                    &item,
                    serde_json::to_string(&binding).expect("mail binding serializes"),
                );
            }
        }
        // The standing runner uses this earlier recheck instead of the
        // ordinary cadence it records from the end of the pass.
        let due = tick.now + self.config.interval;
        super::lock(&self.reports).due = Some(due);
        self.last_lane_turn = Some(tick.now);
        Ok(due)
    }

    fn source_changes(
        &self,
        tick: &Tick,
        turn: &mut Turn,
        hosted: &[(Drain, String)],
    ) -> BTreeMap<String, BTreeSet<String>> {
        let hosts = hosted
            .iter()
            .map(|(_, host)| host.clone())
            .collect::<BTreeSet<_>>();
        let (mut ready, supported, scheduled) = self
            .reports
            .try_lock()
            .ok()
            .map(|mut reports| {
                reports.hosts.clone_from(&hosts);
                reports.supported.retain(|host, _| hosts.contains(host));
                (
                    std::mem::take(&mut reports.ready),
                    reports.supported.clone(),
                    reports.due,
                )
            })
            .unwrap_or_default();
        let selection_wall = super::epoch(tick.clock);
        let scheduled = scheduled
            .filter(|&due| due <= tick.now && tick.now.saturating_duration_since(due) <= POLL);
        let mut changed = BTreeMap::new();
        for host in &hosts {
            let prior = tick.baseline.get(MAIL_SOURCE, host);
            if prior.is_none() && supported.get(host) != Some(&true) {
                continue;
            }
            let mut source = Source::read(tick.baseline, host);
            let chronological = source.wall.is_none_or(|past| past <= selection_wall);
            let items = if chronological {
                source.wall = Some(selection_wall);
                ready
                    .remove(host)
                    .and_then(|(due, report)| (Some(due) == scheduled).then_some(report).flatten())
                    .and_then(|report| source.changes(report, selection_wall))
            } else {
                None
            };
            if let Some(items) = items {
                changed.insert(host.clone(), items);
                source.fallback = false;
            } else {
                if !source.fallback {
                    let _ = writeln!(
                        std::io::stderr(),
                        "watch-changes-fallback host={host} kind=mail"
                    );
                }
                source.fallback = true;
            }
            turn.set(
                tick.baseline,
                MAIL_SOURCE,
                host,
                serde_json::to_string(&source).expect("mail report position serializes"),
            );
        }
        for host in tick.baseline.identities(MAIL_SOURCE) {
            if !hosts.contains(&host) {
                turn.clear(tick.baseline, MAIL_SOURCE, &host);
            }
        }
        changed
    }

    #[allow(
        clippy::disallowed_methods,
        clippy::too_many_arguments,
        reason = "the publication ask's one deadline bounds the whole same-pass response"
    )]
    fn answer_publication(
        &self,
        tick: &Tick,
        scripts: &Path,
        drain: &Drain,
        host: &str,
        observed: &Lane,
        envelope: &Envelope,
        reads: &super::hosted::PassReads,
    ) -> Result<bool> {
        let Some(request) = PublicationRequest::of(&drain.item, envelope) else {
            return Ok(false);
        };
        let wall = tick
            .clock
            .wall()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(unread_publication)?
            .as_secs();
        let Some(left) = publication_time_left(envelope.at.as_deref(), wall, self.config.interval)
        else {
            // No publisher is still waiting on an expired technical ask.
            return Ok(true);
        };
        let deadline = tick.clock.now() + left;
        let remaining = || {
            let left = deadline.saturating_duration_since(tick.clock.now());
            (!left.is_zero()).then_some(left)
        };
        if remaining().is_none() {
            return Ok(true);
        }
        let gh = super::github::BudgetedReader::public(
            &self.publication_gh,
            tick.clock,
            deadline,
            "mail",
        );
        let mut mailbox_verified = false;
        let evidence = shared_publication_evidence(
            &self.config.fleet,
            &drain.item,
            &Env::system()?,
            |publisher, scoped, intents| {
                mailbox_verified = publisher.status == LaneStatus::Running
                    && !publisher.read_only
                    && publisher.mail_host() == Some(host)
                    && publisher
                        .repo
                        .as_deref()
                        .is_some_and(|repo| repo.eq_ignore_ascii_case(&request.repo))
                    && super::hosted::same_mailbox_root(observed, publisher, intents, &drain.root);
                if !mailbox_verified {
                    return Err(crate::Error::Artifact {
                        key: "publication-mailbox-mismatch",
                        cause: request.item.clone(),
                    });
                }
                if scoped {
                    self.verify_publication(scripts, host, &drain.root, &request, remaining)?;
                }
                Ok(())
            },
            |holder, reference, intents| {
                pushed_holder_tip(
                    scripts,
                    &gh,
                    &request.repo,
                    holder,
                    reference,
                    intents,
                    (reads, remaining),
                )
            },
        );
        // Sender registration is the authority for a bound negative answer.
        if !mailbox_verified {
            return match evidence {
                Err(Error::Artifact {
                    key: "publication-mailbox-mismatch",
                    ..
                })
                | Ok(None) => Ok(false),
                Err(error) => Err(error),
                Ok(Some(_)) => Err(unread_publication("publisher-mailbox-unverified")),
            };
        }
        let evidence = match evidence {
            Ok(Some(evidence)) => Ok(evidence),
            Ok(None) => Err(unread_publication("publisher-record-unavailable")),
            Err(error) => Err(error),
        };
        let Some(left) = remaining() else {
            return Ok(true);
        };
        self.mailbox
            .clone()
            .bounded(left.min(crate::mailbox::BOUND))
            .answer_shared_publication(
                &self.config.common_root,
                drain,
                host,
                envelope.id(),
                request,
                evidence,
            )?;
        Ok(true)
    }

    fn verify_publication(
        &self,
        scripts: &Path,
        host: &str,
        root: &Path,
        request: &PublicationRequest,
        remaining: impl Fn() -> Option<Duration>,
    ) -> Result<()> {
        let root = root
            .to_str()
            .ok_or_else(|| unread_publication("publisher-mail-root-invalid"))?;
        let attached = super::hosted::worktree_head_evidence_bounded(
            scripts,
            host,
            &request.item,
            root,
            false,
            remaining,
        )
        .map_err(unread_publication)?
        .ok_or_else(|| unread_publication("publisher-head-detached"))?;
        if attached.head != request.head
            || holder_branch(&self.config.fleet, &request.item)?
                .is_some_and(|branch| branch != attached.branch)
        {
            return Err(unread_publication("publisher-head-mismatch"));
        }
        if !publication_destination(request, &attached.branch) {
            return Err(unread_publication("publisher-ref-mismatch"));
        }
        Ok(())
    }

    /// One provider snapshot per host the hosted lanes name, the files each
    /// lane's drain reads, made once per pass: the directory of each host
    /// whose snapshot was written, a failed batch among them, which the
    /// drain refuses by its own reading. A busy host is omitted from the
    /// drain, and a directory write failure is reported for its lanes.
    fn snapshots(
        &mut self,
        hosted: &[(Drain, String)],
        prior_busy: &BTreeMap<String, Instant>,
        now: Instant,
        turn: &mut Turn,
    ) -> BTreeMap<String, PathBuf> {
        let mut files: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
        for (lane, host) in hosted {
            let rows = files.entry(host.as_str()).or_default();
            for name in SNAPSHOT_FILES {
                let path = format!("{}/tmp/lane-mail/{}/{name}", lane.root.display(), lane.item);
                rows.push((lane.item.clone(), path));
            }
        }
        let mut dirs = BTreeMap::new();
        for (n, (host, rows)) in files.into_iter().enumerate() {
            let dir = self.config.snapshots.join(n.to_string());
            match crate::provider::snapshot(host, &rows, &dir, SNAPSHOT_TAG) {
                Ok(crate::provider::Snapshot::Written) => {
                    dirs.insert(host.to_owned(), dir);
                }
                Ok(crate::provider::Snapshot::Busy(cause)) => {
                    let since = prior_busy.get(host).copied().unwrap_or(now);
                    self.busy_hosts.insert(host.to_owned(), since);
                    let delay = self
                        .config
                        .interval
                        .max(POLL)
                        .saturating_mul(self.config.mark_repeat.saturating_sub(1));
                    if now.saturating_duration_since(since) >= delay {
                        turn.refuse("read-many", format!("host={host} {cause}"));
                    }
                }
                Err(e) => {
                    for (lane, _) in hosted.iter().filter(|(_, h)| h == host) {
                        turn.refuse(
                            &lane.item,
                            format!(
                                "snapshot-unwritten host={host} path={} cause={e}",
                                dir.display()
                            ),
                        );
                    }
                }
            }
        }
        dirs
    }

    /// One lane's drain rendered.
    fn lane_turn(
        &self,
        tick: &Tick,
        turn: &mut Turn,
        item: &str,
        read: &Read<'_>,
        receipts: &Receipts,
        lane_read: u64,
    ) -> bool {
        let interval = self.config.interval.max(POLL);
        let stored = DirectiveRow::parse(tick.baseline.get(DIRECTIVE, item), interval);
        // The wake's slot: the lane's box past its own cursor.
        if receipts.count > lane_read {
            let newest = receipts
                .directives
                .iter()
                .rev()
                .find(|d| d.line > lane_read)
                .map(|d| (d.line, d.id.as_str()));
            turn.set(
                tick.baseline,
                UNREAD_KIND,
                item,
                unread_value(newest, receipts.count),
            );
        } else {
            turn.clear(tick.baseline, UNREAD_KIND, item);
        }
        let mut row = match stored {
            None => DirectiveRow {
                read_at: lane_read,
                unread_at: 0,
                eligible_ms: 0,
                first: String::new(),
            },
            Some(stored) => stored,
        };
        let mut hold_directives = false;
        if !receipts.first.is_empty() && !row.first.is_empty() && receipts.first != row.first {
            row.read_at = 0;
            row.unread_at = 0;
            row.eligible_ms = 0;
        } else if lane_read < row.read_at {
            hold_directives = true;
        }
        turn.say_lane(tick.baseline, item, read);
        if hold_directives {
            return false;
        }
        // Only an eligible receipt read credits time. A long or missing
        // turn cannot make up for the reads that did not settle in it.
        let elapsed = self.last_lane_turn.map_or(interval, |last| {
            tick.now.saturating_duration_since(last).min(interval)
        });
        row.eligible_ms = row.eligible_ms.saturating_add(elapsed.as_millis());
        let repeat = row.eligible_ms >= interval.as_millis() * u128::from(self.config.mark_repeat);
        let mut standing = false;
        let mut reported = false;
        let unread = self.config.unread.as_secs();
        for directive in &receipts.directives {
            if directive.line <= lane_read {
                if directive.line > row.read_at {
                    turn.events.push(Event::DirectiveRead {
                        item: item.to_owned(),
                        id: directive.id.clone(),
                    });
                }
            } else if let Some(age) = directive
                .at
                .and_then(|at| tick.wall.checked_sub(at))
                .filter(|age| *age >= unread && (directive.line > row.unread_at || repeat))
            {
                turn.events.push(Event::DirectiveUnread {
                    item: item.to_owned(),
                    id: directive.id.clone(),
                    age,
                });
                if directive.line > row.unread_at {
                    row.unread_at = directive.line;
                }
                reported = true;
            } else if directive.line <= row.unread_at {
                standing = true;
            }
        }
        if !standing || reported {
            row.eligible_ms = 0;
        }
        row.read_at = lane_read;
        if !receipts.first.is_empty() {
            row.first = receipts.first.clone();
        }
        turn.set(tick.baseline, DIRECTIVE, item, row.render());
        true
    }

    /// Close due decisions that do not need a tracker read. The next
    /// mailbox read reports each close.
    fn resolve_due_asks(&self, turn: &mut Turn) {
        let asks = match self.mailbox.due_owner_asks(&self.config.common_root) {
            Ok(asks) => asks,
            Err(refusal) => return turn.refuse(OVERSEER_TARGET, refusal),
        };
        for ask in asks {
            let id = ask.id();
            if id.is_empty() || ask.needs_tracker_for_deadline(self.config.tracker_asks) {
                continue;
            }
            match self.mailbox.resolve_default(&self.config.common_root, id) {
                Ok(Resolved::Closed { .. } | Resolved::Already { .. } | Resolved::Deferred) => {}
                Err(refusal) => turn.refuse(OVERSEER_TARGET, format!("ask={id} {refusal}")),
            }
        }
    }

    /// The overseer's box past the line announced, or past the lead's own
    /// cursor where no row stands, a replaced box from its
    /// start, each envelope by the class table; the row moves to the count
    /// read (announced, never acknowledged), and the wake's slot
    /// follows the lead's own cursor. One read serves both: it starts at
    /// the lower of the two cursors.
    fn overseer_turn(&self, baseline: &Baseline, wall: u64, turn: &mut Turn) {
        let root = &self.config.common_root;
        let read = match cursor_count(&self.config.overseer_cursor()) {
            Ok(n) => n,
            Err(cause) => return turn.refuse(OVERSEER_TARGET, cause),
        };
        let row = baseline.get(LANE_MAIL, OVERSEER);
        let cursor = MailCursor::parse(row);
        // No row is a first start: the lines through the lead's own cursor
        // were handled, so only those past it are news.
        let first_start = row.is_none();
        let mut announced = if first_start { read } else { cursor.announced };
        let after = announced.min(read);
        let mut events: BoxEvents = match self.mailbox.box_events(root, after) {
            Ok(events) => events,
            Err(refusal) => return turn.refuse(OVERSEER_TARGET, refusal),
        };
        let mut was_replaced = false;
        if replaced(cursor.announced, &cursor.first, events.count, &events.first) {
            was_replaced = true;
            announced = 0;
            if after != 0 {
                events = match self.mailbox.box_events(root, 0) {
                    Ok(events) => events,
                    Err(refusal) => return turn.refuse(OVERSEER_TARGET, refusal),
                };
            }
        }
        let past = |line: Option<u64>, n: u64| line.is_some_and(|l| l > n);
        let mut lines = Vec::new();
        let mut stops = Vec::new();
        for envelope in events.envelopes.iter().filter(|e| past(e.line, announced)) {
            match classify(OVERSEER, envelope) {
                Ok(Some(event)) => {
                    lines.push(event);
                    payload(envelope, &mut lines);
                }
                Ok(None) => {}
                Err(e) => return turn.refuse(OVERSEER_TARGET, e),
            }
            if let Some((item, stop)) = ended::notice(envelope, wall) {
                stops.push(ended::stop_change(&item, &stop));
            }
        }
        turn.changes.extend(stops);
        turn.events.extend(lines);
        // A first start's cursor past the box's lines still records the
        // count, or a line landing below that cursor would never be news.
        if was_replaced || first_start || events.count >= announced {
            turn.set(
                baseline,
                LANE_MAIL,
                OVERSEER,
                MailCursor {
                    announced: events.count,
                    first: events.first.clone(),
                }
                .render(),
            );
        }
        if let Some(unread) = controller_unread(read, &events) {
            turn.set(baseline, UNREAD_KIND, OVERSEER_TARGET, unread);
        } else {
            turn.clear(baseline, UNREAD_KIND, OVERSEER_TARGET);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the row's gate files advance the injected clock only after the fake provider reaches each ordinary read"
    )]
    fn registered_mail_uses_the_start_recheck_and_checks_heartbeat_at_selection() {
        use agent_runtime::clock::{Clock, SystemClock};
        use agent_runtime::process::Identity;
        use agent_runtime::settings::Roots;
        use serde_json::json;
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        struct ClockAt(Instant, Mutex<u64>);
        impl Clock for ClockAt {
            fn now(&self) -> Instant {
                self.0 + Duration::from_secs(*super::super::lock(&self.1))
            }
            fn wall(&self) -> SystemTime {
                UNIX_EPOCH + Duration::from_secs(1_000 + *super::super::lock(&self.1))
            }
            fn sleep(&self, _: Duration) {
                unreachable!("the test drives the registered calls")
            }
        }

        // Only ends a hung run: no assertion rests on how soon a program starts.
        fn await_fixture(mut ready: impl FnMut() -> bool) {
            let timeout = SystemClock.now() + Duration::from_secs(100);
            while !ready() {
                assert!(
                    SystemClock.now() < timeout,
                    "the provider did not reach its gate"
                );
                SystemClock.sleep(Duration::from_millis(5));
            }
        }

        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = Paths::of(&root.join(agent_runtime::record::FLEET_FILE_NAME)).unwrap();
        let provider = root.join("provider");
        crate::write_executable(
            &provider,
            r#"#!/usr/bin/env python3
import atexit, json, pathlib, sys, time
root = pathlib.Path(__file__).parent
sent = None
def ended():
    # Every end of the program but the watch's kill at its limit.
    (root / "ended.new").write_text(json.dumps({"at": time.time(), "reply": sent}))
    (root / "ended.new").replace(root / "ended")
def gate(name):
    if (root / ("hold-" + name)).exists():
        (root / ("at-" + name)).touch()
        deadline = time.monotonic() + 100
        while (root / ("hold-" + name)).exists():
            if time.monotonic() >= deadline:
                sys.exit(1)
            time.sleep(0.005)
verb, *args = sys.argv[1:]
if verb == "capabilities":
    if not args:
        gate("root")
    print("kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=verb" + ("\twatch-changes=verb" if args else ""))
elif verb == "watch-changes":
    atexit.register(ended)
    report = json.loads((root / "report").read_text())
    report["since"] = args[1]
    time.sleep(float((root / "watch-delay").read_text()))
    line = json.dumps(report)
    print(line, flush=True)
    sent = line
elif verb == "read-many":
    with (root / "snapshots").open("a") as log:
        log.write("read\n")
    gate("snapshot")
    print(json.dumps([dict(row, status=2, data="", error="") for row in json.load(sys.stdin)]))
"#,
        );
        let set_lanes = |missing_root| {
            let mut lanes = vec![json!({
                "item":"KEN-1", "host":provider, "kind":"ssh", "harness":"claude",
                "status":"running", "mail_root": root
            })];
            if missing_root {
                lanes.push(json!({
                    "item":"KEN-2", "host":provider, "kind":"ssh", "harness":"claude",
                    "status":"running"
                }));
            }
            fs::write(
                &paths.state,
                json!({"issue_id":"oversee", "lanes":lanes}).to_string(),
            )
            .unwrap();
        };
        set_lanes(false);
        let clock = ClockAt(SystemClock.now(), Mutex::new(0));
        let set_time = |at| *super::super::lock(&clock.1) = at;
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let interval = Duration::from_secs(20);
        let mut runner = Runner::new(
            paths.clone(),
            &clock,
            &settings,
            super::super::Flags {
                interval,
                max_loops: 5,
                since: None,
                repos: Vec::new(),
                fresh: false,
            },
            Identity {
                pid: std::process::id(),
                start: "test".into(),
            },
            super::super::Recorded {
                pane: "none".into(),
                script: "test".into(),
                cwd: root.display().to_string(),
            },
        )
        .unwrap();
        let mut config = Config::of(&settings, &paths).unwrap();
        config.interval = interval;
        let duty = MailDuty::new(
            Mailbox::new(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mailbox/scripts/lane-mail"),
            ),
            config,
        );
        let reports = Arc::clone(&duty.reports);
        register_duty(&mut runner, duty);
        let owner = runner.owner_mail.as_mut().unwrap();
        let (_, mail) = runner
            .bodies
            .iter_mut()
            .find(|(duty, _)| *duty == Duty::Mail)
            .unwrap();
        fn tick<'a>(clock: &'a ClockAt, baseline: &'a Baseline) -> Tick<'a> {
            Tick {
                duty: Duty::Mail,
                now: clock.now(),
                wall: super::super::epoch(clock),
                baseline,
                clock,
            }
        }
        let host = provider.to_str().unwrap();
        // The capability question's one-second limit is no fact of this row.
        super::super::lock(&reports)
            .supported
            .insert(host.into(), true);
        let mut baseline = Baseline::default();
        baseline.apply(Change::Set {
            kind: MAIL_SOURCE.into(),
            identity: host.into(),
            value: json!({"position":"a:0", "fallback":false}).to_string(),
        });
        for (start, finish, heartbeat, delay, root_hold, expected_reads) in [
            (0, 2, 0, "0", false, 1),
            (21, 21, 986, "1.25", false, 1),
            (41, 43, 1_007, "0", true, 2),
            (61, 61, 1_060, "10", false, 3),
        ] {
            if start > 0 {
                // The first eligible turn starts one poll late. Kick at
                // T−2 from the scheduled recheck in all three cases.
                let kick = start - if start == 21 { 3 } else { 2 };
                for (at, lead) in [(kick - 1, false), (kick, true)] {
                    set_time(at);
                    assert_eq!(
                        requests(&reports, &tick(&clock, &baseline)).is_some(),
                        lead,
                        "a report leads the recheck by its two-second limit"
                    );
                }
                let report = json!({
                    "since":"a:0", "position":"a:0",
                    "mail":{"complete":true, "as_of":heartbeat, "items":[]}
                });
                fs::write(root.join("report"), report.to_string()).unwrap();
                fs::write(root.join("watch-delay"), delay).unwrap();
                let record = root.join("ended");
                if let Err(e) = fs::remove_file(&record) {
                    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
                }
                let (kicked, wall) = (SystemClock.now(), SystemClock.wall());
                // The owner polls on: a kick starts nothing while the last
                // batch's thread is still ending.
                await_fixture(|| {
                    owner(&tick(&clock, &baseline), &hosted::PassReads::default()).unwrap();
                    super::super::lock(&reports).ready.contains_key(host)
                });
                let waited = SystemClock.now().saturating_duration_since(kicked);
                // A provider that ended by itself sent this report whole,
                // at any speed.
                let ended = match fs::read(&record) {
                    Ok(record) => {
                        let record: serde_json::Value = serde_json::from_slice(&record).unwrap();
                        let reply = record["reply"].as_str().unwrap_or_default();
                        assert_eq!(
                            serde_json::from_str::<serde_json::Value>(reply).ok(),
                            Some(report.clone()),
                            "the provider ended without its report"
                        );
                        let wall = wall.duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
                        Some(record["at"].as_f64().unwrap() - wall)
                    }
                    Err(e) => {
                        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
                        None
                    }
                };
                let mut reports = super::super::lock(&reports);
                let (_, answer) = reports.ready.get_mut(host).unwrap();
                if delay == "10" {
                    assert!(answer.is_none(), "a report past its limit was used");
                } else if answer.is_none() {
                    // Only the watch's limit on a slow provider excuses an
                    // absent answer. One that ended in the first half of the
                    // limit left the watch as long again to read it.
                    assert!(
                        waited >= Duration::from_secs(2) && ended.is_none_or(|after| after >= 1.0),
                        "a report was lost"
                    );
                    // The cut under test takes the report the provider
                    // would have sent.
                    writeln!(
                        std::io::stderr(),
                        "registered-mail: late-report cut={start} report=supplied"
                    )
                    .unwrap();
                    *answer = Some(serde_json::from_value(report).unwrap());
                }
            }
            set_time(start);
            set_lanes(root_hold);
            let gate = if root_hold { "root" } else { "snapshot" };
            let hold = root.join(format!("hold-{gate}"));
            let advance = start != finish;
            if advance {
                fs::write(&hold, "").unwrap();
            }
            let produced = thread::scope(|scope| {
                if advance {
                    scope.spawn(|| {
                        await_fixture(|| root.join(format!("at-{gate}")).exists());
                        set_time(finish);
                        fs::remove_file(&hold).unwrap();
                    });
                }
                mail(&tick(&clock, &baseline), &hosted::PassReads::default()).unwrap()
            });
            assert_eq!(
                produced.next_due,
                Some(clock.0 + Duration::from_secs(start + 20))
            );
            for change in produced.changes {
                baseline.apply(change);
            }
            baseline.apply(Change::Pass {
                duty: Duty::Mail,
                at: 1_000 + finish,
            });
            assert_eq!(
                fs::read_to_string(root.join("snapshots"))
                    .unwrap()
                    .lines()
                    .count(),
                expected_reads
            );
        }
    }

    #[test]
    fn publication_replies_keep_ordinary_questions_visible_and_retry_failed_sends() {
        let item = "KEN-1";
        let ask = |id: &str, from: &str, text: String| Envelope {
            id: Some(id.to_owned()),
            kind: Some("ask".to_owned()),
            from: Some(from.to_owned()),
            text: Some(text),
            ..Envelope::default()
        };
        let request = serde_json::json!({
            "kind": "shared-publication",
            "item": item,
            "repo": "owner/repo",
            "ref": "refs/heads/ken-1",
            "head": "a".repeat(40),
            "transport": {"kind": "branch"},
        });
        let mut ordinary_with_extra = request.clone();
        ordinary_with_extra["question"] = "Proceed with this publication?".into();
        for fails in [false, true] {
            let baseline = Baseline::default();
            let mut turn = Turn::default();
            let mut envelopes = vec![
                ask("ordinary-before", item, "Review the change?".to_owned()),
                ask("technical", item, request.to_string()),
                ask("other-sender", "KEN-2", request.to_string()),
                ask("extra-field", item, ordinary_with_extra.to_string()),
            ];
            let mut attempted = Vec::new();
            let publication_retry = turn.route_publications(item, &mut envelopes, |envelope| {
                if PublicationRequest::of(item, envelope).is_none() {
                    return Ok(false);
                }
                attempted.push(envelope.id().to_owned());
                if fails {
                    Err(unread_publication("fixture"))
                } else {
                    Ok(true)
                }
            });
            turn.say_lane(
                &baseline,
                item,
                &Read {
                    prior: 0,
                    replaced: false,
                    count: 4,
                    first: "ordinary-before",
                    envelopes: &envelopes,
                    publication_retry,
                },
            );
            let questions: Vec<&str> = turn
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::LaneQuestion { id, .. } => Some(id.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(attempted, ["technical"]);
            assert!(questions.contains(&"ordinary-before"));
            assert!(questions.contains(&"other-sender"));
            assert!(questions.contains(&"extra-field"));
            assert_eq!(questions.contains(&"technical"), fails);
            assert_eq!(turn.refused.is_empty(), !fails);
            assert_eq!(turn.changes.is_empty(), fails);
        }
    }

    #[test]
    fn prepared_publication_keeps_its_configured_base_ref() {
        let mut request = serde_json::json!({
            "kind": "shared-publication", "item": "KEN-1", "repo": "owner/repo",
            "ref": "refs/heads/release", "head": "a".repeat(40),
            "transport": {"kind": "prepared-base", "base": "b".repeat(40)},
        });
        assert!(publication_destination(
            &serde_json::from_value(request.clone()).unwrap(),
            "ken-1"
        ));
        request["transport"] = serde_json::json!({"kind": "branch"});
        assert!(!publication_destination(
            &serde_json::from_value(request).unwrap(),
            "ken-1"
        ));
    }

    #[test]
    fn branch_publication_reaches_the_attached_branch_or_a_rounds_recovery_ref() {
        let round = "1797280241831519712-19403";
        for (reference, admitted) in [
            ("refs/heads/ken-1".to_owned(), true),
            (format!("refs/heads/recovery/ken-1-review-{round}"), true),
            (format!("refs/heads/recovery/ken-1-save-{round}"), true),
            (format!("refs/heads/recovery/ken-2-save-{round}"), false),
            ("refs/heads/recovery/ken-1-save-latest".to_owned(), false),
            (format!("refs/heads/recovery/ken-1-stash-{round}"), false),
            ("refs/heads/main".to_owned(), false),
        ] {
            let request = serde_json::json!({
                "kind": "shared-publication", "item": "KEN-1", "repo": "owner/repo",
                "ref": reference, "head": "a".repeat(40), "transport": {"kind": "branch"},
            });
            assert_eq!(
                publication_destination(&serde_json::from_value(request).unwrap(), "ken-1"),
                admitted,
                "{reference}"
            );
        }
    }

    #[test]
    fn publication_evidence_budget_expires_with_the_publisher_wait() {
        let now = 1_769_700_000;
        let stamp = |at| agent_runtime::clock::iso_utc(at);
        let limit = PUBLICATION_WAIT.as_secs();
        for (at, remaining) in [
            (Some(stamp(now)), Some(PUBLICATION_WAIT)),
            (Some(stamp(now + 1)), Some(PUBLICATION_WAIT)),
            (Some(stamp(now + limit + 1)), None),
            (None, None),
        ] {
            assert_eq!(
                publication_time_left(at.as_deref(), now, Duration::ZERO),
                remaining
            );
        }
        // The turn before reconciliation can start just short of its threshold.
        for (interval, full_read) in [(0, 300), (20, 320), (299, 599)] {
            let interval = Duration::from_secs(interval);
            assert_eq!(
                publication_time_left(Some(&stamp(now - full_read)), now, interval),
                Some(PUBLICATION_WAIT)
            );
            assert_eq!(
                publication_time_left(Some(&stamp(now - full_read - limit + 1)), now, interval),
                Some(Duration::from_secs(1))
            );
            assert_eq!(
                publication_time_left(Some(&stamp(now - full_read - limit)), now, interval),
                None
            );
        }
    }

    /// The class table on real envelopes: each class and kind to its line,
    /// a stray answer to none, a class the rule does not define refused.
    #[test]
    fn the_class_table_renders_each_line() {
        let env = |json: &str| -> Envelope { serde_json::from_str(json).unwrap() };
        let rows = [
            (
                "overseer",
                r#"{"id":"m-9","kind":"answer","re":"a-7","by":"text","mail_class":"resolution"}"#,
                Some("EVENT owner-ask-resolved a-7 by=text id=m-9"),
            ),
            (
                "overseer",
                r#"{"id":"m-10","kind":"resolution","re":"a-7","by":"explicit","mail_class":"close"}"#,
                Some("EVENT owner-ask-closed a-7 by=explicit"),
            ),
            (
                "overseer",
                r#"{"id":"m-9","kind":"directive","from":"owner","mail_class":"owner-note"}"#,
                Some("EVENT owner-note m-9"),
            ),
            (
                "overseer",
                r#"{"id":"m-9","kind":"data","from":"owner","source":"mail-watch","mail_class":"data"}"#,
                Some("EVENT data-note m-9 source=mail-watch"),
            ),
            (
                "overseer",
                r#"{"id":"m-9","kind":"directive","from":"overseer:other","mail_class":"peer"}"#,
                Some("EVENT peer-note other m-9 kind=directive"),
            ),
            (
                "overseer",
                r#"{"id":"m-9","kind":"answer","from":"overseer:other","re":"m-2","mail_class":"peer"}"#,
                Some("EVENT peer-note other m-9 kind=answer re=m-2"),
            ),
            (
                "overseer",
                r#"{"id":"m-9","kind":"answer","mail_class":"stray"}"#,
                None,
            ),
            (
                "KEN-1",
                r#"{"id":"m-9","kind":"ask","text":"Cut?","options":["cut","keep"]}"#,
                Some("EVENT lane-question KEN-1 m-9"),
            ),
            (
                "KEN-1",
                r#"{"id":"m-9","kind":"notice"}"#,
                Some("EVENT lane-notice KEN-1 m-9"),
            ),
            (
                "KEN-1",
                r#"{"id":"m-9","kind":"directive"}"#,
                Some("EVENT lane-notice KEN-1 m-9"),
            ),
            (
                "KEN-1",
                r#"{"kind":"notice"}"#,
                Some("EVENT lane-notice KEN-1 "),
            ),
        ];
        for (item, json, line) in rows {
            let got = classify(item, &env(json)).unwrap().map(|e| e.render());
            assert_eq!(got.as_deref(), line, "{item} {json}");
        }
        let unknown = env(r#"{"id":"m-9","kind":"answer","mail_class":"other"}"#);
        assert!(classify("overseer", &unknown).is_err());
        let absent = env(r#"{"id":"m-9","kind":"answer"}"#);
        assert!(classify("overseer", &absent).is_err());
        // The payload: text line by line, an empty line kept, options after.
        let mut events = Vec::new();
        payload(
            &env(
                r#"{"id":"m-9","kind":"ask","text":"EVENT merged 9\n\nlast","options":["cut","keep"]}"#,
            ),
            &mut events,
        );
        assert_eq!(
            events.iter().map(Event::render).collect::<Vec<_>>(),
            vec!["  EVENT merged 9", "  ", "  last", "  options: cut, keep"]
        );
        let mut events = Vec::new();
        payload(
            &env(r#"{"id":"m-9","kind":"notice","text":""}"#),
            &mut events,
        );
        assert!(events.is_empty());
    }

    /// A close's observation says its lane's last mail as a drain says it,
    /// each line with its payload, and moves the lane's cursor to the count
    /// the close read; an observation with no mail says nothing and moves
    /// nothing.
    #[test]
    fn a_closes_last_mail_is_said_as_a_drain_and_moves_the_lanes_cursor() {
        let observation = serde_json::json!({"host_close": "standing", "mail": {
            "count": 3, "first": "a-1", "envelopes": [
                {"id": "n-2", "kind": "notice", "text": "result: done"},
                {"id": "a-3", "kind": "ask", "text": "Cut?", "options": ["cut", "keep"]}]}});
        let baseline = Baseline::default();
        let (mut events, mut changes) = (Vec::new(), Vec::new());
        closing_mail(
            "KEN-1",
            Some(&observation),
            &baseline,
            &mut events,
            &mut changes,
        );
        assert_eq!(
            events.iter().map(Event::render).collect::<Vec<_>>(),
            [
                "EVENT lane-notice KEN-1 n-2",
                "  result: done",
                "EVENT lane-question KEN-1 a-3",
                "  Cut?",
                "  options: cut, keep",
            ]
        );
        assert_eq!(
            changes,
            [Change::Set {
                kind: LANE_MAIL.to_owned(),
                identity: "KEN-1".to_owned(),
                value: "3 a-1".to_owned(),
            }]
        );
        let (mut events, mut changes) = (Vec::new(), Vec::new());
        let none = serde_json::json!({"host_close": "kept=none"});
        closing_mail("KEN-1", Some(&none), &baseline, &mut events, &mut changes);
        closing_mail("KEN-1", None, &baseline, &mut events, &mut changes);
        assert!(events.is_empty() && changes.is_empty());

        for (cursor, ambiguous) in [("2 a-1", true), ("3 a-1", false), ("4 a-1", false)] {
            let mut baseline = Baseline::default();
            baseline.apply(Change::Set {
                kind: LANE_MAIL.to_owned(),
                identity: "KEN-1".to_owned(),
                value: cursor.to_owned(),
            });
            let mut events = Vec::new();
            closing_mail(
                "KEN-1",
                Some(&observation),
                &baseline,
                &mut events,
                &mut changes,
            );
            assert!(changes.is_empty(), "{cursor}: {changes:?}");
            if ambiguous {
                assert!(matches!(events.as_slice(), [Event::Tail(line)] if
                    line.starts_with("closing-mail-position-unread item=KEN-1 ")));
            } else {
                assert!(events.is_empty(), "{cursor}: {events:?}");
            }
        }
    }

    /// The rows' wire forms: a replacement is judged by its first id and
    /// count, a directive row short of its counts reads as none, and the wake
    /// slot's value is the newest line's id or its number.
    #[test]
    fn a_replacement_and_a_directive_row_read_by_their_wire_forms() {
        assert!(!replaced(0, "", 5, "x"), "nothing drained yet");
        assert!(!replaced(3, "a", 0, ""), "a read finding no line");
        assert!(replaced(3, "a", 3, "b"), "another first id");
        assert!(!replaced(3, "a", 1, "a"), "the same first id, shorter");
        assert!(replaced(3, "", 2, "b"), "no first recorded, fewer lines");
        assert!(!replaced(3, "", 3, "b"), "no first recorded, as many");
        let parse = |value| DirectiveRow::parse(value, Duration::from_secs(20));
        let row = parse(Some("4 2:3 d-1")).unwrap();
        assert_eq!(
            (row.read_at, row.unread_at, row.eligible_ms),
            (4, 2, 60_000)
        );
        assert_eq!(row.first, "d-1");
        assert_eq!(row.render(), "4 2:60000ms d-1");
        assert_eq!(parse(Some("4 2:60000ms d-1")).unwrap().eligible_ms, 60_000);
        let short = parse(Some("4 2 d-1")).unwrap();
        assert_eq!(
            (short.read_at, short.unread_at, short.eligible_ms),
            (4, 2, 0)
        );
        assert!(parse(Some("x 2:3 d-1")).is_none());
        assert!(parse(None).is_none());
        assert_eq!(MailCursor::parse(Some("7 a-1")).announced, 7);
        assert_eq!(MailCursor::parse(Some("7")).announced, 7);
        assert_eq!(MailCursor::parse(Some("seven a-1")).announced, 0);
        assert_eq!(MailCursor::parse(None).render(), "0 ");
        assert_eq!(unread_value(Some((3, "d-3")), 3), "d-3");
        assert_eq!(
            unread_value(Some((2, "d-2")), 3),
            "3",
            "a later line the read has no id for"
        );
        assert_eq!(
            unread_value(Some((3, "")), 3),
            "3",
            "an id outside the alphabet"
        );
        assert_eq!(unread_value(None, 3), "3");
    }
}
