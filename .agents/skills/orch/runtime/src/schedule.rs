//! The standing scheduler's due times and the one clock: every duty has its
//! own cadence and due time, with verification following GitHub's slot
//! where both duties run. Mail activity never resets the heartbeat.
//!
//! The logic reads no clock of its own. The runner (`watch`) passes the
//! instant it is acting at, so a test drives a schedule with instants it
//! chooses and asserts ordering without waiting. agent-runtime's
//! `clock::Clock` is the one clock every wait and every wall-clock moment
//! of the runtime reads: `main.rs` builds it and hands it to the operation
//! handle and the runner alike, so a test supplies one fake and drives both.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The duties the fleet watch runs on one clock: the mail turn, the pane and
/// process observations, tracker work, verification, the report check, the
/// reconcile of every open intent and the heartbeat. The
/// serialized word is [`Duty::word`], the key of a duty's baseline row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Duty {
    Mail,
    NativeObservation,
    Tracker,
    Verification,
    Report,
    Reconcile,
    Heartbeat,
    // The wake of a lead or lane idle with unread mail, on the mail
    // cadence, on the shared thread, last in the tie order.
    Wake,
    // The GitHub inventories: the merged index,
    // the parked dependency, the refresh and main-branch incidents, the
    // reducer pass, the alerts and the outside contributions, on the long
    // cadence, on the shared thread, after the tracker so a pass reads the
    // tracker's verdicts first; its refusal discards no tracker news. The
    // word is one, `github`, which the case rule would split.
    #[serde(rename = "github")]
    GitHub,
    // The retention duty: each ended lane's paths judged by their own
    // recorded end, on the long cadence, on the shared thread, last in the
    // tie order.
    Retention,
}

impl Duty {
    /// Every duty, in the order a tie between equal due times is broken.
    pub const ALL: [Duty; 10] = [
        Duty::Mail,
        Duty::NativeObservation,
        Duty::Tracker,
        Duty::GitHub,
        Duty::Verification,
        Duty::Report,
        Duty::Reconcile,
        Duty::Heartbeat,
        Duty::Wake,
        Duty::Retention,
    ];

    fn slot(self) -> Self {
        if self == Self::Verification {
            Self::GitHub
        } else {
            self
        }
    }

    pub(crate) fn is_long(self) -> bool {
        matches!(self.cadence_kind(), CadenceKind::Long)
    }

    fn cadence_kind(self) -> CadenceKind {
        match self {
            Self::NativeObservation
            | Self::Tracker
            | Self::Verification
            | Self::Report
            | Self::Reconcile
            | Self::GitHub
            | Self::Retention => CadenceKind::Long,
            Self::Mail | Self::Wake => CadenceKind::Mail,
            Self::Heartbeat => CadenceKind::Heartbeat,
        }
    }

    /// The duty's word in a reply or a diagnostic.
    pub fn word(self) -> &'static str {
        match self {
            Duty::Mail => "mail",
            Duty::NativeObservation => "native-observation",
            Duty::Tracker => "tracker",
            Duty::Verification => "verification",
            Duty::Report => "report",
            Duty::Reconcile => "reconcile",
            Duty::Heartbeat => "heartbeat",
            Duty::Wake => "wake",
            Duty::GitHub => "github",
            Duty::Retention => "retention",
        }
    }
}

enum CadenceKind {
    Mail,
    Long,
    Heartbeat,
}

/// Where a cadence counts from once the duty ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// The run's start is recorded (the long pass and heartbeat).
    Start,
    /// The next due time is the run's end plus the cadence (the mail turn).
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cadence {
    pub every: Duration,
    pub anchor: Anchor,
}

/// One cadence per duty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cadences {
    pub mail: Cadence,
    pub long: Cadence,
    pub heartbeat: Cadence,
}

impl Cadences {
    /// The cadences the watch settings name: the mail interval
    /// end to start; every long-pass duty on an `interval` grid; the
    /// heartbeat every `max_loops × interval` from the last heartbeat.
    pub fn of_settings(mail: Duration, interval: Duration, max_loops: u32) -> Cadences {
        Cadences {
            mail: Cadence {
                every: mail,
                anchor: Anchor::End,
            },
            long: Cadence {
                every: interval,
                anchor: Anchor::Start,
            },
            heartbeat: Cadence {
                every: interval.saturating_mul(max_loops),
                anchor: Anchor::Start,
            },
        }
    }

