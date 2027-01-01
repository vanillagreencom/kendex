//! A recorded local lane's relaunch once its session ended, as after a
//! restart: the requests a recovery relaunch sends, composed from the lane's
//! record alone, so the caller names no field, picks no account and writes
//! no brief.

use std::path::{Path, PathBuf};

use agent_runtime::clock::SystemClock;
use agent_runtime::effects::{Server, fleet_view, overseer_socket, server_home};
use agent_runtime::harness::Harness;
use agent_runtime::journal::Env;
use agent_runtime::record::Locking;

use super::grants::{check_wrapper, worker_writes};
use super::refused;
use crate::error::Result;
use crate::ops;
use crate::ops::lane::{RecoveryReason, tmux_launch_route};
use crate::settings::Settings;
use crate::state::Lane;
use crate::watch::lanes::{
    Composed, Composition, HandoffReading, compose_relaunch, handoff_standing, relaunch_checkout,
};

type Brief = fn(&Lane, Harness) -> std::result::Result<String, String>;

/// The files a restart's relaunch keeps beside the fleet state, as a
/// relaunch names them: its brief and its two requests.
const STEM: &str = "restart-relaunch";

/// A composed restart relaunch: its close, then its launch request, and
/// the account the launch names.
pub struct Relaunch {
    pub close: Close,
    pub launch: PathBuf,
    pub account: Option<String>,
}

/// The reach carried only by the manual command. A preflight binds the
/// launch to the server it authorized. A prior close leaves the launch to
/// resolve its own endpoint and report a refusal against that close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchReach {
    Preflight(Server),
    AfterClose,
}

/// What retires the lane's last attempt before the launch.
pub enum Close {
    /// The `restart-recovery` close request, sent first.
    Request(PathBuf),
    /// The `restart-recovery` close an earlier relaunch confirmed before its
    /// launch failed, by its intent id: the lane stands stopped, so the
    /// launch goes alone.
    Confirmed(String),
}

/// The standalone relaunch command requires the fleet's recorded socket
/// or a guarded Herdr controller. The launch still resolves the lane itself.
pub fn require_controller_socket(settings: &Settings, path: &Path) -> Result<()> {
    if settings.reach.is_some() {
        return Ok(());
    }
    if let Some(controller) = fleet_view(path)?.overseer
        && (controller.herdr()?.is_some() || overseer_socket(&controller).is_some())
    {
        return Ok(());
    }
    Err(refused(
        "server-socket-unrecorded",
        &[("field", "server_socket")],
    ))
}

/// The relaunch of `item`'s local lane from its record, once its session
/// reads ended as a close with no stated ground needs it: a live session
/// refuses `lane-live`, since the `restart-recovery` close would retire a
/// live idle lane. Then the record's own account judged by the launch's
/// judge as the runtime's own read (`Naming::Judge`), with the lane's own
/// charge left out, so an account that cannot take the lane refuses before
/// the close retires anything: with the launch's keys, and for an account
/// the owner excludes with `account-excluded`; then the
/// record's own relaunch on that account and the start brief, which
/// continues from the item's standing handoff, retiring the predecessor on
/// the `restart-recovery` ground; on a lane such a close already left
/// stopped with no successor launch, the launch goes alone. Where no
/// handoff stands, the session ended mid-work, so the brief is the
/// interrupted start brief; a handoff
/// place that cannot be read refuses `handoff-unreadable`, since either
/// brief would state a reading that was never made. A record with no
/// account is judged on none and launches on none. A hosted lane runs
/// where this machine's server is not its own, and refuses `lane-hosted`.
pub fn composed<'a>(
    settings: &Settings,
    path: &Path,
    item: &str,
    host: &ops::Host,
    time: impl Into<agent_runtime::accounts::ReadTime<'a>>,
) -> Result<Relaunch> {
    composed_with_reads(settings, path, item, host, time, None)
}

