//! The handle's window methods: the `opening` record, the window open with
//! its receipt and launch line, the poll of a pane, and the recovery of an
//! effect interrupted at `opening`. Every acquisition on the way is written
//! before the action or wait that follows it, and every discharge comes from
//! this handle's own read.

use std::convert::Infallible;
use std::ops::ControlFlow;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::harness::Harness;
use crate::host;
use crate::launch::LaunchCommand;
use crate::observe::{self, ProcessReading, State, WallKind};
use crate::process::{self, Identity};
use crate::reading::Reading;
use serde_json::{Value, json};

use super::host::{Foreground, Observed, Recorded, Runner, SessionFloor, unanswering};
use super::obligations::{Discharge, Obligations, PaneEnd, PaneRef, ReceiptEnd};
use super::{Close, Operation, POLL, Pane, Server, Target, receipt};
use crate::error::{Error, Result};
use crate::intent::{
    HerdrAttempt, HerdrOpened, HerdrOpening, Obligation, OpenedPane, Opening, OpeningMeta, Phase,
    Role, TerminalHost, TmuxOpening,
};
use crate::session::{self, BriefProgress};
use crate::stop::Kind;

/// Why a window did not open with its line typed. `Refused` is a host refusal before the
/// launcher was asked, nothing of the effect's standing; `Unanswered` is a
/// `new-window` the host did not answer for after it was asked, a window
/// possibly opened that the record names as such. `BeforeLine` names a
/// failed callback, and `LineUnsent` names a refused open or send that left
/// a recorded pane. Both close that pane by exact id and read the receipt,
/// so the caller judges what stands.
pub enum OpenRefusal<CallbackError = Infallible> {
    Refused(crate::Error),
    Unanswered { refusal: crate::Error },
    BeforeLine { refusal: CallbackError },
    LineUnsent { refusal: crate::Error },
}

/// What a poll of a pane settled on.
pub enum Polled {
    /// The harness holds the pane under the recorded identity and passes
    /// the caller's screen check, if one was supplied.
    Ready { identity: Recorded<Identity> },
    /// The pane is gone: the exec'd harness exited.
    Gone,
    /// The bound passed. Carry the recorded identity and screen tail with
    /// the last reading.
    Pending {
        identity: Option<Recorded<Identity>>,
        reading: ProcessReading,
        state: State,
        screen_tail: Vec<String>,
    },
    /// The bound passed with the pane unreadable: the host did not answer
    /// for it, so nothing about it is settled.
    Unobservable { cause: &'static str },
}

struct ScreenCheck<'a> {
    accept: &'a dyn Fn(&State) -> bool,
    stop_at_migration: bool,
    retain: bool,
}

impl<'a> ScreenCheck<'a> {
    fn accepting(accept: &'a dyn Fn(&State) -> bool) -> Self {
        Self {
            accept,
            stop_at_migration: false,
            retain: false,
        }
    }
}

/// How the wait for the delivered turn ended. An unconfirmed turn carries
/// the verify bound, the last screen reading, and the refusal where seen.
pub enum TurnConfirm {
    Recorded,
    TurnFailed {
        kind: Option<Kind>,
        reason: &'static str,
    },
    PaneGone,
    PaneUnobservable {
        cause: String,
    },
    Pending {
        observation: Value,
    },
    Unconfirmed {
        observation: Value,
    },
}

/// How long a refused submit stands before Enter is pressed again, and how
/// many times it is: Copilot refuses a submit while it loads a managed
/// account's policy, which a live start saw end within the minute.
const RESUBMIT_GAP: Duration = Duration::from_secs(2);
const RESUBMITS: u32 = 5;

fn retry_brief_submit(
    terminal: &Runner,
    identity: Option<&Identity>,
    presses: &mut u32,
    submit_error: &mut Option<Value>,
) {
    // Charge the attempt if the host cannot confirm its send.
    *presses += 1;
    if let Err(e) = terminal.press_key(identity, host::ControllerKey::Enter) {
        *submit_error = Some(json!(crate::protocol::Refusal::from(&e)));
    }
}

fn note_open_migration(observation: &mut Value) {
    observation["dialog"] = json!(observe::Dialog::AutoModeMigration);
    if observation.get("cause").is_none() {
        observation["cause"] = json!(observe::AUTO_MODE_MIGRATION_OPEN);
    }
}

struct BriefDeadline {
    delivery: Instant,
    answer: Option<Instant>,
}

enum BriefWait<'a> {
    Poll {
        answer: Option<Duration>,
        runner: Option<&'a Identity>,
    },
    Observe {
        answer: Duration,
        previous: Option<&'a Value>,
        runner: Option<(&'a Identity, &'a Target)>,
    },
}

impl BriefDeadline {
    fn reached(&mut self, now: Instant, answer_wait: Option<Duration>) -> bool {
        match answer_wait {
            Some(wait) => now >= *self.answer.get_or_insert_with(|| now + wait),
            None => now >= self.delivery,
        }
    }
}

/// What a reconcile at `opening` settled on, the same reading
/// for a launch and a succession.
pub(crate) enum ControllerRecovered {
    /// The pane the receipt names and the identity recovered for its session.
    /// `registered` keeps the receipt's evidence for the record.
    Adopted {
        pane: Pane,
        identity: Identity,
        registered: Value,
    },
    /// The guarded Herdr opening resolved to the exact terminal and its
    /// original program. The phase now owns the terminal by that proof.
    Herdr { opened: Box<OpenedPane> },
    /// Nothing settled: the intent stays open with `note` and, where one
    /// names the reading, `cause`; the next reconcile reads again.
    Pending {
        note: &'static str,
        cause: Option<String>,
    },
    /// The effect failed before any harness held a pane this record names:
    /// `note` says how, every obligation the phase recorded discharged.
    Failed {
        note: &'static str,
        cause: Option<&'static str>,
    },
}

/// The observation a reconcile at `opening` records for `op` when it does
/// not adopt: the note and, where the reading has one, its cause.
pub enum Recovered {
    /// The pane the receipt names and the identity recovered for its session.
    /// `registered` keeps the receipt's evidence for the record.
    Adopted {
        pane: Pane,
        identity: Identity,
        registered: Value,
    },
    /// Nothing settled: the intent stays open with `note` and, where one
    /// names the reading, `cause`; the next reconcile reads again.
    Pending {
        note: &'static str,
        cause: Option<String>,
    },
    /// The effect failed before any harness held a pane this record names:
    /// `note` says how, every obligation the phase recorded discharged.
    Failed {
        note: &'static str,
        cause: Option<&'static str>,
    },
}

/// The observation a reconcile at `opening` records for `op` when it does
/// not adopt: the note and, where the reading has one, its cause.
pub fn opening_observation(op: &str, note: &str, cause: Option<&str>) -> Value {
    let mut observation = json!({"reconcile": op, "phase": "opening", "note": note});
    if let Some(cause) = cause {
        observation["cause"] = json!(cause);
    }
    observation
}

/// Close the window of `shell`, the idle shell its session held alone before
/// `runner`'s window opened beside it ([`Opening::idle_shell`]), once the
/// runner is published and its pane kept past its harness: the session then
/// holds the runner's window alone, and no program held its last window
/// while the launch could still be abandoned. A shell that no longer stands
/// alone in its window as an idle shell is the person's again and stands.
/// The cause is returned where the shell stands or its close went unread;
/// none where it closed or was already gone.
pub fn close_idle_shell(runner: &Pane, shell: &str) -> Option<String> {
    match host::lone_idle_shell_pane(&runner.server, shell) {
        Reading::Live(Some(shell)) => match host::kill_pane(&shell) {
            Close::Closed | Close::AlreadyGone => None,
            Close::Unreadable { cause } => Some(cause),
        },
        Reading::Live(None) => Some("shell-in-use".to_owned()),
        Reading::Gone => None,
        Reading::Unreadable { cause } => Some(cause.to_owned()),
    }
}

/// Whether the recorded pane may still be about to register at `now`: the
/// launch bound, from the moment recorded before the window opened. Past
/// it, a pane with no receipt never ran its line.
fn within_bound(opening: &Opening, now: SystemTime, verify: std::time::Duration) -> bool {
    let now_ms = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    now_ms < opening.since_ms.saturating_add(verify.as_millis() as u64)
}

/// A recovery that failed `note` once every obligation is discharged; one
/// that stands is held open with its cause instead.
fn recovered_failed(
    note: &'static str,
    cause: Option<&'static str>,
    obligations: &Obligations,
) -> ControllerRecovered {
    if !obligations.has_resources() {
        ControllerRecovered::Failed { note, cause }
    } else {
        ControllerRecovered::Pending {
            note,
            cause: Some(
                obligations
                    .cause()
                    .unwrap_or("obligation-standing")
                    .to_owned(),
            ),
        }
    }
}

/// The receipt the server's end leaves unread: read it,
/// and where it names a pid, read that identity. A live pid is an
/// obligation the server's end cannot discharge; a gone one is settled by
/// that read; an unreadable one, or an invalid receipt, stands.
fn read_receipt_on_gone_server(
    path: &Path,
    intent_id: &str,
    obligations: &mut Obligations,
    role: Role,
    harness: Option<Harness>,
    pane: Option<&str>,
) -> Result<Option<&'static str>> {
    Ok(match receipt::read(path, intent_id)? {
        receipt::Reading::Absent => {
            obligations.discharge(Discharge::Receipt(ReceiptEnd::Absent));
            None
        }
        receipt::Reading::Invalid { cause } => {
            obligations.discharge(Discharge::Receipt(ReceiptEnd::Invalid { cause }));
            None
        }
        receipt::Reading::Present(registered) => {
            obligations.discharge(Discharge::Receipt(ReceiptEnd::Read));
            obligations.add(
                Obligation::Pid {
                    pid: registered.pid,
                },
                role,
                harness,
            );
            obligations.discharge(Discharge::Pid {
                pid: registered.pid,
                read: process::identity(registered.pid),
            });
            registered
                .refusal()
                .filter(|_| pane.is_none_or(|id| id == registered.pane))
        }
    })
}