    /// The watch's defaults: `ORCH_WATCH_MAIL_INTERVAL=20`,
    /// `--interval 240`, `--max-loops 25`.
    pub fn defaults() -> Cadences {
        Cadences::of_settings(Duration::from_secs(20), Duration::from_secs(240), 25)
    }

    pub fn of(&self, duty: Duty) -> Cadence {
        match duty.cadence_kind() {
            CadenceKind::Mail => self.mail,
            CadenceKind::Long => self.long,
            CadenceKind::Heartbeat => self.heartbeat,
        }
    }

    pub(crate) fn recorded_due(
        &self,
        state: &Path,
        passes: &BTreeMap<Duty, u64>,
    ) -> BTreeMap<Duty, u64> {
        let phase = Phase::of(state, self.long.every);
        passes
            .keys()
            .map(|&duty| {
                let at = passes
                    .iter()
                    .filter(|(member, _)| member.slot() == duty.slot())
                    .map(|(_, &at)| at)
                    .max()
                    .expect("the stamped duty belongs to its slot");
                let delay = match &phase {
                    Some(phase) if duty.is_long() => phase.delay_after(Duration::from_secs(at)),
                    _ => self.of(duty).every,
                };
                (duty, at.saturating_add(delay.as_secs()))
            })
            .collect()
    }
}

/// Long passes are dispersed by the watch's canonical fleet state path.
/// Use whole-second offsets so pass stamps can recover the same slots.
pub(crate) struct Phase {
    offset: Duration,
    every: Duration,
}