pub(crate) fn composed_with_reads<'a>(
    settings: &Settings,
    path: &Path,
    item: &str,
    host: &ops::Host,
    time: impl Into<agent_runtime::accounts::ReadTime<'a>>,
    pass: Option<&crate::watch::hosted::PassReads>,
) -> Result<Relaunch> {
    let lane = super::lane_model::lane_of(path, item)?
        .ok_or_else(|| refused("lane-missing", &[("item", item)]))?;
    if let Some(at) = lane
        .host
        .as_deref()
        .filter(|h| !h.is_empty() && *h != "local")
    {
        return Err(refused("lane-hosted", &[("item", item), ("host", at)]));
    }
    ops::lane::ended(&lane, host)?;
    let harness = lane
        .harness
        .as_deref()
        .and_then(Harness::parse)
        .ok_or_else(|| refused("harness-unrecorded", &[("item", item)]))?;
    check_local_registration(settings, &lane)?;
    let account = lane.account.clone().filter(|a| !a.is_empty());
    if let Some(account) = &account {
        ops::lane::named_account_room(
            settings,
            path,
            &ops::lane::NamedAccount {
                item,
                account,
                harness,
                model: lane.model.as_deref().filter(|m| !m.is_empty()),
                host: lane.host.as_deref(),
                naming: agent_runtime::accounts::Naming::Judge,
            },
            Some(item),
            host,
            time.into(),
            pass,
        )?;
    }
    let brief: Brief = match handoff_standing(&settings.state_dir, &lane) {
        HandoffReading::Stands { record: _ } => super::launch::start_brief,
        HandoffReading::None => super::launch::interrupted_start_brief,
        HandoffReading::Unreadable { path } => {
            return Err(refused(
                "handoff-unreadable",
                &[("item", item), ("path", &path.display().to_string())],
            ));
        }
    };
    let Composed { close, launch, .. } = compose_relaunch(
        &lane,
        harness,
        &Composition {
            stem: STEM,
            account: account.as_deref(),
            exclude: None,
            brief,
            ground: RecoveryReason::RestartRecovery,
        },
        &settings.state_dir,
        path,
    )
    .map_err(|cause| refused("relaunch-unprepared", &[("item", item), ("cause", &cause)]))?;
    let close = match lane.restart_closed() {
        Some(id) => Close::Confirmed(id.to_owned()),
        None => Close::Request(close),
    };
    Ok(Relaunch {
        close,
        launch,
        account,
    })
}

/// A local recovery must prove the checkout it will put into its launch
/// request while the original controller's settings are still in force.
pub(crate) fn check_local_registration(settings: &Settings, lane: &Lane) -> Result<()> {
    if lane
        .host
        .as_deref()
        .is_none_or(|h| h.is_empty() || h == "local")
    {
        let checkout = relaunch_checkout(lane)
            .ok_or_else(|| refused("checkout-unrecorded", &[("item", &lane.item)]))?;
        ops::admission::local_checkout(settings, checkout, Some(lane), true)?;
    }
    Ok(())
}

/// What the build of a protected lane would refuse, judged before a probe
/// runs the wrapper and before a relaunch closes the old lane: a wrapper the
/// lane can write, and a link of its Codex home outside its grants.
pub(crate) fn check_launch(settings: &Settings, launch: &ops::LaunchLane) -> Result<()> {
    let closed = settings.lane_network.get()?.is_some();
    // Without one, only a Copilot lane starts, and its own search judges that.
    if crate::ready::on_path(agent_runtime::confine::WRAPPER).is_some() {
        check_wrapper(closed, &worker_writes(settings, launch)?)?;
    }
    if Harness::parse(&launch.harness) != Some(Harness::Codex) {
        return Ok(());
    }
    let seats = super::linked_seats(settings, Some(launch))?;
    let link = seats.iter().find_map(|seat| seat.blocked.first());
    link.map_or(Ok(()), |link| Err(link.refusal(None)))
}

/// Resolve the tmux server and session before sending the close. The close
/// can reach that socket and the launch carries the preflight identity.
/// `launch` names no account where the server gives its lane a Codex home of
/// its own, which admission did not read: a link that home's build would
/// refuse refuses here, with the lane still running.
#[allow(
    clippy::disallowed_methods,
    reason = "a relaunch has no launch intent before its close, so it asks the engine run's fleet server, the very resolve its launch's operation handle asks"
)]
pub fn launch_server(
    settings: &Settings,
    path: &Path,
    item: &str,
    launch: &ops::Request,
    locking: Locking,
) -> Result<Server> {
    let env = Env::system()?;
    let run = super::Run::new(path, settings, &env, locking, &SystemClock)?;
    let fleet = super::fleet(path)?;
    let lane = fleet.lanes.iter().find(|lane| lane.item == item);
    let route = tmux_launch_route(path, lane, &fleet.intents, &fleet.fleet_log)?;
    let session = super::fleet_tmux_session(path)?;
    let (server, session) = match super::local_launch_endpoint(
        &run,
        route,
        fleet.overseer.as_ref(),
        &fleet.lane_tmux_servers,
        true,
    )? {
        Some(super::LaunchEndpoint::Exact {
            server,
            create_session,
        }) => run
            .engine
            .live_fleet_server(server, session.as_deref(), create_session)?,
        Some(super::LaunchEndpoint::Restart {
            previous,
            controller,
        }) => {
            run.engine
                .restart_fleet_server(&previous, controller.as_ref(), session.as_deref())?
        }
        None => run.engine.fleet_server(None, session.as_deref())?,
    };
    if let ops::Request::LaunchLane(launch) = launch
        && cfg!(target_os = "linux")
        && launch.account.is_none()
        && Harness::parse(&launch.harness) == Some(Harness::Codex)
        && let Some(home) = server_home(&server, &session, Harness::Codex)?
    {
        let mut served = launch.clone();
        served.account = Some(home.display().to_string());
        check_launch(settings, &served)?;
    }
    Ok(server)
}