impl Operation<'_> {
    /// What an effect records before it opens its window: the
    /// server the window will open on, with its process identity so a socket
    /// that stops answering can later be told from a server that is gone,
    /// and the floor its native session is read above, the
    /// pane not yet known. The server just answered, so its process is read
    /// live; one that reads gone or unreadable refuses the open with that
    /// cause rather than recording a server identity it does not have. The
    /// moment is the run's clock's wall time, read here.
    pub fn opening(
        &self,
        server: &Server,
        floor: &SessionFloor,
        brief: Option<&Path>,
        home: Option<&Path>,
        home_implicit: bool,
    ) -> std::result::Result<Opening, crate::Error> {
        let server_process_start = self.server_process_start(server)?;
        Ok(self.launch_opening(
            TerminalHost::Tmux(TmuxOpening {
                server: server.pid as u64,
                server_start: server.start,
                server_process_start: Some(server_process_start),
                socket: server.socket.display().to_string(),
                pane: None,
                adopted: false,
                idle_shell: None,
                asked: false,
            }),
            floor,
            brief,
            home,
            home_implicit,
        ))
    }

    pub(crate) fn herdr_opening(
        &self,
        core: host::HerdrCore,
        floor: &SessionFloor,
        brief: Option<&Path>,
        home: Option<&Path>,
        home_implicit: bool,
    ) -> Opening {
        self.launch_opening(
            TerminalHost::Herdr {
                herdr: HerdrOpening { core, asked: None },
            },
            floor,
            brief,
            home,
            home_implicit,
        )
    }

    fn launch_opening(
        &self,
        host: TerminalHost<TmuxOpening, HerdrOpening>,
        floor: &SessionFloor,
        brief: Option<&Path>,
        home: Option<&Path>,
        home_implicit: bool,
    ) -> Opening {
        let (session_id, baseline) = match floor {
            SessionFloor::Fixed(id) => (Some(id.clone()), Vec::new()),
            SessionFloor::Baseline(ids) => (None, ids.clone()),
        };
        Opening {
            host,
            meta: OpeningMeta {
                since_ms: self
                    .clock
                    .wall()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
                session_rows_at_launch: None,
                brief: brief.map(|b| b.display().to_string()),
                session_id,
                baseline,
                home: home.map(|h| h.display().to_string()),
                home_implicit,
                hosted_mail_root: None,
                pi_session_dir: None,
            },
        }
    }

    /// Hold `text` as this intent's brief, `intents/<intent id>.brief`
    /// beside its receipt, for the delivery after the window opens and for a
    /// reconcile that delivers it later; a repeat of the intent writes the
    /// same file again.
    pub fn hold_brief(&self, text: &str) -> std::result::Result<std::path::PathBuf, crate::Error> {
        let dir = self.run.state_dir.join("intents");
        crate::record::real_folder(&dir)?;
        let path = dir.join(format!("{}.brief", self.intent_id));
        crate::record::replace_bytes(&path, format!("{text}\n").as_bytes())?;
        Ok(path)
    }

    fn receipt_path(&self) -> std::path::PathBuf {
        self.run.receipt_path(&self.intent_id)
    }

    /// The end a read of the pane's receipt settles: read
    /// discharges it, absent discharges it, an invalid or unreadable file
    /// leaves it standing.
    pub(super) fn read_receipt_end(&self) -> Result<ReceiptEnd> {
        Ok(match receipt::read(&self.receipt_path(), &self.intent_id) {
            Ok(receipt::Reading::Present(_)) => ReceiptEnd::Read,
            Ok(receipt::Reading::Absent) => ReceiptEnd::Absent,
            Ok(receipt::Reading::Invalid { cause }) => ReceiptEnd::Invalid { cause },
            Err(_) => ReceiptEnd::Invalid {
                cause: "receipt-unreadable",
            },
        })
    }

    /// Open the effect's window and type its launch line, every acquisition
    /// recorded before the action that creates it: the receipt's directory made only after the handle's
    /// owner-conditional write, which proves the intent still this
    /// writer's and its set the record's and stops on a yield before any
    /// file effect; the receipt armed, its launch file written and the window
    /// possibly opened before
    /// `new-window` runs; the pane id the creating call printed, with the
    /// server's pid and start, before anything is typed into it; then the
    /// line, which registers the pane by its receipt and `exec`s the harness.
    /// The `window-opened` phase written after the line is typed carries the
    /// receipt as standing until it is read. A window
    /// whose line could not be typed, or whose `new-window` failed after
    /// printing its pane, has its one pane closed again by exact
    /// id and that close discharged by its own answer.
    pub(crate) fn open_controller_window(
        &mut self,
        server: &Server,
        session: &str,
        name: &str,
        command: &LaunchCommand,
        opening: &Opening,
    ) -> Result<std::result::Result<Pane, OpenRefusal>> {
        self.open_window_with(server, session, name, command, opening, |_, _| Ok(()))
    }

    /// Open a window as in [`Self::open_window`], running `before_line` after
    /// the pane is recorded and before typing the line that registers the
    /// receipt and starts the harness. A callback refusal uses the unsent
    /// line's cleanup. Recovery of a registered harness therefore follows
    /// a completed callback.
    pub fn open_window_with<E>(
        &mut self,
        server: &Server,
        session: &str,
        name: &str,
        command: &LaunchCommand,
        opening: &Opening,
        before_line: impl FnOnce(&Self, &Pane) -> std::result::Result<(), E>,
    ) -> Result<std::result::Result<Pane, OpenRefusal<E>>> {
        let Some(tmux) = opening.tmux() else {
            return Ok(Err(OpenRefusal::Refused(crate::Error::refused(
                "opening-host-mismatch",
                &[],
            ))));
        };
        let receipt_path = self.receipt_path();
        self.write()?;
        let line = match receipt::arm(&receipt_path)
            .and_then(|()| receipt::launch_line(&receipt_path, &self.intent_id, command))
        {
            Ok(line) => line,
            Err(e) => return Ok(Err(OpenRefusal::Refused(e))),
        };
        let asked = crate::intent::TmuxOpening {
            asked: true,
            ..tmux.clone()
        };
        let role = self.principal_role();
        self.obligations
            .add(Obligation::Receipt, role, self.harness);
        let at = (tmux.server, tmux.server_start);
        let acquired = self.acquire_window(
            server,
            session,
            name,
            &command.cwd,
            at,
            |operation, pane| {
                operation.record_phase(Phase::Opening {
                    opening: Opening {
                        host: crate::intent::TerminalHost::Tmux(crate::intent::TmuxOpening {
                            pane: pane.map(str::to_owned),
                            ..asked.clone()
                        }),
                        ..opening.clone()
                    },
                })
            },
        )?;
        let (pane, failed) = match acquired {
            Ok(acquired) => acquired,
            Err(refusal) => return Ok(Err(OpenRefusal::Unanswered { refusal })),
        };
        let refusal = match failed {
            Some(refusal) => OpenRefusal::LineUnsent { refusal },
            None => match before_line(self, &pane) {
                Err(refusal) => OpenRefusal::BeforeLine { refusal },
                Ok(()) => match host::send_line(&pane, &line) {
                    Ok(()) => return Ok(Ok(pane)),
                    Err(refusal) => OpenRefusal::LineUnsent { refusal },
                },
            },
        };
        // The pane, standing since it was recorded, is closed by its token;
        // then the receipt is read, not assumed absent: an unsuccessful send
        // reply does not prove the line never ran, since the host may have
        // delivered the paste and Enter before it returned the error, so the
        // line could have written the receipt and exec'd the harness. A
        // receipt that stands discharges itself and leaves its registered
        // pid an obligation the close did not settle.
        if let Ok(token) = self.standing_pane(pane.clone()) {
            let _ = self.close_pane(token)?;
        }
        self.read_receipt()?;
        Ok(Err(refusal))
    }

    /// Open a managed terminal under the journal's exclusive reservation.
    /// A lost response leaves the same attempt for recovery.
    pub(crate) fn open_herdr(
        &mut self,
        opening: &Opening,
        command: &LaunchCommand,
        repo: Option<&str>,
    ) -> Result<std::result::Result<OpenedPane, OpenRefusal>> {
        let TerminalHost::Herdr { herdr } = &opening.host else {
            return Ok(Err(OpenRefusal::Refused(crate::Error::refused(
                "opening-host-mismatch",
                &[],
            ))));
        };
        if herdr.asked.is_some()
            || !matches!(&self.controller_phase(), Some(Phase::Opening { opening: saved }) if saved == opening)
        {
            return Ok(Err(OpenRefusal::Refused(crate::Error::refused(
                "hc-opening-reserved",
                &[],
            ))));
        }

        let token = crate::journal::Env::system()?.round_id();
        let receipt = receipt::HerdrReceipt::for_operation(&self.receipt_path(), &token)?;
        let start = command.prepare_herdr(herdr.core.id())?;
        let argv = receipt.argv()?;
        let core = &herdr.core;
        let mut asked = HerdrAttempt {
            token,
            acknowledged: None,
        };
        let mut reserved = false;
        let mut reservation_failed = false;
        let persist = |op: &mut Self, asked: HerdrAttempt| {
            op.record_phase(Phase::Opening {
                opening: Opening {
                    host: TerminalHost::Herdr {
                        herdr: HerdrOpening {
                            core: core.clone(),
                            asked: Some(asked),
                        },
                    },
                    ..opening.clone()
                },
            })
        };
        let result = core.run_controller_guarded(&command.cwd, &argv, &asked.token, repo, || {
            self.write()?;
            receipt.arm()?;
            receipt.publish_launch(&start)?;
            let role = self.principal_role();
            self.obligations
                .add(Obligation::Receipt, role, self.harness);
            self.obligations.add(
                Obligation::HerdrOpen {
                    core: core.clone(),
                    attempt: asked.token.clone(),
                },
                role,
                self.harness,
            );
            let saved = persist(self, asked.clone());
            reservation_failed = saved.is_err();
            saved?;
            reserved = true;
            Ok(())
        });
        let terminal = match result {
            Ok(terminal) => terminal,
            Err(error) if reservation_failed => return Err(error),
            Err(refusal) if reserved && refusal.key() == "hc-launch-refused" => {
                self.discharge_herdr_opening(core, &asked, refusal.key(), ReceiptEnd::Absent);
                return Ok(Err(OpenRefusal::Refused(refusal)));
            }
            Err(refusal) if reserved => return Ok(Err(OpenRefusal::Unanswered { refusal })),
            Err(refusal) => return Ok(Err(OpenRefusal::Refused(refusal))),
        };
        asked.acknowledged = Some(terminal.address);
        persist(self, asked.clone())?;
        let deadline = self.verify_deadline()?;
        let exact = loop {
            match self.read_herdr_opening(core, &receipt, &asked) {
                Ok(Some(receipt::HerdrOpened::Live { terminal, original })) => {
                    break HerdrOpened {
                        terminal,
                        original,
                        attempt: asked.token.clone(),
                    };
                }
                Ok(Some(receipt::HerdrOpened::Ended { cause })) => {
                    self.discharge_herdr_opening(core, &asked, cause, ReceiptEnd::Read);
                    return Ok(Err(OpenRefusal::Refused(crate::Error::refused(cause, &[]))));
                }
                Ok(None) if self.now() < deadline => self.clock.sleep(POLL),
                Ok(None) => {
                    return Ok(Err(OpenRefusal::Unanswered {
                        refusal: crate::Error::refused("receipt-missing", &[]),
                    }));
                }
                Err(refusal) if refusal.key() == crate::confine::HERDR_SOCKET_DIRECTORY_UNSAFE => {
                    self.discharge_herdr_opening(core, &asked, refusal.key(), ReceiptEnd::Read);
                    return Ok(Err(OpenRefusal::Refused(refusal)));
                }
                Err(refusal) => return Ok(Err(OpenRefusal::Unanswered { refusal })),
            }
        };
        Ok(Ok(self.record_herdr_opening(opening, core, &asked, exact)?))
    }

    fn discharge_herdr_opening(
        &mut self,
        core: &host::HerdrCore,
        asked: &HerdrAttempt,
        cause: &'static str,
        receipt: ReceiptEnd,
    ) {
        self.obligations.discharge(Discharge::HerdrOpenRefused {
            core: core.clone(),
            attempt: asked.token.clone(),
            cause,
        });
        self.obligations.discharge(Discharge::Receipt(receipt));
    }

    fn read_herdr_opening(
        &self,
        core: &host::HerdrCore,
        receipt: &receipt::HerdrReceipt,
        asked: &HerdrAttempt,
    ) -> Result<Option<receipt::HerdrOpened>> {
        let key = Obligation::HerdrOpen {
            core: core.clone(),
            attempt: asked.token.clone(),
        };
        if !self.obligations.stands(&key) {
            return Err(crate::Error::refused("hc-opening-unowned", &[]));
        }
        let acknowledged = asked
            .acknowledged
            .as_ref()
            .map(|address| host::HerdrTerminal {
                core: core.clone(),
                address: address.clone(),
            });
        receipt.read_opened(core, acknowledged.as_ref())
    }

    fn record_herdr_opening(
        &mut self,
        opening: &Opening,
        core: &host::HerdrCore,
        asked: &HerdrAttempt,
        exact: HerdrOpened,
    ) -> Result<OpenedPane> {
        let role = self.principal_role();
        self.obligations.replace(
            &Obligation::HerdrOpen {
                core: core.clone(),
                attempt: asked.token.clone(),
            },
            "terminal-receipted",
            Obligation::HerdrProgram {
                opened: exact.clone(),
            },
            role,
            self.harness,
        );
        self.obligations
            .discharge(Discharge::Receipt(ReceiptEnd::Read));
        let opened = opening.opened(TerminalHost::Herdr { herdr: exact }, None);
        self.record_phase(Phase::WindowOpened {
            opened: opened.clone(),
        })?;
        Ok(opened)
    }

    fn recover_herdr_opening(
        &mut self,
        opening: &Opening,
        herdr: &HerdrOpening,
    ) -> Result<ControllerRecovered> {
        let Some(asked) = &herdr.asked else {
            return Ok(recovered_failed("nothing-opened", None, &self.obligations));
        };
        let receipt = receipt::HerdrReceipt::for_operation(&self.receipt_path(), &asked.token)?;
        Ok(
            match self.read_herdr_opening(&herdr.core, &receipt, asked) {
                Ok(Some(receipt::HerdrOpened::Live { terminal, original })) => {
                    ControllerRecovered::Herdr {
                        opened: Box::new(self.record_herdr_opening(
                            opening,
                            &herdr.core,
                            asked,
                            HerdrOpened {
                                terminal,
                                original,
                                attempt: asked.token.clone(),
                            },
                        )?),
                    }
                }
                Ok(Some(receipt::HerdrOpened::Ended { cause })) => {
                    self.discharge_herdr_opening(&herdr.core, asked, cause, ReceiptEnd::Read);
                    recovered_failed("launch-ended", Some(cause), &self.obligations)
                }
                Ok(None) => ControllerRecovered::Pending {
                    note: "receipt-pending",
                    cause: Some("receipt-missing".to_owned()),
                },
                Err(error) if error.key() == crate::confine::HERDR_SOCKET_DIRECTORY_UNSAFE => {
                    self.discharge_herdr_opening(&herdr.core, asked, error.key(), ReceiptEnd::Read);
                    recovered_failed("launch-refused", Some(error.key()), &self.obligations)
                }
                Err(error) => ControllerRecovered::Pending {
                    note: "receipt-unread",
                    cause: Some(error.key().to_owned()),
                },
            },
        )
    }

    /// The window acquisition both openers share, under the principal role:
    /// a window possibly opened on the server keyed `at` (its pid and tmux
    /// start) is recorded and made durable by `persist` before `new-window`
    /// runs, then replaced by the pane the creating call printed and made
    /// durable again with that pane, before anything else touches it.
    /// `persist` is the opener's own write: the phase of the typed route,
    /// the set alone of the dormant one. A `new-window` that printed its pane
    /// and failed comes back with the pane and the failure, the pane standing
    /// for the caller to close; one that printed none comes back as the
    /// error, the window obligation standing.
    fn acquire_window(
        &mut self,
        server: &Server,
        session: &str,
        name: &str,
        cwd: &Path,
        at: (u64, u64),
        mut persist: impl FnMut(&mut Self, Option<&str>) -> Result<()>,
    ) -> Result<std::result::Result<(Pane, Option<crate::Error>), crate::Error>> {
        let (server_pid, server_start) = at;
        let role = self.principal_role();
        let window = Obligation::Window {
            server: server_pid,
            server_start,
        };
        self.obligations.add(window.clone(), role, self.harness);
        persist(self, None)?;
        // A failure that printed its pane opened a window: it is recorded as
        // any opened pane is, for the caller to close.
        let open_window = if matches!(
            self.obligations.record().mixed_reach(),
            Some(crate::intent::MixedReach::HerdrToTmux { .. })
        ) {
            host::new_window_exact
        } else {
            host::new_window
        };
        let (pane, failed) = match open_window(server, session, name, cwd) {
            Ok(pane) => (pane, None),
            Err(host::WindowFailed {
                error,
                opened: Some(pane),
            }) => (*pane, Some(error)),
            Err(host::WindowFailed {
                error,
                opened: None,
            }) => return Ok(Err(error)),
        };
        self.obligations.replace(
            &window,
            "pane-recorded",
            Obligation::Pane {
                pane: pane.id.clone(),
                server: server_pid,
                server_start: Some(server_start),
            },
            role,
            self.harness,
        );
        persist(self, Some(&pane.id))?;
        Ok(Ok((pane, failed)))
    }

    /// Open a window in `session` on `server`, named `name` in `cwd`, with
    /// nothing typed into it: it holds the session's default command, its
    /// pane standing in the set under the principal role, no receipt armed
    /// and the phase left as it stands. A caller that keeps such a window
    /// running publishes it with [`Operation::publish_pane`]. A `new-window`
    /// that printed its pane and failed has that pane closed again by its
    /// token; the error comes back either way, and the set says what
    /// stands.
    pub fn open_dormant(
        &mut self,
        server: &Server,
        session: &str,
        name: &str,
        cwd: &Path,
    ) -> Result<std::result::Result<Pane, crate::Error>> {
        let at = (u64::from(server.pid), server.start);
        let acquired = self.acquire_window(server, session, name, cwd, at, |operation, _| {
            operation.write()
        })?;
        let (pane, failed) = match acquired {
            Ok(acquired) => acquired,
            Err(error) => return Ok(Err(error)),
        };
        let Some(error) = failed else {
            return Ok(Ok(pane));
        };
        if let Ok(token) = self.standing_pane(pane) {
            let _ = self.close_pane(token)?;
        }
        Ok(Err(error))
    }

    /// Set the user option `name` of the standing pane's window to `value`,
    /// taken literally: what a reader of the window, such as a tmux hook,
    /// finds there.
    pub fn set_window_option(
        &self,
        pane: &super::obligations::Standing<Pane>,
        name: &str,
        value: &str,
    ) -> std::result::Result<(), crate::Error> {
        self.check_pane_token(pane)?;
        host::set_window_option(pane.key(), name, value)
    }

    /// Read the pane's receipt where it still stands: a
    /// receipt read discharges it, and a pid it registers that the record
    /// does not account for yet is an obligation read through the one
    /// identity reader, gone or standing; an absent receipt is discharged as
    /// never written; an invalid or unreadable one stands. A run that ends
    /// before the judge read an identity reads the receipt here, so no
    /// terminal settles over an unread receipt.
    pub fn read_receipt(&mut self) -> Result<()> {
        self.read_receipt_with(None)
    }

    /// A startup refusal from this operation's own pane. The caller still
    /// settles the receipt and any resources through the ordinary reads.
    pub fn startup_refusal(&self, pane: &str) -> Option<&'static str> {
        match receipt::read(&self.receipt_path(), &self.intent_id) {
            Ok(receipt::Reading::Present(registered)) if registered.pane == pane => {
                registered.refusal()
            }
            _ => None,
        }
    }

    pub(crate) fn read_receipt_with(&mut self, runner: Option<(&Pane, &Identity)>) -> Result<()> {
        if !self.obligations.stands(&Obligation::Receipt) {
            return Ok(());
        }
        match receipt::read(&self.receipt_path(), &self.intent_id) {
            Ok(receipt::Reading::Present(r)) if runner.is_some_and(|(p, _)| p.id != r.pane) => {
                let cause = "pane-mismatch";
                return self.discharge(Discharge::Receipt(ReceiptEnd::Invalid { cause }));
            }
            Ok(receipt::Reading::Present(registered)) => {
                let pid = registered.pid;
                let unaccounted = !self.obligations.names_pid(pid);
                if let Some((pane, runner)) = runner.filter(|_| unaccounted) {
                    // The launch file execs in the pane's root, which can wait for the harness.
                    let cause = match host::pane_fields(&pane.server, &pane.id) {
                        Reading::Live(fields) if fields.pid != pid => None,
                        Reading::Live(_) => {
                            let foreground = observe::foreground(pid, &|_| false, Some(runner));
                            if matches!(foreground, ProcessReading::Harness { .. }) {
                                return self.discharge(Discharge::Receipt(ReceiptEnd::Read));
                            }
                            if let ProcessReading::Unread { cause } = foreground {
                                Some(cause)
                            } else {
                                Some("foreground-changed")
                            }
                        }
                        Reading::Unreadable { cause } => Some(cause),
                        Reading::Gone => Some("pane-gone"),
                    };
                    if let Some(cause) = cause {
                        return self.discharge(Discharge::Receipt(ReceiptEnd::Unproven { cause }));
                    }
                }
                self.obligations
                    .discharge(Discharge::Receipt(ReceiptEnd::Read));
                if unaccounted {
                    let role = self.principal_role();
                    self.obligations
                        .add(Obligation::Pid { pid }, role, self.harness);
                    self.obligations.discharge(Discharge::Pid {
                        pid,
                        read: process::identity(pid),
                    });
                }
            }
            Ok(receipt::Reading::Absent) => {
                self.obligations
                    .discharge(Discharge::Receipt(ReceiptEnd::Absent));
            }
            Ok(receipt::Reading::Invalid { cause }) => {
                self.obligations
                    .discharge(Discharge::Receipt(ReceiptEnd::Invalid { cause }));
            }
            Err(_) => {
                self.obligations
                    .discharge(Discharge::Receipt(ReceiptEnd::Invalid {
                        cause: "receipt-unreadable",
                    }));
            }
        }
        self.write()
    }

    /// Poll the pane until the harness holds it and the screen reads a state
    /// `accept` takes, the pane goes, or the bound passes. With `recorded`,
    /// only that identity is the harness. A read the host does not answer is
    /// retried within the bound and reported as such past it. The pane gone
    /// discharges the recorded pane by that read.
    pub fn await_state(
        &mut self,
        pane: &Pane,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
        accept: &dyn Fn(&State) -> bool,
        retain: bool,
    ) -> Result<Polled> {
        let deadline = self.verify_deadline()?;
        Ok(self
            .await_state_until(
                &Runner::Tmux(pane.clone()),
                harness,
                owns,
                recorded,
                ScreenCheck {
                    retain,
                    ..ScreenCheck::accepting(accept)
                },
                deadline,
            )?
            .continue_value()
            .expect("a plain screen wait does not stop at a migration"))
    }

    pub(crate) fn await_brief_screen(
        &mut self,
        terminal: &Runner,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: &Identity,
        stop_at_migration: bool,
    ) -> Result<ControlFlow<Recorded<Identity>, Polled>> {
        let deadline = self.verify_deadline()?;
        self.await_state_until(
            terminal,
            harness,
            owns,
            Some(recorded),
            ScreenCheck {
                accept: &crate::effects::prepare::idle,
                stop_at_migration,
                retain: false,
            },
            deadline,
        )
    }

    /// Reserve this transfer's only Escape, then re-read the same foreground,
    /// its dialog and its account. An interrupted or unanswered send keeps
    /// the reservation so a reconcile can only observe what followed it.
    pub(crate) fn decline_auto_mode_migration(
        &mut self,
        terminal: &Runner,
        owns: &dyn Fn(&str) -> bool,
        recorded: &Identity,
        account_matches: &dyn Fn(u32) -> bool,
    ) -> Result<Option<Error>> {
        let mut transfer = self
            .transfer()
            .ok_or_else(|| Error::refused("auto-mode-decline-needs-transfer", &[]))?;
        if transfer.auto_mode_decline.is_some() {
            return Ok(None);
        }
        transfer.auto_mode_decline = Some(recorded.clone());
        self.record_transfer(transfer)?;
        match self.read_runner_screen(terminal, Harness::Claude, owns, Some(recorded))? {
            Reading::Live((
                Foreground {
                    harness: Some(identity),
                    ..
                },
                state,
                _,
            )) if state.auto_mode_migration() => {
                let current = identity.identity();
                if !account_matches(current.pid) {
                    return Ok(Some(Error::refused(
                        "auto-mode-decline-account-unproved",
                        &[],
                    )));
                }
                Ok(terminal
                    .press_key(Some(current), host::ControllerKey::Escape)
                    .err())
            }
            Reading::Unreadable { cause } => Ok(Some(Error::refused(cause, &[]))),
            Reading::Live(_) | Reading::Gone => Ok(None),
        }
    }

    fn await_state_until(
        &mut self,
        terminal: &Runner,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
        check: ScreenCheck<'_>,
        deadline: Instant,
    ) -> Result<ControlFlow<Recorded<Identity>, Polled>> {
        loop {
            let polled = match self.read_runner_screen(terminal, harness, owns, recorded)? {
                Reading::Gone => return Ok(ControlFlow::Continue(Polled::Gone)),
                Reading::Live((Foreground { reading, harness }, state, screen)) => {
                    let harness = match harness {
                        Some(identity)
                            if check.stop_at_migration && state.auto_mode_migration() =>
                        {
                            return Ok(ControlFlow::Break(identity));
                        }
                        Some(identity) if (check.accept)(&state) => {
                            return Ok(ControlFlow::Continue(Polled::Ready { identity }));
                        }
                        harness => harness,
                    };
                    Polled::Pending {
                        identity: harness,
                        reading,
                        state,
                        screen_tail: observe::screen_tail(&screen),
                    }
                }
                Reading::Unreadable { cause } if check.retain && cause == host::PANE_DEAD => {
                    return Ok(ControlFlow::Continue(Polled::Unobservable { cause }));
                }
                Reading::Unreadable { cause } => Polled::Unobservable { cause },
            };
            if self.now() >= deadline {
                return Ok(ControlFlow::Continue(polled));
            }
            self.sleep(POLL);
        }
    }

    /// A harness holding the pane is ready unless `holds` rejects its
    /// observed state. With a predicate, retry unreadable screens until the
    /// deadline. Without one, read the screen only at the deadline when no
    /// harness holds the pane, to report what it showed. With `recorded`,
    /// only that identity can hold the pane as the harness.
    pub(crate) fn await_held(
        &mut self,
        terminal: &Runner,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
        holds: Option<&dyn Fn(&State) -> bool>,
        deadline: Instant,
    ) -> Result<Polled> {
        if let Some(holds) = holds {
            return Ok(self
                .await_state_until(
                    terminal,
                    harness,
                    owns,
                    recorded,
                    ScreenCheck::accepting(&|state| !holds(state)),
                    deadline,
                )?
                .continue_value()
                .expect("a held screen wait does not stop at a migration"));
        }
        loop {
            let at_bound = self.now() >= deadline;
            let pid = match self.runner_pid(terminal)? {
                Reading::Live(pid) => pid,
                Reading::Gone => return Ok(Polled::Gone),
                Reading::Unreadable { cause } if at_bound => {
                    return Ok(Polled::Unobservable { cause });
                }
                Reading::Unreadable { .. } => {
                    self.sleep(POLL);
                    continue;
                }
            };
            let Foreground {
                reading,
                harness: held,
            } = self.foreground_of(pid, owns, recorded)?;
            match held {
                Some(identity) => return Ok(Polled::Ready { identity }),
                None if at_bound => {
                    return Ok(match terminal.capture() {
                        Ok(screen) => Polled::Pending {
                            identity: None,
                            state: observe::judge(&screen, harness, &reading, None),
                            reading,
                            screen_tail: observe::screen_tail(&screen),
                        },
                        Err(_) => Polled::Unobservable {
                            cause: "capture-failed",
                        },
                    });
                }
                None => {}
            }
            self.sleep(POLL);
        }
    }

    /// Confirm the brief in the runner's own session after its recorded
    /// cursor. A transfer gets a separate answer bound from the moment the
    /// brief is seen. Terminal evidence can end either wait before its bound.
    /// When Copilot keeps the brief in its composer after submit, press
    /// Enter again each [`RESUBMIT_GAP`], up to [`RESUBMITS`]
    /// times. At the bound, read the screen before returning to the caller.
    pub(crate) fn await_delivered_turn(
        &mut self,
        harness: Harness,
        (terminal, runner): (&Runner, Option<&Identity>),
        file: &Path,
        turns_before: u64,
        brief: &str,
        answer: Option<Duration>,
    ) -> Result<TurnConfirm> {
        self.check_brief(
            harness,
            terminal,
            file,
            turns_before,
            brief,
            BriefWait::Poll { answer, runner },
        )
    }

    /// One read for a reconcile, with at most one retry of a retained draft.
    /// Keep the deadline and retry budget in the outcome across passes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn observe_delivered_turn(
        &mut self,
        harness: Harness,
        terminal: &Runner,
        file: &Path,
        turns_before: u64,
        brief: &str,
        answer: Duration,
        previous: Option<&Value>,
        runner: Option<(&Identity, &Target)>,
    ) -> Result<TurnConfirm> {
        self.check_brief(
            harness,
            terminal,
            file,
            turns_before,
            brief,
            BriefWait::Observe {
                answer,
                previous,
                runner,
            },
        )
    }

    fn check_brief(
        &mut self,
        harness: Harness,
        terminal: &Runner,
        file: &Path,
        turns_before: u64,
        brief: &str,
        wait: BriefWait<'_>,
    ) -> Result<TurnConfirm> {
        let (answer_wait, identity) = match wait {
            BriefWait::Poll { answer, runner } => (answer, runner),
            BriefWait::Observe { answer, runner, .. } => (Some(answer), runner.map(|(id, _)| id)),
        };
        let verify = self.run.settings.verify.get()?;
        let mut deadline = BriefDeadline {
            delivery: self.now() + verify,
            answer: None,
        };
        let expected = session::normalize_user_text(brief);
        let clock = self.clock;
        let wall_ms = || {
            clock
                .wall()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64)
        };
        let mut presses = 0;
        let mut submit_error = None;
        let mut refused = false;
        let mut next_look = self.now() + RESUBMIT_GAP;
        loop {
            // The brief counts only as the lead session's own turn. A start
            // waits for no answer, so the turn it records confirms it however
            // that turn went on.
            let progress = match session::brief_progress(harness, file, turns_before, &expected)? {
                BriefProgress::Missing => BriefProgress::Missing,
                progress if answer_wait.is_some() => progress,
                BriefProgress::Delivered
                | BriefProgress::Answered
                | BriefProgress::Failed(_)
                | BriefProgress::Ended { .. } => BriefProgress::Delivered,
            };
            match &progress {
                BriefProgress::Answered => return Ok(TurnConfirm::Recorded),
                BriefProgress::Delivered if answer_wait.is_none() => {
                    return Ok(TurnConfirm::Recorded);
                }
                BriefProgress::Failed(failure) => {
                    let row = crate::rows::failure_row(harness, failure);
                    let kind = match crate::rows::stop_of(&row) {
                        wall @ Some(Kind::Auth | Kind::Usage) => wall,
                        other => terminal
                            .capture()
                            .ok()
                            .and_then(|screen| observe::pane_wall(&screen, harness))
                            .map(|(kind, _)| Kind::from(kind))
                            .or(other),
                    };
                    return Ok(TurnConfirm::TurnFailed {
                        kind,
                        reason: "first-turn-failed",
                    });
                }
                BriefProgress::Ended { reason } => {
                    return Ok(TurnConfirm::TurnFailed { kind: None, reason });
                }
                BriefProgress::Delivered | BriefProgress::Missing => {}
            }
            let pane_pid = match self.runner_pid(terminal)? {
                Reading::Live(pid) => pid,
                Reading::Gone => return Ok(TurnConfirm::PaneGone),
                Reading::Unreadable { cause } => {
                    return Ok(TurnConfirm::PaneUnobservable {
                        cause: cause.to_owned(),
                    });
                }
            };
            let now = self.now();
            let answering = if progress == BriefProgress::Delivered {
                answer_wait
            } else {
                None
            };
            let observed_limit = match wait {
                BriefWait::Poll { .. } => None,
                BriefWait::Observe {
                    answer, previous, ..
                } => {
                    let answering = answering.is_some();
                    let wall_ms = wall_ms();
                    let budget = if answering { answer } else { verify };
                    let previous =
                        previous.filter(|limit| limit["answering"].as_bool() == Some(answering));
                    let until = previous
                        .and_then(|limit| limit["until_ms"].as_u64())
                        .unwrap_or_else(|| wall_ms.saturating_add(budget.as_millis() as u64));
                    Some((wall_ms, until, previous))
                }
            };
            let mut at_bound = observed_limit.map_or_else(
                || deadline.reached(now, answering),
                |(wall_ms, until, _)| wall_ms >= until,
            );
            let screen = (observed_limit.is_some() || now >= next_look || at_bound)
                .then(|| terminal.capture());
            let migration_open = answer_wait.is_some()
                && harness == Harness::Claude
                && screen.as_ref().is_some_and(|read| {
                    read.as_ref().is_ok_and(|screen| {
                        observe::judge(screen, harness, &ProcessReading::HarnessUp, None)
                            .auto_mode_migration()
                    })
                });
            if answer_wait.is_some()
                && let Some((kind, _)) = screen
                    .as_ref()
                    .and_then(|read| read.as_ref().ok())
                    .and_then(|screen| observe::pane_wall(screen, harness))
                && (kind == WallKind::Auth || progress == BriefProgress::Delivered)
            {
                return Ok(TurnConfirm::TurnFailed {
                    kind: Some(kind.into()),
                    reason: "first-turn-failed",
                });
            }
            let refused_now = harness == Harness::Copilot
                && progress == BriefProgress::Missing
                && screen.as_ref().is_some_and(|read| {
                    read.as_ref()
                        .is_ok_and(|screen| observe::copilot_retains_brief(screen, &expected))
                });
            if let Some((observed_at, until, previous)) = observed_limit {
                at_bound |= wall_ms() >= until;
                let mut pending = json!({"answering": answering.is_some(), "until_ms": until});
                if progress == BriefProgress::Missing {
                    let gap_ms = RESUBMIT_GAP.as_millis() as u64;
                    let mut next_press = previous
                        .and_then(|wait| wait["next_press_ms"].as_u64())
                        .unwrap_or_else(|| observed_at.saturating_add(gap_ms));
                    presses = previous
                        .and_then(|wait| wait["presses"].as_u64())
                        .and_then(|read| u32::try_from(read).ok())
                        .unwrap_or(0);
                    refused = previous.is_some_and(|wait| wait["refused"].as_bool() == Some(true));
                    submit_error = previous.and_then(|wait| wait.get("submit_error")).cloned();
                    let owned_draft = refused_now
                        && matches!(
                            wait,
                            BriefWait::Observe { runner: Some((id, target)), .. }
                                if matches!(
                                    observe::foreground(pane_pid, &|name| target.owns(name), Some(id)),
                                    ProcessReading::Harness { .. },
                                )
                        );
                    refused |= owned_draft;
                    let checked_at = wall_ms();
                    at_bound |= checked_at >= until;
                    if owned_draft && !at_bound && checked_at >= next_press && presses < RESUBMITS {
                        self.write_signal()?;
                        let send_at = wall_ms();
                        at_bound = send_at >= until;
                        if !at_bound {
                            retry_brief_submit(terminal, identity, &mut presses, &mut submit_error);
                            next_press = send_at.saturating_add(gap_ms);
                        }
                    }
                    pending["next_press_ms"] = json!(next_press);
                    pending["presses"] = json!(presses);
                    pending["refused"] = json!(refused);
                    if let Some(error) = &submit_error {
                        pending["submit_error"] = error.clone();
                    }
                }
                if !at_bound {
                    let mut observation = json!({"brief_wait": pending});
                    if migration_open {
                        note_open_migration(&mut observation);
                    }
                    return Ok(TurnConfirm::Pending { observation });
                }
            } else if now >= next_look || at_bound {
                let retry_due = now >= next_look;
                if retry_due {
                    next_look = now + RESUBMIT_GAP;
                }
                refused = refused_now;
                if progress == BriefProgress::Missing
                    && refused
                    && presses < RESUBMITS
                    && retry_due
                    && self.now() < deadline.delivery
                {
                    retry_brief_submit(terminal, identity, &mut presses, &mut submit_error);
                }
            }
            if at_bound {
                let mut observation = json!({
                    "turns_before": turns_before,
                    "file": file,
                    "verify_secs": verify.as_secs(),
                });
                if progress == BriefProgress::Delivered {
                    observation["cause"] = json!("answer-unrecorded");
                    observation["answer_secs"] = json!(answering.map(|wait| wait.as_secs()));
                } else if refused {
                    observation["cause"] = json!("submit-refused");
                    observation["presses"] = json!(presses);
                }
                if migration_open {
                    note_open_migration(&mut observation);
                }
                if let Some(error) = submit_error {
                    observation["submit_error"] = error;
                }
                // The caller can stop the runner as soon as the wait returns.
                match screen.expect("the verification bound reads the pane") {
                    Ok(screen) => observation["screen_tail"] = json!(observe::screen_tail(&screen)),
                    Err(error) => {
                        if answer_wait.is_some() && observation.get("cause").is_none() {
                            observation["cause"] = json!("delivery-screen-unreadable");
                        }
                        observation["screen_cause"] = json!(error.to_string());
                    }
                }
                return Ok(TurnConfirm::Unconfirmed { observation });
            }
            self.sleep(POLL);
        }
    }

    /// Recover an effect interrupted at `opening`, the owner already read
    /// dead. The recorded server is judged first: one gone or replaced took
    /// every pane with it, and the receipt is
    /// read before anything is discharged, its pid read
    /// through the one identity reader; one unanswering whose process runs is
    /// unobservable. Then, in order: the pane's receipt, whose pid is read
    /// before its pane is adopted by exact id; else the recorded pane, which
    /// a reconcile within the bound leaves to register and one past it
    /// closes by that exact id, an adopted shell excepted, which is left
    /// standing; else nothing opened. No pane is enumerated
    /// and no window's name, option or environment is read. Every read here
    /// is three-valued; an adopted pane is recorded as
    /// `window-opened` under the recovered identity before the caller goes
    /// on.
    pub fn recover_opening(&mut self, opening: &crate::intent::Opening) -> Result<Recovered> {
        Ok(match self.recover_controller_opening(opening)? {
            ControllerRecovered::Adopted {
                pane,
                identity,
                registered,
            } => Recovered::Adopted {
                pane,
                identity,
                registered,
            },
            ControllerRecovered::Failed { note, cause } => Recovered::Failed { note, cause },
            ControllerRecovered::Pending { note, cause } => Recovered::Pending { note, cause },
            ControllerRecovered::Herdr { .. } => unreachable!("an item opens on tmux"),
        })
    }

    pub(crate) fn recover_controller_opening(
        &mut self,
        opening: &Opening,
    ) -> Result<ControllerRecovered> {
        let tmux = match &opening.host {
            TerminalHost::Tmux(tmux) => tmux,
            TerminalHost::Herdr { herdr } => return self.recover_herdr_opening(opening, herdr),
        };
        let server = match host::recorded_server(Path::new(&tmux.socket), tmux.server) {
            Ok(server) => server,
            Err(e) => {
                return match unanswering(
                    tmux.server,
                    tmux.server_process_start.as_deref(),
                    Some(&e),
                ) {
                    Observed::Gone { cause } => self.server_gone(tmux, cause),
                    Observed::Unobservable { cause } => Ok(ControllerRecovered::Pending {
                        note: "pane-unobservable",
                        cause: Some(cause.to_owned()),
                    }),
                    Observed::Present(_) => unreachable!("unanswering never returns a pane"),
                };
            }
        };
        if server.pid as u64 != tmux.server || server.start != tmux.server_start {
            return self.server_gone(tmux, "server-replaced");
        }
        let recovered = match receipt::read(&self.receipt_path(), &self.intent_id)? {
            receipt::Reading::Present(registered) => {
                // A receipt naming another pane than the one this effect
                // recorded is not this pane's own: held, never adopted.
                if tmux
                    .pane
                    .as_deref()
                    .is_some_and(|recorded| recorded != registered.pane)
                {
                    return Ok(ControllerRecovered::Pending {
                        note: "receipt-invalid",
                        cause: Some("pane-mismatch".to_owned()),
                    });
                }
                self.judge_registered(process::identity(registered.pid), &registered, &server)?
            }
            receipt::Reading::Invalid { cause } => {
                self.obligations
                    .discharge(Discharge::Receipt(ReceiptEnd::Invalid { cause }));
                ControllerRecovered::Pending {
                    note: "receipt-invalid",
                    cause: Some(cause.to_owned()),
                }
            }
            receipt::Reading::Absent => {
                // No pane recorded and no receipt. A launcher never asked
                // opened nothing. One asked may have opened a window that
                // stands unregistered on a server that answers, and no pane
                // is enumerated to find it, so that obligation
                // stands until the operator's own close or the server's end.
                let Some(pane_id) = &tmux.pane else {
                    let recovered = if tmux.asked {
                        ControllerRecovered::Pending {
                            note: "window-unread",
                            cause: Some("pane-unrecorded".to_owned()),
                        }
                    } else {
                        recovered_failed("nothing-opened", None, &self.obligations)
                    };
                    self.write()?;
                    return Ok(recovered);
                };
                // A shell an earlier runtime typed into ([`Opening::adopted`])
                // is not the effect's own until its receipt names it: past the
                // bound the line never ran there, and the shell stands as it
                // was.
                if tmux.adopted {
                    let recovered = if within_bound(
                        opening,
                        self.clock.wall(),
                        self.run.settings.verify.get()?,
                    ) {
                        ControllerRecovered::Pending {
                            note: "receipt-pending",
                            cause: None,
                        }
                    } else {
                        self.obligations
                            .discharge(Discharge::Receipt(ReceiptEnd::Absent));
                        recovered_failed("nothing-registered", Some("pane-kept"), &self.obligations)
                    };
                    self.write()?;
                    return Ok(recovered);
                }
                let key = PaneRef {
                    pane: pane_id.clone(),
                    server: tmux.server,
                    server_start: Some(tmux.server_start),
                };
                match host::pane_fields(&server, pane_id) {
                    Reading::Live(fields) => {
                        if within_bound(opening, self.clock.wall(), self.run.settings.verify.get()?)
                        {
                            ControllerRecovered::Pending {
                                note: "receipt-pending",
                                cause: None,
                            }
                        } else {
                            // A pane of ours that never ran its line holds
                            // no harness: closed by exact id, the close
                            // discharging it where it answered.
                            self.write_signal()?;
                            let close = host::kill_pane(&fields.pane);
                            let cause = match &close {
                                Close::Closed => "pane-closed",
                                Close::AlreadyGone => "pane-gone",
                                Close::Unreadable { .. } => "pane-close-unreadable",
                            };
                            self.obligations.discharge(Discharge::Pane {
                                pane: key,
                                end: PaneEnd::Close(close),
                            });
                            self.obligations
                                .discharge(Discharge::Receipt(ReceiptEnd::Absent));
                            recovered_failed("nothing-registered", Some(cause), &self.obligations)
                        }
                    }
                    Reading::Gone => {
                        self.obligations.discharge(Discharge::Pane {
                            pane: key,
                            end: PaneEnd::Gone,
                        });
                        self.obligations
                            .discharge(Discharge::Receipt(ReceiptEnd::Absent));
                        recovered_failed("nothing-registered", Some("pane-gone"), &self.obligations)
                    }
                    Reading::Unreadable { cause } => ControllerRecovered::Pending {
                        note: "pane-unobservable",
                        cause: Some(cause.to_owned()),
                    },
                }
            }
        };
        self.write()?;
        Ok(recovered)
    }

    /// What the receipt's registered pid settles,
    /// read through the one identity reader, over the recorded set. The receipt
    /// was read and the registered pane adopted, written before any close,
    /// so a run killed at the close has the adopted pane
    /// and the receipt-read durable. A live registered pid can be the
    /// confinement wrapper, so the foreground judge identifies the lane's
    /// harness. A gone pane leaves that live pid owed, held `pid-live`. Gone:
    /// the registered pid holds nothing, and the pane it registered is closed
    /// through the signal-writing close, which records the first signal before
    /// the kill and discharges the pane by its own answer, a close that did not
    /// confirm holding the intent open. Unreadable: held with the cause, never
    /// read as an exit.
    fn judge_registered(
        &mut self,
        identity: Reading<Identity>,
        registered: &receipt::Receipt,
        server: &Server,
    ) -> Result<ControllerRecovered> {
        let registered_pane = PaneRef {
            pane: registered.pane.clone(),
            server: server.pid as u64,
            server_start: Some(server.start),
        };
        let role = self.principal_role();
        self.obligations
            .adopt(registered_pane.clone(), role, self.harness);
        self.write()?;
        Ok(match identity {
            Reading::Live(identity) => match host::pane_fields(server, &registered.pane) {
                Reading::Live(fields) => {
                    let identity = if let Some(harness) = self.harness {
                        let target = Target::new(&self.run.settings.harness_binaries, harness)?;
                        match crate::observe::foreground(
                            fields.pid,
                            &|name| target.owns(name),
                            None,
                        ) {
                            ProcessReading::Harness { identity } => identity,
                            // A remote lane's own registered SSH process
                            // represents its session on this host.
                            ProcessReading::ForegroundOther { name, pid }
                                if name == "ssh" && pid == identity.pid =>
                            {
                                identity
                            }
                            ProcessReading::Unread { cause } => {
                                return Ok(ControllerRecovered::Pending {
                                    note: "identity-unreadable",
                                    cause: Some(cause.to_owned()),
                                });
                            }
                            ProcessReading::ShellsOnly
                            | ProcessReading::HarnessUp
                            | ProcessReading::ForegroundShell { .. }
                            | ProcessReading::ForegroundOther { .. } => {
                                return Ok(ControllerRecovered::Pending {
                                    note: "identity-pending",
                                    cause: None,
                                });
                            }
                        }
                    } else {
                        identity
                    };
                    self.add(Obligation::Process(identity.clone()))?;
                    ControllerRecovered::Adopted {
                        pane: fields.pane,
                        identity,
                        registered: json!({
                            "pane": registered.pane,
                            "pid": registered.pid,
                            "written_at": registered.written_at,
                        }),
                    }
                }
                // The pane is gone but the registered pid reads live: the
                // process survived its pane, a pid
                // obligation the pane's disappearance cannot discharge.
                Reading::Gone => {
                    self.discharge(Discharge::Pane {
                        pane: registered_pane.clone(),
                        end: PaneEnd::Gone,
                    })?;
                    self.add(Obligation::Pid {
                        pid: registered.pid,
                    })?;
                    ControllerRecovered::Pending {
                        note: "pane-gone",
                        cause: Some("pid-live".to_owned()),
                    }
                }
                Reading::Unreadable { cause } => {
                    self.add(Obligation::Pid {
                        pid: registered.pid,
                    })?;
                    ControllerRecovered::Pending {
                        note: "pane-unobservable",
                        cause: Some(cause.to_owned()),
                    }
                }
            },
            Reading::Gone => match host::pane_state(server, &registered.pane) {
                Reading::Live(host::PaneState::Running(_))
                    if self.op == crate::intent::EffectOp::RequestTransfer =>
                {
                    ControllerRecovered::Pending {
                        note: "harness-exited",
                        cause: Some("pane-foreground-changed".to_owned()),
                    }
                }
                // A retained pane still has an exact key even after its
                // recorded program exited.
                Reading::Live(
                    host::PaneState::Running(host::PaneFields { pane, .. })
                    | host::PaneState::Dead(pane),
                ) => {
                    let cause = match self.standing_pane(pane) {
                        Ok(token) => match self.close_pane(token)? {
                            Close::Closed => "pane-closed",
                            Close::AlreadyGone => "pane-gone",
                            Close::Unreadable { .. } => "pane-close-unreadable",
                        },
                        Err(_) => "pane-unrecorded",
                    };
                    recovered_failed(
                        "harness-exited",
                        registered.refusal().or(Some(cause)),
                        &self.obligations,
                    )
                }
                Reading::Gone => {
                    self.discharge(Discharge::Pane {
                        pane: registered_pane,
                        end: PaneEnd::Gone,
                    })?;
                    recovered_failed(
                        "harness-exited",
                        registered.refusal().or(Some("pane-gone")),
                        &self.obligations,
                    )
                }
                Reading::Unreadable { cause } => ControllerRecovered::Pending {
                    note: "harness-exited",
                    cause: Some(cause.to_owned()),
                },
            },
            Reading::Unreadable { cause } => ControllerRecovered::Pending {
                note: "identity-unreadable",
                cause: Some(cause.to_owned()),
            },
        })
    }

    /// The server gone or replaced took every pane and window it held:
    /// the receipt is read first, and a pid it names is read
    /// through the one identity reader; then what the set
    /// names on the server is discharged by that read.
    fn server_gone(
        &mut self,
        tmux: &crate::intent::TmuxOpening,
        cause: &'static str,
    ) -> Result<ControllerRecovered> {
        let role = self.principal_role();
        let startup_refusal = read_receipt_on_gone_server(
            &self.receipt_path(),
            &self.intent_id,
            &mut self.obligations,
            role,
            self.harness,
            tmux.pane.as_deref(),
        )?;
        match self.obligations.pane(role) {
            Some(pane) => self.obligations.discharge(Discharge::Pane {
                pane,
                end: PaneEnd::Gone,
            }),
            None => self.obligations.discharge(Discharge::Window {
                server: tmux.server,
                server_start: tmux.server_start,
            }),
        }
        let recovered = recovered_failed(
            "nothing-opened",
            startup_refusal.or(Some(cause)),
            &self.obligations,
        );
        self.write()?;
        Ok(recovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_waits_to_its_bound_on_a_kept_dead_pane() {
        use crate::effects::{Bootstrap, testing};
        use std::sync::atomic::{AtomicBool, Ordering};

        struct PollClock {
            start: Instant,
            waited: AtomicBool,
        }

        impl crate::clock::Clock for PollClock {
            fn now(&self) -> Instant {
                if self.waited.load(Ordering::Relaxed) {
                    self.start + POLL
                } else {
                    self.start
                }
            }

            fn wall(&self) -> SystemTime {
                UNIX_EPOCH
            }

            fn sleep(&self, _: Duration) {
                assert!(!self.waited.swap(true, Ordering::Relaxed));
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let private = host::Private::start(&root);
        private.ask(&["set-option", "-p", "-t", "%0", "remain-on-exit", "on"]);
        private.ask(&["respawn-pane", "-k", "-t", "%0", "exit 1"]);
        let deadline = Instant::now() + Duration::from_secs(10);
        let pane = loop {
            if let Reading::Live(host::PaneState::Dead(pane)) = host::pane_state(&private.0, "%0") {
                break pane;
            }
            assert!(Instant::now() < deadline, "the pane never read dead");
            std::thread::sleep(POLL);
        };

        let settings = testing::settings(&root);
        let env = crate::journal::Env::system().unwrap();
        let path = root.join(crate::record::FLEET_FILE_NAME);
        let intent: crate::intent::Intent = serde_json::from_value(json!({
            "id": "start-controller:overseer:3:1-1", "op": "start-controller",
            "target": "overseer:3", "revision": 0, "created_at": "2026-01-29T15:20:00Z",
            "outcome": "unconfirmed", "obligations": {"standing": [], "discharged": []}
        }))
        .unwrap();
        let mut fleet: Value = serde_json::from_str(testing::FLEET).unwrap();
        fleet["intents"] = json!([intent]);
        std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let clock = PollClock {
            start: Instant::now(),
            waited: AtomicBool::new(false),
        };
        let run = testing::run(&path, &settings, &env, &root, root.join("mail"), &clock);
        let mut operation = Operation::open(
            &run,
            &intent,
            Bootstrap::Launch {
                launch: None,
                harness: Some(Harness::Claude),
                auxiliary: None,
            },
        )
        .unwrap();
        let polled = operation
            .await_state_until(
                &Runner::Tmux(pane),
                Harness::Claude,
                &|_| false,
                None,
                ScreenCheck::accepting(&|_| false),
                clock.start + POLL,
            )
            .unwrap();
        assert!(matches!(
            polled,
            ControlFlow::Continue(Polled::Unobservable {
                cause: host::PANE_DEAD
            })
        ));
        assert!(clock.waited.load(Ordering::Relaxed));
        assert!(matches!(
            host::pane_state(&private.0, "%0"),
            Reading::Live(host::PaneState::Dead(_))
        ));
    }

    /// The held wait reads who holds the pane and judges the screen only to
    /// refuse what the judge recognises: the harness holding its pane on a
    /// screen no rule knows is ready; on a dialog the judge names it holds
    /// to the bound; a pane the harness never holds is pending at the bound,
    /// named by the one screen read there.
    #[test]
    fn a_held_wait_refuses_only_a_screen_the_judge_recognises() {
        use crate::effects::Bootstrap;
        use crate::effects::testing;

        // the row, what the pane draws, whether the harness holds it, and
        // the state a pending wait reads (none where the wait is ready)
        let rows: [(&str, &str, bool, Option<&str>); 3] = [
            ("a screen no rule knows", "stub frame 9.9", true, None),
            ("a dialog", "Do you want to proceed?", true, Some("asking")),
            ("no harness", "stub frame 9.9", false, Some("unjudged")),
        ];
        for (name, drawn, held, pending) in rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let private = host::Private::start(&root);
            let command = format!("printf '%s\\n' '{drawn}'; exec /bin/sleep 60");
            private.ask(&["respawn-pane", "-k", "-t", "%0", &command]);
            let Reading::Live(fields) = host::pane_fields(&private.0, "%0") else {
                panic!("{name}: the pane stands");
            };
            let pane = fields.pane;
            let deadline = Instant::now() + Duration::from_secs(10);
            while !host::capture(&pane).is_ok_and(|screen| screen.contains(drawn)) {
                assert!(Instant::now() < deadline, "{name}: never drawn");
                std::thread::sleep(POLL);
            }
            let settings = testing::settings(&root);
            let env = crate::journal::Env::system().unwrap();
            let path = root.join(crate::record::FLEET_FILE_NAME);
            let intent: crate::intent::Intent = serde_json::from_value(json!({
                "id": "launch-session:KEN-H:1-1", "op": "launch-session",
                "target": "KEN-H", "revision": 0, "created_at": "2026-01-29T15:20:00Z",
                "outcome": "unconfirmed",
                "obligations": {"standing": [], "discharged": []}
            }))
            .unwrap();
            let mut fleet: Value = serde_json::from_str(testing::FLEET).unwrap();
            fleet["intents"] = json!([intent]);
            std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
            let clock = crate::clock::SystemClock;
            let run = testing::run(&path, &settings, &env, &root, root.join("mail"), &clock);
            let mut operation = Operation::open(
                &run,
                &intent,
                Bootstrap::Launch {
                    launch: None,
                    harness: Some(Harness::Claude),
                    auxiliary: None,
                },
            )
            .unwrap();
            let owns = |program: &str| held && program == "sleep";
            let holds = |state: &State| matches!(state, State::Asking { .. });
            let polled = operation
                .await_held(
                    &Runner::Tmux(pane.clone()),
                    Harness::Claude,
                    &owns,
                    None,
                    Some(&holds),
                    Instant::now(),
                )
                .unwrap();
            match (polled, pending) {
                (Polled::Ready { .. }, None) => {}
                (
                    Polled::Pending {
                        identity,
                        state,
                        screen_tail,
                        ..
                    },
                    Some(word),
                ) => {
                    assert_eq!(identity.is_some(), held, "{name}");
                    assert_eq!(
                        serde_json::to_value(&state).unwrap()["state"],
                        word,
                        "{name}"
                    );
                    assert!(
                        screen_tail.iter().any(|row| row.contains(drawn)),
                        "{name}: {screen_tail:?}"
                    );
                }
                (Polled::Ready { .. }, Some(word)) => panic!("{name}: ready, not {word}"),
                (Polled::Pending { state, .. }, None) => panic!("{name}: pending at {state:?}"),
                (Polled::Gone, _) => panic!("{name}: gone"),
                (Polled::Unobservable { cause }, _) => panic!("{name}: unobservable {cause}"),
            }
        }
    }

    #[test]
    fn controller_start_reconciles_a_receipted_runner_at_identity_read() {
        use crate::controller::{effect, run, transition};
        use crate::effects::testing::run as engine_run;
        use crate::settings::{self as config, HARNESS_BINARIES_KEY};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let private = host::Private::start(&root);
        let server = &private.0;
        let pane = "%0";
        let runner = "printf '❯\u{a0} ready\\n'; exec /bin/sleep 60";
        private.ask(&["respawn-pane", "-k", "-t", pane, runner]);
        let runner = host::pane_fields(server, pane).map(|fields| process::identity(fields.pid));
        let Reading::Live(Reading::Live(identity)) = runner else {
            panic!("the runner's process is live: {runner:?}");
        };
        let read = &[];
        let keys = config::Keys { read, load: &[] };
        let binaries = [(HARNESS_BINARIES_KEY.into(), "claude=/bin/sleep".into())];
        let values = config::layered(&root, &binaries, false, &keys).unwrap();
        let engine = config::EngineSettings::read(&values);
        let settings = effect::Settings {
            engine: &engine,
            launch: &config::LaunchSettings::read(&values),
            controller: &config::ControllerSettings::read(&values),
            inherited: crate::effects::prepare::Inherited {
                copilot_home: None,
                pi_root: None,
                setups: &[],
                account_state: &engine.account_state,
            },
            opener: |_, _| Default::default(),
            opener_session: |_| Ok(None),
        };
        let path = crate::record::fleet_path(&root);
        let env = crate::journal::Env::system().unwrap();
        let clock = &crate::clock::SystemClock;
        let mail = root.join("lane-mail");
        let mut engine = engine_run(&path, settings.engine, &env, &root, mail, clock);
        engine.outcome_arm = transition::outcome_arm;
        let run = effect::Run {
            engine,
            settings: &settings,
            companion: |_| unreachable!(),
        };
        let id = "start-controller:overseer:3:1-1";
        let fleet = json!({
            "controller": {"generation": 3, "pending": {"harness": "claude", "cwd": root}},
            "intents": [{
                "id": id, "op": "start-controller", "target": "overseer:3", "outcome": "unconfirmed",
                "created_at": "2026-01-29T15:20:00Z",
                "phase": {
                    "phase": "identity-read", "pane": pane, "since_ms": 0, "home": root,
                    "server": server.pid, "server_start": server.start, "socket": server.socket,
                    "pid": identity.pid, "start": identity.start,
                },
                "obligations": {"standing": [
                    {"kind": "receipt", "role": "runner"},
                    {"kind": "pane", "pane": pane, "server": server.pid, "server_start": server.start, "role": "runner"},
                    {"kind": "process", "pid": identity.pid, "start": identity.start, "role": "runner"},
                ]},
            }],
        });
        std::fs::write(&path, fleet.to_string()).unwrap();
        let receipt = crate::record::receipt_path(&root, id);
        std::fs::create_dir(receipt.parent().unwrap()).unwrap();
        std::fs::write(&receipt, json!({
            "intent": id, "pane": pane, "pid": identity.pid, "written_at": "2026-01-29T15:20:00Z",
        }).to_string()).unwrap();

        let intent = run::reconcile_intent(&run, id).unwrap().intent;
        assert_eq!(intent.outcome, crate::protocol::Outcome::Confirmed);
        let obligations = intent.obligations.unwrap();
        let receipt_read = |row: &crate::intent::Discharged| {
            row.by == "receipt-read" && row.obligation == Obligation::Receipt
        };
        assert!(obligations.discharged.iter().any(receipt_read));
        assert_eq!(process::identity(identity.pid), Reading::Live(identity));
    }

    /// The session's idle shell, its window beside the runner's, is closed
    /// at the publication only while it stands alone in its window at its
    /// prompt: a shell running a command, keeping a job in the background
    /// or sharing its window with another pane is the person's again and
    /// stands, said by its cause.
    #[test]
    fn the_idle_shell_closes_only_while_it_stands_alone_at_its_prompt() {
        type Use = fn(&host::Private, &Pane, &Path);
        let rows: [(&str, Use, Option<&str>); 4] = [
            ("alone at its prompt", |_, _, _| {}, None),
            (
                "running a command",
                |private, shell, _| {
                    host::send_line(shell, "sleep 30").unwrap();
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while private
                        .ask(&[
                            "display-message",
                            "-p",
                            "-t",
                            &shell.id,
                            "#{pane_current_command}",
                        ])
                        .trim()
                        != "sleep"
                    {
                        assert!(std::time::Instant::now() < deadline, "the command runs");
                        std::thread::sleep(POLL);
                    }
                },
                Some("shell-in-use"),
            ),
            (
                "keeping a job in the background",
                |_, shell, dir| {
                    // The shell writes the job's pid once it has forked it.
                    let job = dir.join("job");
                    let line = format!(
                        "sleep 30 & echo $! > {}.part && mv {0}.part {0}",
                        job.display()
                    );
                    host::send_line(shell, &line).unwrap();
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while !job.exists() {
                        assert!(std::time::Instant::now() < deadline, "the job runs");
                        std::thread::sleep(POLL);
                    }
                },
                Some("shell-in-use"),
            ),
            (
                "sharing its window",
                |private, shell, _| {
                    private.ask(&["split-window", "-d", "-t", &shell.id]);
                },
                Some("shell-in-use"),
            ),
        ];
        for (row, used, cause) in rows {
            let dir = tempfile::tempdir().unwrap();
            let private = host::Private::start(dir.path());
            let shell = private.idle_shell();
            let runner = host::new_window(&private.0, "t", "overseer", dir.path())
                .unwrap_or_else(|e| panic!("{row}: {e:?}"));
            used(&private, &shell, dir.path());
            let windows = || {
                let Reading::Live(windows) = host::list_windows(&private.0, "t") else {
                    panic!("{row}: the windows read");
                };
                windows
                    .into_iter()
                    .map(|(window, _, _)| window)
                    .collect::<Vec<_>>()
            };
            let before = windows();
            assert_eq!(
                close_idle_shell(&runner, &shell.id).as_deref(),
                cause,
                "{row}"
            );
            let expected = match cause {
                None => vec![runner.window.clone()],
                Some(_) => before,
            };
            assert_eq!(windows(), expected, "{row}");
            // A background job outlives the server's end, which hangs up
            // only the terminal's foreground group: it is stopped by the
            // identity read while the shell still holds it unreaped.
            if let Ok(pid) = std::fs::read_to_string(dir.path().join("job")) {
                let pid: u32 = pid.trim().parse().unwrap();
                let Reading::Live(job) = process::identity(pid) else {
                    panic!("{row}: the job runs");
                };
                let stop = process::stop_identities(&[job], Duration::from_secs(5)).unwrap();
                assert!(
                    matches!(stop, process::Stop::Stopped { .. }),
                    "{row}: {stop:?}"
                );
            }
        }
    }

    #[test]
    fn a_confined_receipt_recovers_the_harness_below_its_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let server = host::Private::start(dir.path());
        let server = &server.0;
        let mut settings = crate::effects::testing::settings(dir.path());
        settings.harness_binaries = crate::settings::Judged::of(
            "harness-binaries",
            Ok([(Harness::Claude, "/bin/sleep".into())].into()),
        );
        let env = crate::journal::Env {
            now_secs: 1,
            now_nanos: 1_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = dir.path().join(crate::record::FLEET_FILE_NAME);
        let run = crate::effects::testing::run(
            &path,
            &settings,
            &env,
            dir.path(),
            dir.path().join("lane-mail"),
            &crate::clock::SystemClock,
        );
        let intent = json!({
            "id": "launch-session:KEN-T:1-1", "op": "launch-session", "target": "KEN-T",
            "revision": 0, "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed"
        });
        let mut fleet: Value = serde_json::from_str(crate::effects::testing::FLEET).unwrap();
        fleet["intents"] = json!([intent]);
        std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let intent = serde_json::from_value(intent).unwrap();
        let mut operation = Operation::open(
            &run,
            &intent,
            crate::effects::Bootstrap::Launch {
                launch: None,
                harness: Some(Harness::Claude),
                auxiliary: None,
            },
        )
        .unwrap();
        let opening = operation
            .opening(server, &SessionFloor::Baseline(vec![]), None, None, false)
            .unwrap();
        // The wrapper stays in the pane while its child holds the terminal with it.
        let command = LaunchCommand {
            program: "/bin/sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                "read -r ready; /bin/sleep 30 & child=$!; trap 'kill \"$child\"; wait \"$child\"' HUP; wait \"$child\""
                    .to_owned(),
            ],
            env: Default::default(),
            env_remove: vec![],
            env_files: Default::default(),
            cwd: dir.path().to_path_buf(),
            brief_arg: None,
            brief_path: None,
            confinement: None,
            copilot_model_list_unavailable: None,
        };
        let pane = operation
            .open_controller_window(server, "t", "wrapped", &command, &opening)
            .unwrap()
            .ok()
            .expect("the wrapper's window opened");
        let Some(Phase::Opening { opening }) = operation.controller_phase().cloned() else {
            panic!("the intent is still opening");
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let registered = loop {
            if let receipt::Reading::Present(registered) =
                receipt::read(&operation.receipt_path(), &intent.id).unwrap()
            {
                break registered;
            }
            assert!(std::time::Instant::now() < deadline, "no pane receipt");
            std::thread::sleep(POLL);
        };
        let waiting = operation.recover_controller_opening(&opening).unwrap();
        host::send_line(&pane, "ready").unwrap();
        let harness = loop {
            let rows = process::table().unwrap();
            if let Some(child) = rows
                .iter()
                .find(|row| row.ppid == registered.pid && row.name == "sleep")
                && let Reading::Live(identity) = process::identity(child.pid)
            {
                break identity;
            }
            assert!(std::time::Instant::now() < deadline, "no wrapper child");
            std::thread::sleep(POLL);
        };
        let ControllerRecovered::Adopted {
            identity,
            registered: evidence,
            ..
        } = operation.recover_controller_opening(&opening).unwrap()
        else {
            panic!("the foreground harness was not adopted");
        };
        assert_eq!(identity, harness, "recover the harness under the wrapper");
        assert!(
            operation
                .principal_keys()
                .contains(&Obligation::Process(harness))
        );
        assert_eq!(evidence["pid"], registered.pid);
        assert!(matches!(
            waiting,
            ControllerRecovered::Pending {
                note: "identity-pending",
                ..
            }
        ));
    }

    #[test]
    fn a_copilot_token_read_failure_is_recovered_from_the_pane_receipt() {
        use crate::confine::{Confinement, CopilotToken, Word, Wrapper};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let server = host::Private::start(&root);
        let settings = crate::effects::testing::settings(&root);
        let env = crate::journal::Env::system().unwrap();
        let path = root.join(crate::record::FLEET_FILE_NAME);
        let run = crate::effects::testing::run(
            &path,
            &settings,
            &env,
            &root,
            root.join("lane-mail"),
            &crate::clock::SystemClock,
        );
        let intent = json!({
            "id": "launch-session:KEN-T:1-1", "op": "launch-session", "target": "KEN-T",
            "revision": 0, "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed"
        });
        let mut fleet: Value = serde_json::from_str(crate::effects::testing::FLEET).unwrap();
        fleet["intents"] = json!([intent]);
        std::fs::write(&path, fleet.to_string()).unwrap();
        let intent = serde_json::from_value(intent).unwrap();
        let mut operation = Operation::open(
            &run,
            &intent,
            crate::effects::Bootstrap::Launch {
                launch: None,
                harness: Some(Harness::Copilot),
                auxiliary: None,
            },
        )
        .unwrap();
        let opening = operation
            .opening(
                &server.0,
                &SessionFloor::Baseline(vec![]),
                None,
                None,
                false,
            )
            .unwrap();
        let started = root.join("harness-started");
        let command = LaunchCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), ": > harness-started".into()],
            env: Default::default(),
            env_remove: vec![],
            env_files: Default::default(),
            cwd: root.clone(),
            brief_arg: None,
            brief_path: None,
            confinement: Some(Confinement::Confined {
                wrapper: Wrapper {
                    program: "/usr/bin/env".into(),
                    env: vec![(
                        "COPILOT_GITHUB_TOKEN".into(),
                        Word::CopilotToken(CopilotToken {
                            program: "/usr/bin/false".into(),
                            home: root.clone(),
                        }),
                    )],
                    words: vec![],
                    file: root.join("grants.json"),
                    text: "{}".into(),
                },
            }),
            copilot_model_list_unavailable: None,
        };
        let pane = operation
            .open_controller_window(&server.0, "t", "refused", &command, &opening)
            .unwrap()
            .ok()
            .expect("a pane opened for the launch");
        let Some(Phase::Opening { opening }) = operation.controller_phase().cloned() else {
            panic!("the intent is still opening");
        };
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while !matches!(host::pane_fields(&server.0, &pane.id), Reading::Gone) {
            assert!(Instant::now() < deadline, "the refused launch ends");
            std::thread::sleep(POLL);
        }
        assert_eq!(
            operation.startup_refusal(&pane.id),
            Some("copilot-token-unread")
        );
        assert!(matches!(
            operation.recover_opening(&opening).unwrap(),
            Recovered::Failed {
                cause: Some("copilot-token-unread"),
                ..
            }
        ));
        assert!(!started.exists());
    }

    #[test]
    fn the_answer_gets_its_own_bound_once_the_brief_is_seen() {
        let start = Instant::now();
        let delivery = Duration::from_secs(15);
        let answer = Duration::from_secs(90);
        let just_before_delivery = start + delivery - Duration::from_secs(1);
        let mut deadline = BriefDeadline {
            delivery: start + delivery,
            answer: None,
        };
        assert!(!deadline.reached(just_before_delivery, None));
        assert!(deadline.reached(start + delivery, None));
        assert!(!deadline.reached(just_before_delivery, Some(answer)));
        assert!(!deadline.reached(start + delivery, Some(answer)));
        assert!(deadline.reached(just_before_delivery + answer, Some(answer)));
    }

    #[test]
    fn the_brief_wait_requires_the_brief_after_its_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let server = host::Private::start(dir.path());
        let Reading::Live(fields) = host::pane_fields(&server.0, "%0") else {
            panic!("the private pane is live");
        };
        let mut settings = crate::effects::testing::settings(dir.path());
        settings.verify = crate::settings::Judged::of("verify", Ok(std::time::Duration::ZERO));
        let env = crate::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = dir.path().join(crate::record::FLEET_FILE_NAME);
        let run = crate::effects::testing::run(
            &path,
            &settings,
            &env,
            dir.path(),
            dir.path().join("lane-mail"),
            &crate::clock::SystemClock,
        );
        let intent = serde_json::from_value(json!({
            "id": "launch-session:KEN-T:1-1", "op": "launch-session", "target": "KEN-T",
            "revision": 0, "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
            "obligations": {"standing": [], "discharged": []}
        }))
        .unwrap();
        let mut operation = Operation::open(
            &run,
            &intent,
            crate::effects::Bootstrap::Launch {
                launch: None,
                harness: Some(Harness::Claude),
                auxiliary: None,
            },
        )
        .unwrap();
        let file = dir.path().join("session.jsonl");
        for (texts, cursor, recorded) in [
            (vec!["brief", "other"], 1, false),
            (vec!["other", "brief"], 0, true),
            (vec!["brief"], 1, false),
            (vec!["prefix brief suffix"], 0, false),
            (vec!["brief \r\n"], 0, true),
        ] {
            let rows: String = texts
                .iter()
                .map(|text| {
                    json!({"type": "user", "message": {"content": text}}).to_string() + "\n"
                })
                .collect();
            std::fs::write(&file, rows).unwrap();
            let answer = operation
                .await_delivered_turn(
                    Harness::Claude,
                    (&Runner::Tmux(fields.pane.clone()), None),
                    &file,
                    cursor,
                    "brief",
                    None,
                )
                .unwrap();
            if recorded {
                assert!(
                    matches!(answer, TurnConfirm::Recorded),
                    "{texts:?} cursor={cursor}"
                );
            } else {
                assert!(
                    matches!(answer, TurnConfirm::Unconfirmed { .. }),
                    "{texts:?} cursor={cursor}"
                );
            }
        }
        std::fs::write(&file, r#"{"type":"user","message":{"content":"brief"}}"#).unwrap();
        let answer = operation
            .await_delivered_turn(
                Harness::Claude,
                (&Runner::Tmux(fields.pane.clone()), None),
                &file,
                0,
                "brief",
                Some(Duration::ZERO),
            )
            .unwrap();
        assert!(matches!(
            answer,
            TurnConfirm::Unconfirmed { observation } if observation["cause"] == "answer-unrecorded"
        ));
    }

    /// A worker that writes the main checkout can leave a link at the brief or
    /// in place of its folder: the start changes and makes nothing behind it.
    #[test]
    fn a_link_at_the_brief_or_its_folder_changes_and_makes_nothing_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let settings = crate::effects::testing::settings(&root);
        let env = crate::journal::Env::system().unwrap();
        let path = root.join(crate::record::FLEET_FILE_NAME);
        let run = crate::effects::testing::run(
            &path,
            &settings,
            &env,
            &root,
            root.join("lane-mail"),
            &crate::clock::SystemClock,
        );
        let intent = json!({
            "id": "launch-session:KEN-T:1-1", "op": "launch-session", "target": "KEN-T",
            "revision": 0, "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed"
        });
        let mut fleet: Value = serde_json::from_str(crate::effects::testing::FLEET).unwrap();
        fleet["intents"] = json!([intent]);
        std::fs::write(&path, fleet.to_string()).unwrap();
        let operation = Operation::open(
            &run,
            &serde_json::from_value(intent).unwrap(),
            crate::effects::Bootstrap::Launch {
                launch: None,
                harness: Some(Harness::Claude),
                auxiliary: None,
            },
        )
        .unwrap();
        let (person, behind) = (root.join("person"), root.join("behind"));
        std::fs::write(&person, "person\n").unwrap();
        std::fs::create_dir(&behind).unwrap();

        let intents = root.join("intents");
        std::fs::create_dir(&intents).unwrap();
        let brief = intents.join("launch-session:KEN-T:1-1.brief");
        std::os::unix::fs::symlink(&person, &brief).unwrap();
        assert_eq!(operation.hold_brief("brief").unwrap(), brief);
        assert!(brief.symlink_metadata().unwrap().is_file());
        assert_eq!(std::fs::read_to_string(&brief).unwrap(), "brief\n");
        assert_eq!(std::fs::read_to_string(&person).unwrap(), "person\n");

        std::fs::remove_dir_all(&intents).unwrap();
        std::os::unix::fs::symlink(&behind, &intents).unwrap();
        let refused = operation.hold_brief("brief").unwrap_err();
        assert!(
            refused.to_string().contains(intents.to_str().unwrap()),
            "{refused}"
        );
        assert_eq!(std::fs::read_dir(&behind).unwrap().count(), 0);
    }
}