impl Phase {
    pub(crate) fn of(state: &Path, every: Duration) -> Option<Self> {
        if every.is_zero() {
            return None;
        }
        // FNV-1a keeps the phase stable across processes and runtime upgrades.
        let hash = state
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(0xcbf29ce484222325_u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
        let offset = Duration::from_secs(hash % every.as_secs().max(1));
        Some(Self { offset, every })
    }

    pub(crate) fn delay_after(&self, wall: Duration) -> Duration {
        match wall.checked_sub(self.offset) {
            Some(elapsed) => until_next_slot(elapsed, self.every),
            None => self.offset - wall,
        }
    }
}

fn until_next_slot(elapsed: Duration, every: Duration) -> Duration {
    let remainder = elapsed.as_nanos() % every.as_nanos();
    every
        - Duration::new(
            (remainder / 1_000_000_000) as u64,
            (remainder % 1_000_000_000) as u32,
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    duty: Duty,
    cadence: Cadence,
    due: Instant,
    recheck: Option<Instant>,
}

/// The due time of a set of duties: the duties one thread of the runner
/// owns (mail on its own thread, the rest on one).
#[derive(Debug, Clone)]
pub struct Schedule {
    entries: Vec<Entry>,
}

impl Schedule {
    /// Every duty of `duties` is due at `start`, in [`Duty::ALL`] order.
    pub fn new(cadences: &Cadences, start: Instant, duties: &[Duty]) -> Schedule {
        Schedule {
            entries: Duty::ALL
                .iter()
                .filter(|d| duties.contains(d))
                .map(|duty| Entry {
                    duty: *duty,
                    cadence: cadences.of(*duty),
                    due: start,
                    recheck: None,
                })
                .collect(),
        }
    }

    pub fn duties(&self) -> Vec<Duty> {
        self.entries.iter().map(|e| e.duty).collect()
    }

    fn entry(&self, duty: Duty) -> &Entry {
        self.entries
            .iter()
            .find(|e| e.duty == duty)
            .expect("the schedule carries the duty")
    }

    fn entry_mut(&mut self, duty: Duty) -> &mut Entry {
        self.entries
            .iter_mut()
            .find(|e| e.duty == duty)
            .expect("the schedule carries the duty")
    }

    pub fn due(&self, duty: Duty) -> Instant {
        self.due_for(self.entry(duty))
    }

    fn due_for(&self, entry: &Entry) -> Instant {
        let slot = entry.duty.slot();
        let regular = self
            .entries
            .iter()
            .find(|e| e.duty == slot)
            .unwrap_or(entry)
            .due;
        self.entries
            .iter()
            .filter(|other| other.duty.slot() == slot)
            .filter_map(|other| other.recheck)
            .fold(regular, Instant::min)
    }

    fn slot_mut(&mut self, duty: Duty) -> &mut Entry {
        let slot = duty.slot();
        let owner = if self.entries.iter().any(|entry| entry.duty == slot) {
            slot
        } else {
            duty
        };
        self.entry_mut(owner)
    }

    /// Where `duty` counts its next run from once it ran: its anchor.
    pub fn anchor(&self, duty: Duty) -> Anchor {
        self.entry(duty).cadence.anchor
    }

    /// Set `duty`'s due time outright: the runner's first due time from a
    /// persisted row (the heartbeat from the last heartbeat, the mail turn
    /// from the last turn's end).
    pub fn set_due(&mut self, duty: Duty, at: Instant) {
        self.entry_mut(duty).due = at;
    }

    /// The duty due soonest and when; a tie goes to the earlier of
    /// [`Duty::ALL`]. `None` on an empty schedule.
    pub fn next_due(&self) -> Option<(Duty, Instant)> {
        self.entries
            .iter()
            .map(|e| (e.duty, self.due_for(e)))
            .min_by_key(|(_, at)| *at)
    }

    /// The duties due at `now`, in [`Duty::ALL`] order.
    pub fn due_at(&self, now: Instant) -> Vec<Duty> {
        self.entries
            .iter()
            .filter(|e| self.due_for(e) <= now)
            .map(|e| e.duty)
            .collect()
    }

    /// Consume regular slots elapsed at this run. Every member of a shared
    /// slot is in the captured batch, so the last member advances it past
    /// the latest start. Each member keeps its own request until it runs.
    pub fn advance(&mut self, duty: Duty, ran_at: Instant) {
        self.entry_mut(duty).recheck = None;
        let entry = self.slot_mut(duty);
        let every = entry.cadence.every;
        if entry.duty.is_long() && !every.is_zero() {
            if let Some(elapsed) = ran_at.checked_duration_since(entry.due) {
                entry.due = ran_at + until_next_slot(elapsed, every);
            }
        } else {
            entry.due = ran_at + every;
        }
    }

    /// The duty asks for its next run at `at` (`Produced::next_due`): its
    /// due time moves earlier to `at`, never later.
    pub fn wake(&mut self, duty: Duty, at: Instant) {
        let entry = self.entry_mut(duty);
        entry.recheck = Some(entry.recheck.map_or(at, |earlier| at.min(earlier)));
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows start the schedule at a real instant and move it by hand"
)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn the_default_cadences_hold_the_watch_settings() {
        let c = Cadences::defaults();
        let rows = [
            (Duty::Mail, 20, Anchor::End),
            (Duty::NativeObservation, 240, Anchor::Start),
            (Duty::Tracker, 240, Anchor::Start),
            (Duty::Verification, 240, Anchor::Start),
            (Duty::Report, 240, Anchor::Start),
            (Duty::Reconcile, 240, Anchor::Start),
            (Duty::Heartbeat, 6000, Anchor::Start),
            (Duty::Wake, 20, Anchor::End),
            (Duty::GitHub, 240, Anchor::Start),
            (Duty::Retention, 240, Anchor::Start),
        ];
        for (duty, every, anchor) in rows {
            assert_eq!(
                c.of(duty),
                Cadence {
                    every: secs(every),
                    anchor
                },
                "{duty:?}"
            );
        }
    }

    /// A schedule carries only the duties its thread owns, in `ALL` order,
    /// and a tie between equal due times breaks in that order.
    #[test]
    fn a_schedule_carries_its_own_duties_in_order_and_ties_break_in_it() {
        let start = Instant::now();
        let s = Schedule::new(
            &Cadences::defaults(),
            start,
            &[Duty::Heartbeat, Duty::Tracker, Duty::Mail],
        );
        assert_eq!(s.duties(), vec![Duty::Mail, Duty::Tracker, Duty::Heartbeat]);
        assert_eq!(s.next_due(), Some((Duty::Mail, start)));
        assert_eq!(
            s.due_at(start),
            vec![Duty::Mail, Duty::Tracker, Duty::Heartbeat]
        );
        assert!(s.due_at(start - secs(1)).is_empty());
        let empty = Schedule::new(&Cadences::defaults(), start, &[]);
        assert_eq!(empty.next_due(), None);
    }

    /// The word a duty's baseline row and `watch status` carry is
    /// [`Duty::word`] for every duty: a serialized name the case rule
    /// renders apart from its word (`git-hub`) reads a pass stamp under
    /// one key and reports it under another.
    #[test]
    fn every_duty_serializes_as_its_word() {
        for duty in Duty::ALL {
            assert_eq!(
                serde_json::to_value(duty).unwrap(),
                serde_json::Value::String(duty.word().to_owned()),
                "{duty:?}"
            );
            assert_eq!(
                serde_json::from_value::<Duty>(serde_json::Value::String(duty.word().to_owned()))
                    .unwrap(),
                duty
            );
        }
    }
}
