//! Access-token renewal under the credentials lock every
//! renewer of the account takes: a Claude token by a refresh-token grant at
//! the token endpoint and the credentials file rewritten whole beside
//! itself, a Codex token by the CLI's own `codex app-server` run and its
//! `auth.json` read back. The credentials file is shared with the harness
//! itself and with every other tool on the machine that reads or renews
//! the login, and a refresh-token grant rotates the refresh token, so a
//! renewal that raced another writer, or stopped between the endpoint's
//! answer and the file, would leave the account on a retired token only a
//! fresh login recovers. So the renewal is a step of its own: the runtime
//! re-executes itself for it, leading its own process group, and the step
//! takes the lock, renews and writes the file, while the listing reads its
//! answer. A caller's ceiling signals the listing's group and ends the
//! listing, never a step the endpoint may already have answered. Inside
//! the lock the file is read again and a token a peer wrote that is no
//! longer due for renewal is taken as it stands. The refresh token travels on stdin, never on an
//! argument vector, which is world-readable on Linux.
//!
//! A confined worker whose seat view binds its account's credentials
//! read-only cannot refresh its own sign-in, so it leaves its Claude token
//! to the host for the last ten minutes before expiry, and the host renews
//! on a schedule of its own ([`renew_ahead`]), not only when something
//! reads the accounts. A confined worker that refreshes a writable seat of
//! its own, as a lane-host worker's `/run/kendex-seat`, names no configured
//! account folder, so the schedule skips it as unconfigured. Each attempt,
//! scheduled or inside a read, is one line in `renewal.log` under the
//! account records' root, written by its caller once the step answers: an
//! attempt whose caller ended at its ceiling writes none. Where a confined
//! Claude worker runs on that account, the schedule's next pass logs the
//! token the step renewed as not due; otherwise the renewal leaves no line.
//!
//! A fenced Claude worker runs on a staged copy of its account's access
//! token, which a refresh-token grant retires. lane-host-worker admits such
//! an assignment only under the credentials lock, registering it in the
//! account's [`FENCED`] folder before it stages the token, so a renewal
//! holding that lock has closed admission; its grant goes out only once
//! every registered assignment reads stopped ([`fenced_unstopped`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, UNIX_EPOCH};

use crate::confine::LinkRecords;
use crate::harness::Harness;
use crate::host::{self, Hold, Place};
use crate::record;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::listing::{self, CLAUDE_OAUTH_BETA};
use super::usage::{self, Credential};
use super::{Env, ReadTime, TAG};
use crate::settings::{AccountSettings, Judged};

/// The token endpoint answers HTTP 429 to a POST carrying no User-Agent,
/// whatever the rate; it matches the `claude-cli/` prefix and reads no
/// version.
pub(super) const CLAUDE_TOKEN_UA: &str = "claude-cli/2.1.278 (external, cli)";
/// The POST's own bound is curl's `--max-time 25`; the runner's covers the
/// start.
const TOKEN_BOUND: Duration = Duration::from_secs(30);
/// The CLI keeps running after its stdin closes while a refresh is in
/// flight, and its own request timeouts end it.
const CODEX_BOUND: Duration = Duration::from_secs(60);
/// How long the CLI's stdin stays open for its answer to request 1: a
/// server that reads the end of its input first may end before it answers.
const CODEX_ANSWER_WAIT: Duration = Duration::from_secs(25);
// Pi's native lock can wait 30s, then its refresh can take 15s.
const PI_EXPORT_BOUND: Duration = Duration::from_secs(90);
const PI_HOST_EXTENSION: &str = include_str!("pi-host-sign-in.ts");
pub const PI_WORKER_EXTENSION: &str = include_str!("pi-worker-sign-in.ts");
pub const PI_AUTH: &str = "auth.json";
pub const PI_PROJECTION: &str = "provider.json";
pub const PI_ACCESS: &str = "access";
pub const PI_WORKER_EXTENSION_FILE: &str = "pi-worker-sign-in.ts";
const PI_MODEL_FIX: &str = "check models.json: name a model that it adds as provider/model; for OpenAI Codex or GitHub Copilot, a worker gets only the models that Pi has without it";
const PI_PROGRAM_FIX: &str = "possible causes: Pi cannot resolve the model without models.json, so name it as provider/id; or the httpProxy in settings.json is not a valid address";
const PI_OAUTH_PROVIDERS: [&str; 2] = ["openai-codex", "github-copilot"];
/// A peer's renewal under the lock is one renewal under its own bound.
const LOCK_WAIT: Duration = Duration::from_secs(30);
/// The step's whole run: the lock's wait and the longer of the two
/// renewals, so the step answers before the listing gives up on it.
const STEP_BOUND: Duration = Duration::from_secs(100);
/// The first argument the runtime re-executes itself with for the step.
const STEP_ARG: &str = "accounts-renewal-step";
/// The renewal log under the account records' root, and the generation
/// it moves to once it reaches [`LOG_CAP`] bytes.
const LOG: &str = "renewal.log";
const LOG_PREVIOUS: &str = "renewal.log.1";
const LOG_CAP: u64 = 1024 * 1024;
/// The folder in a Claude account's config directory where lane-host-worker
/// registers each fenced assignment that may launch on a staged copy of the
/// account's access token, from its first launch to its stop: one file per
/// assignment, `ITEM.GENERATION`, holding `{"process": PATH}`, the group
/// record `process lead` writes for it.
/// A name with a leading `.` is a write's temporary file.
const FENCED: &str = ".fenced-assignments";
/// What `codex app-server` reads on stdin for a renewal: the handshake,
/// then `account/read` with `refreshToken`, the request its protocol
/// documents as asking the CLI to refresh its token before answering.
const CODEX_RENEW_REQUESTS: &str = concat!(
    "{\"method\":\"initialize\",\"id\":0,\"params\":{\"clientInfo\":{\"name\":\"agent-runtime\",\"version\":\"1\"}}}\n",
    "{\"method\":\"initialized\"}\n",
    "{\"method\":\"account/read\",\"id\":1,\"params\":{\"refreshToken\":true}}\n",
);

/// Why a renewal did not happen: the status the lane reads, the HTTP code
/// and Retry-After where an endpoint answered, and the cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub status: String,
    pub code: Option<u16>,
    pub retry_after: Option<String>,
    pub cause: String,
}

/// The live access token a renewal answered with and its expiry in epoch
/// milliseconds. `renewed` is false where the read under the lock found a
/// token a peer wrote that is no longer due, and nothing was renewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Live {
    pub token: String,
    pub expires_ms: u64,
    pub renewed: bool,
}

impl Refused {
    /// A refusal this machine raised on its own, which no endpoint answered.
    fn own(status: &str, cause: String) -> Refused {
        Refused {
            status: status.to_owned(),
            code: None,
            retry_after: None,
            cause,
        }
    }
}

/// The listing's snapshot serves Codex; Claude checks its deadline on
/// the child's clock after taking the credentials lock.
#[derive(Debug, Serialize, Deserialize)]
struct Step {
    harness: Harness,
    dir: String,
    links: LinkRecords,
    now: u64,
    client_id: Option<String>,
    token_url: String,
}

/// Files for the confined Pi home. Credential bytes have no Debug or
/// serialization representation outside their projection files.
pub struct PiSignIn {
    pub auth: Vec<u8>,
    pub provider: Option<PiSignInProvider>,
}

pub struct PiSignInProvider {
    pub access: String,
    pub model_config: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct PiProviderConfig {
    provider: String,
    endpoint: String,
    models: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PiRefusal {
    ModelUnavailable,
    CredentialUnavailable,
    EndpointUnusable,
}

impl PiRefusal {
    fn key(self) -> &'static str {
        match self {
            Self::ModelUnavailable => "pi-host-model-unavailable",
            Self::CredentialUnavailable => "pi-host-credential-unavailable",
            Self::EndpointUnusable => "pi-host-endpoint-unusable",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum PiHostReply {
    None,
    #[serde(rename = "unsupported-oauth")]
    UnsupportedOAuth {
        provider: String,
    },
    Refused {
        cause: PiRefusal,
    },
    Projected {
        access: String,
        #[serde(flatten)]
        config: PiProviderConfig,
    },
}

/// The text of `path` itself. The opened entry is the one judged, so a
/// link, a pipe or a second name for the file is not read.
fn pi_plain_file(path: &Path) -> std::io::Result<String> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
    }
    let text = std::io::read_to_string(file)?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

fn pi_auth(home: &Path) -> crate::Result<Map<String, Value>> {
    let path = home.join(PI_AUTH);
    let unread = |cause| {
        crate::Error::refused(
            "pi-auth-unreadable",
            &[("path", &path.display().to_string()), ("cause", cause)],
        )
    };
    match pi_plain_file(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|_| unread("json")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => Err(unread("linked-or-nonregular")),
        Err(_) => Err(unread("read")),
    }
}

/// The Pi folder the step runs on. It takes from the account only what the
/// named model and a renewal need, and nothing that Pi would run: each
/// record's provider and kind, the proxy, and the downloaded catalog.
fn pi_clean_home(home: &Path, mut auth: Map<String, Value>, clean: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new().mode(0o700).create(clean)?;
    for record in auth.values_mut() {
        if record["type"] == "oauth" {
            record["access"] = json!("");
            record["refresh"] = json!("");
        } else {
            *record = json!({"type": "api_key", "key": "-"});
        }
    }
    std::fs::write(clean.join(PI_AUTH), serde_json::to_vec(&auth)?)?;
    let text = pi_plain_file(&home.join("settings.json")).unwrap_or_default();
    let mut settings: Map<String, Value> = serde_json::from_str(&text).unwrap_or_default();
    settings.retain(|name, _| name == "httpProxy");
    std::fs::write(clean.join("settings.json"), serde_json::to_vec(&settings)?)?;
    if let Ok(catalog) = pi_plain_file(&home.join("models-store.json")) {
        std::fs::write(clean.join("models-store.json"), catalog)?;
    }
    Ok(())
}

fn pi_auth_type<'a>(auth: &'a Map<String, Value>, provider: &str) -> Option<&'a str> {
    auth.get(provider)?.get("type")?.as_str()
}

/// Resolve a selected OAuth provider through the same Pi executable that
/// will launch the worker. `scratch` is a fresh directory under the
/// caller's private host backing. The exported OAuth result is removed
/// from that directory before the worker's distinct view is prepared.
pub fn export_pi_sign_in(
    home: &Path,
    binary: &Path,
    model: Option<&str>,
    scratch: &Path,
) -> crate::Result<PiSignIn> {
    let mut auth = pi_auth(home)?;
    let explicit_provider = model.and_then(|model| model.split_once('/').map(|(name, _)| name));
    let (candidates, unsupported): (Vec<_>, Vec<_>) = auth
        .keys()
        .map(String::as_str)
        .filter(|name| pi_auth_type(&auth, name) == Some("oauth"))
        .filter(|name| explicit_provider.is_none_or(|provider| name.eq_ignore_ascii_case(provider)))
        .partition(|name| PI_OAUTH_PROVIDERS.contains(name));
    if explicit_provider.is_some()
        && let Some(provider) = unsupported.first()
    {
        return Err(pi_unsupported_oauth(home, provider));
    }
    let provider = if candidates.is_empty() && unsupported.is_empty() {
        None
    } else {
        // The step's Pi sees neither the models nor the defaults the worker's
        // Pi chooses by, so its own choice could be on another provider.
        let Some(model) = model.filter(|model| !model.is_empty()) else {
            return Err(pi_export_refused(home, "pi-host-model-unnamed"));
        };
        let required = explicit_provider.and_then(|_| candidates.first().copied());
        let reply = pi_host_probe(
            home,
            binary,
            model,
            scratch,
            &candidates.join(","),
            required,
            &unsupported,
        )?;
        match reply {
            PiHostReply::None if required.is_none() => None,
            PiHostReply::None => return Err(pi_export_refused(home, "pi-host-model-unavailable")),
            PiHostReply::UnsupportedOAuth { provider } => {
                return Err(if unsupported.contains(&provider.as_str()) {
                    pi_unsupported_oauth(home, &provider)
                } else {
                    pi_export_refused(home, "pi-host-reply-mismatch")
                });
            }
            PiHostReply::Refused { cause } => return Err(pi_export_refused(home, cause.key())),
            PiHostReply::Projected { access, config } => {
                let standing = pi_auth(home)?;
                let provider = config.provider.as_str();
                let stored = standing
                    .get(provider)
                    .and_then(|entry| entry.get("access")?.as_str());
                if !candidates.contains(&provider)
                    || required.is_some_and(|required| required != provider)
                    || pi_auth_type(&standing, provider) != Some("oauth")
                    || stored != Some(&access)
                    || access.is_empty()
                    || !access.bytes().all(|byte| byte.is_ascii_graphic())
                    || config.models.is_empty()
                {
                    return Err(pi_export_refused(home, "pi-host-reply-mismatch"));
                }
                auth = standing;
                let model_config = serde_json::to_vec(&config)
                    .map_err(|_| pi_export_refused(home, "pi-host-reply-unreadable"))?;
                Some(PiSignInProvider {
                    access,
                    model_config,
                })
            }
        }
    };
    auth.retain(|_, entry| entry.get("type").and_then(Value::as_str) == Some("api_key"));
    Ok(PiSignIn {
        auth: serde_json::to_vec(&auth)
            .map_err(|_| pi_export_refused(home, "pi-auth-unreadable"))?,
        provider,
    })
}

fn pi_export_refused(home: &Path, key: &'static str) -> crate::Error {
    let path = home.display().to_string();
    let mut fields = vec![("path", path.as_str())];
    match key {
        "pi-host-model-unnamed" => fields.push(("fix", "name a model as provider/id")),
        "pi-host-model-unavailable" => fields.push(("fix", PI_MODEL_FIX)),
        "pi-host-program-failed" => fields.push(("fix", PI_PROGRAM_FIX)),
        _ => {}
    }
    crate::Error::refused(key, &fields)
}

fn pi_unsupported_oauth(home: &Path, provider: &str) -> crate::Error {
    crate::Error::refused(
        "pi-host-oauth-provider-unsupported",
        &[
            ("provider", provider),
            ("path", &home.display().to_string()),
        ],
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the host stages one trusted explicit extension, waits for Pi's native credential resolution, and removes the private reply"
)]
fn pi_host_probe(
    home: &Path,
    binary: &Path,
    model: &str,
    scratch: &Path,
    candidates: &str,
    required: Option<&str>,
    unsupported: &[&str],
) -> crate::Result<PiHostReply> {
    let unsupported = serde_json::to_string(unsupported).expect("provider names serialize");
    let parent = scratch
        .parent()
        .ok_or_else(|| pi_export_refused(home, "pi-host-storage"))?;
    let metadata = std::fs::symlink_metadata(parent)
        .map_err(|_| pi_export_refused(home, "pi-host-storage"))?;
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || !parent.canonicalize().is_ok_and(|path| path == parent)
    {
        return Err(pi_export_refused(home, "pi-host-storage"));
    }
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch)
        .map_err(|_| pi_export_refused(home, "pi-host-storage"))?;
    let result = (|| {
        if !std::fs::symlink_metadata(scratch).is_ok_and(|dir| dir.uid() == metadata.uid()) {
            return Err(pi_export_refused(home, "pi-host-storage"));
        }
        let reply = scratch.join("reply.json");
        let clean = scratch.join("home");
        pi_clean_home(home, pi_auth(home)?, &clean)
            .map_err(|_| pi_export_refused(home, "pi-host-storage"))?;
        let extension = scratch.join("pi-host-sign-in.ts");
        std::fs::OpenOptions::new()
            .mode(0o600)
            .create_new(true)
            .write(true)
            .open(&extension)
            .and_then(|mut file| file.write_all(PI_HOST_EXTENSION.as_bytes()))
            .map_err(|_| pi_export_refused(home, "pi-host-storage"))?;
        let extension = extension
            .to_str()
            .ok_or_else(|| pi_export_refused(home, "pi-host-storage"))?;
        let args = [
            "--print",
            "--mode",
            "json",
            "--no-session",
            "--no-approve",
            "--no-extensions",
            "--no-mcp",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--offline",
            "--extension",
            extension,
            "--model",
            model,
        ];
        let place = Place {
            cwd: Some(scratch),
            env: &[
                (Harness::Pi.home_var(), clean.as_os_str()),
                ("KENDEX_PI_SIGN_IN_HOME", home.as_os_str()),
                ("KENDEX_PI_SIGN_IN_REPLY", reply.as_os_str()),
                ("KENDEX_PI_SIGN_IN_PROVIDERS", OsStr::new(candidates)),
                ("KENDEX_PI_SIGN_IN_OTHER_OAUTH", OsStr::new(&unsupported)),
                (
                    "KENDEX_PI_SIGN_IN_REQUIRED_PROVIDER",
                    OsStr::new(required.unwrap_or("")),
                ),
            ],
        };
        // A caller-group stop must leave Pi time to finish native writeback.
        let out = host::run_tagged_fed_own_group(
            TAG,
            "pi",
            binary,
            "pi-host-sign-in",
            &args,
            place,
            b"",
            None,
            PI_EXPORT_BOUND,
        )
        .map_err(|_| pi_export_refused(home, "pi-host-program-unrun"))?;
        if !out.status.success() {
            return Err(pi_export_refused(home, "pi-host-program-failed"));
        }
        if !std::fs::symlink_metadata(&reply).is_ok_and(|meta| {
            meta.is_file()
                && meta.uid() == metadata.uid()
                && meta.nlink() == 1
                && meta.mode() & 0o177 == 0
        }) {
            return Err(pi_export_refused(home, "pi-host-reply-unreadable"));
        }
        let bytes =
            std::fs::read(reply).map_err(|_| pi_export_refused(home, "pi-host-reply-missing"))?;
        serde_json::from_slice(&bytes)
            .map_err(|_| pi_export_refused(home, "pi-host-reply-unreadable"))
    })();
    std::fs::remove_dir_all(scratch)
        .map_err(|_| pi_export_refused(home, "pi-host-cleanup-failed"))?;
    result
}

/// The live access token of the `harness` account at `dir` due for
/// renewal: the one a peer wrote under the lock, else the one
/// the step's renewal brought back. A held lock leaves the login untested.
#[allow(
    clippy::disallowed_methods,
    reason = "the renewal step, this executable re-run apart from the caller's process group through the one runner under its tag, the request on its stdin"
)]
pub fn renew(
    accounts: &AccountSettings,
    account_state: &Path,
    harness: Harness,
    dir: &str,
    now: u64,
) -> Result<Live, Refused> {
    let step = Step {
        harness,
        dir: dir.to_owned(),
        links: LinkRecords::of(account_state),
        now,
        client_id: accounts.claude_client_id.clone(),
        token_url: accounts.claude_token_url.clone(),
    };
    let unrun = |cause: String| Refused::own("error", format!("the renewal step {cause}"));
    let exe = std::env::current_exe().map_err(|e| unrun(format!("could not be found: {e}")))?;
    let request = serde_json::to_string(&step).map_err(|e| unrun(e.to_string()))?;
    let out = host::run_tagged_fed_own_group(
        TAG,
        executable_name(&exe),
        &exe,
        "renew",
        &[STEP_ARG],
        Place::default(),
        request.as_bytes(),
        None,
        STEP_BOUND,
    )
    .map_err(|e| unrun(format!("could not be run: {e}")))?;
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
        Err(unrun(format!(
            "gave no answer: exit={} {}",
            out.status.code().unwrap_or(-1),
            host::stderr_text(&out)
        )))
    })
}

/// The file name of the executable the step re-runs, the program a refusal
/// names: whichever binary runs the listing in process, never a fixed word.
/// One process re-runs one executable, so it is read once.
fn executable_name(exe: &Path) -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        exe.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| exe.display().to_string())
    })
}

/// The step's own run, where `first` is the argument the runtime
/// re-executes itself with for it: the request read from stdin, the
/// answer printed on stdout as one JSON value. `false` for any other run.
pub fn step(first: Option<&OsStr>) -> bool {
    if first != Some(OsStr::new(STEP_ARG)) {
        return false;
    }
    let mut request = String::new();
    let answer = match std::io::stdin()
        .read_to_string(&mut request)
        .map_err(|e| e.to_string())
        .and_then(|_| serde_json::from_str::<Step>(&request).map_err(|e| e.to_string()))
    {
        Ok(step) => renew_here(
            &step,
            crate::confine::confined(),
            || {
                crate::clock::Clock::wall(&crate::clock::SystemClock)
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            },
            claude,
        ),
        Err(cause) => Err(Refused::own(
            "error",
            format!("the renewal step's request could not be read: {cause}"),
        )),
    };
    // The listing that asked may have ended at its ceiling, and the file is
    // written by now: an answer nobody reads is no failure.
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        serde_json::to_string(&answer).unwrap_or_default()
    );
    true
}

/// The renewal under the credentials lock: agent-runtime's record lock,
/// and where `flock(1)` is not on `PATH` the `mkdir` mutex the shell
/// renewers take there instead, so either kind of renewer excludes the
/// other. `grant` is the Claude renewal, [`claude`] outside a test, sent
/// only once no fenced assignment on the account is left running.
/// The lock is held through the grant and the file's write, so each fenced
/// launch admitted after it stages the renewed token. An owner who shares
/// one account folder links its lock files into the others, so the lock is
/// taken where a link that the folder's record accepts leads.
#[allow(
    clippy::disallowed_methods,
    reason = "the credentials lock every renewer of an account takes, through agent-runtime's record lock and, where flock(1) is absent, its mkdir mutex; the one wait is the lock's"
)]
fn renew_here(
    step: &Step,
    confined: bool,
    wall_now: impl FnOnce() -> u64,
    grant: impl FnOnce(&Step, u64) -> Result<Live, Refused>,
) -> Result<Live, Refused> {
    let lock = Path::new(&step.dir).join(".lanes-refresh");
    let lock_file = record::lock_path(&lock);
    let place = step.links.resolve(&lock_file);
    let opened = place.and_then(|at| record::lock_at(at.place));
    let mut guard = opened.map_err(|e| {
        let lock_file = lock_file.display();
        Refused::own(
            "error",
            format!("the lock file {lock_file} could not be opened: {e}"),
        )
    })?;
    let deadline = record::Wait {
        limit: LOCK_WAIT,
        poll: Duration::from_millis(100),
        timer: &crate::clock::SystemClock,
    }
    .start();
    let mutex = !record::flock_on_path(std::env::var_os("PATH").as_deref());
    let held = guard.with_wait(&deadline, || {
        let _mutex = if mutex {
            Some(record::mutex_lock(&lock, &deadline)?)
        } else {
            None
        };
        let credential = usage::credential(step.harness, &step.dir);
        let now = if step.harness == Harness::Claude {
            wall_now()
        } else {
            step.now
        };
        Ok(match credential {
            Credential::Token {
                token, expires_ms, ..
            } if !usage::access_renewal_due(step.harness, expires_ms, now, confined) => Ok(Live {
                token,
                expires_ms,
                renewed: false,
            }),
            Credential::Token { .. }
            | Credential::Missing(_)
            | Credential::Invalid(_)
            | Credential::NoToken { .. } => match step.harness {
                Harness::Claude => match fenced_unstopped(Path::new(&step.dir)) {
                    Ok(()) => grant(step, now),
                    Err(refused) => Err(refused),
                },
                Harness::Codex | Harness::Copilot | Harness::Pi => {
                    codex(&step.dir, &step.links, step.now)
                }
            },
        })
    });
    held.unwrap_or_else(|e| {
        Err(match e.key() {
            "lock-timeout" => Refused::own(
                "unreachable",
                format!(
                    "another tool holds the credentials lock {}",
                    lock_file.display()
                ),
            ),
            _ => Refused::own(
                "error",
                format!(
                    "the credentials lock {} could not be taken: {e}",
                    lock_file.display()
                ),
            ),
        })
    })
}

/// Whether every fenced assignment registered on the Claude account at
/// `dir` reads stopped; else the refusal naming each one that does not,
/// with the reason. With no [`FENCED`] folder no assignment was ever
/// admitted on the account. A registration that cannot be read, or an
/// assignment whose stop cannot be read, is no confirmed stop.
fn fenced_unstopped(dir: &Path) -> Result<(), Refused> {
    let registry = dir.join(FENCED);
    let unread = |e: std::io::Error| {
        Refused::own(
            "error",
            format!(
                "the fenced assignments in {} could not be read: {e}",
                registry.display()
            ),
        )
    };
    let entries = match std::fs::read_dir(&registry) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(unread(e)),
    };
    let mut unstopped = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if let Some(cause) = assignment_running(&entry.path()) {
            unstopped.push(format!("{name} ({cause})"));
        }
    }
    if unstopped.is_empty() {
        return Ok(());
    }
    unstopped.sort();
    Err(Refused::own(
        "unreachable",
        format!(
            "fenced assignments on the account are not confirmed stopped: {}",
            unstopped.join(", ")
        ),
    ))
}

/// Why the fenced assignment registered at `registration` may still run,
/// `None` once it is stopped or its stop removed the registration.
///
/// Stopped is the recorded group gone, leader and members
/// ([`crate::process::group_table`]). The assignment runs in the worker
/// view, a Bubblewrap sandbox in a pid namespace under that leader: a
/// process that leaves the group or daemonizes stays in the namespace, and
/// the leader's exit sends SIGKILL down the sandbox (`--die-with-parent`)
/// and the namespace's init takes every process in it (pid_namespaces(7)).
/// No group record is an assignment staged but not yet started, which
/// holds the token it is about to run on.
fn assignment_running(registration: &Path) -> Option<&'static str> {
    #[derive(Deserialize)]
    struct Registration {
        process: PathBuf,
    }
    let bytes = match std::fs::read(registration) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some("registration-unreadable"),
    };
    let process = match serde_json::from_slice::<Registration>(&bytes) {
        Ok(Registration { process }) if process.is_absolute() => process,
        Ok(_) | Err(_) => return Some("registration-unreadable"),
    };
    match crate::group::read(&process) {
        Ok(None) => Some("not-started"),
        Err(_) => Some("record-unreadable"),
        Ok(Some(leader)) => match crate::process::group_table(&leader) {
            crate::reading::Reading::Gone => None,
            crate::reading::Reading::Live(_) => Some("running"),
            crate::reading::Reading::Unreadable { cause } => Some(cause),
        },
    }
}

/// A refresh-token grant at the Claude token endpoint, the new token, the
/// rotated refresh token (or the one held where the answer carried none)
/// and the new expiry written back whole. Only a login the endpoint proved
/// dead reads `expired`: a step this machine failed on its own is `error`,
/// a POST that never reached the endpoint `unreachable`. The expiry is
/// written with the token or nothing is: a live token under a past
/// `expiresAt` would renew again on every listing and rotate the refresh
/// token the harness holds; a zero lifetime would do the same.
#[allow(
    clippy::disallowed_methods,
    reason = "the one refresh-token grant at the Claude token endpoint, `curl` as PATH finds it, through the one runner under its tag, the refresh token on its stdin"
)]
fn claude(step: &Step, now: u64) -> Result<Live, Refused> {
    let dir = step.dir.as_str();
    let client_id = step
        .client_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            Refused::own(
                "error",
                "no OAuth client id is configured (AGENT_RUNTIME_CLAUDE_CLIENT_ID)".to_owned(),
            )
        })?;
    let path = usage::credential_path(Harness::Claude, dir);
    let mut file = read_json(&path);
    let refresh = file
        .pointer("/claudeAiOauth/refreshToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if refresh.is_empty() {
        return Err(Refused::own(
            "expired",
            format!("there is no refresh token in {path} to renew with"),
        ));
    }
    let body = json!({
        "grant_type": "refresh_token",
        "client_id": client_id,
        "refresh_token": refresh,
    })
    .to_string();
    let beta = format!("anthropic-beta: {CLAUDE_OAUTH_BETA}");
    let args = [
        "-s",
        "--max-time",
        "25",
        "-X",
        "POST",
        step.token_url.as_str(),
        "-A",
        CLAUDE_TOKEN_UA,
        "-H",
        "Content-Type: application/json",
        "-H",
        &beta,
        "-D",
        "-",
        "-w",
        "\n%{http_code}",
        "--data-binary",
        "@-",
    ];
    let out = host::run_tagged_fed(
        TAG,
        "curl",
        Path::new("curl"),
        "token",
        &args,
        Place::default(),
        body.as_bytes(),
        TOKEN_BOUND,
    );
    let out = match out {
        Ok(out) if out.status.success() => out,
        Ok(_) | Err(_) => {
            return Err(Refused::own(
                "unreachable",
                "the token endpoint could not be reached".to_owned(),
            ));
        }
    };
    let answer = usage::answer(&String::from_utf8_lossy(&out.stdout));
    let reply: Value = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let suffix = error_suffix(&reply);
    let refused = |status: String, cause: String| Refused {
        status,
        code: answer.code,
        retry_after: answer.retry_after.clone(),
        cause,
    };
    if let Some(code) = answer.code.filter(|c| !(200..300).contains(c)) {
        return Err(refused(
            usage::refusal_status(code, "expired"),
            format!("the token endpoint refused the renewal with HTTP {code}{suffix}"),
        ));
    }
    let token = reply
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if token.is_empty() {
        return Err(refused(
            "expired".to_owned(),
            format!("the token endpoint returned no access token{suffix}"),
        ));
    }
    let expires_in = reply
        .get("expires_in")
        .and_then(Value::as_u64)
        .filter(|s| *s > 0)
        .ok_or_else(|| {
            refused(
                "expired".to_owned(),
                "the token endpoint returned no usable expires_in".to_owned(),
            )
        })?;
    let rotated = reply
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .unwrap_or(&refresh)
        .to_owned();
    let oauth = &mut file["claudeAiOauth"];
    oauth["accessToken"] = json!(token);
    oauth["refreshToken"] = json!(rotated);
    let expires_ms = (now + expires_in) * 1000;
    oauth["expiresAt"] = json!(expires_ms);
    write_whole(Path::new(&path), &file).map_err(|cause| Refused::own("error", cause))?;
    Ok(Live {
        token,
        expires_ms,
        renewed: true,
    })
}

/// The endpoint's own error object as a suffix for the cause, so an
/// operator reads what the endpoint said rather than only that it said no.
fn error_suffix(reply: &Value) -> String {
    let field = |name: &str| {
        reply
            .pointer(&format!("/error/{name}"))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    match (field("type"), field("message")) {
        ("", "") => String::new(),
        (one, "") | ("", one) => format!(" ({one})"),
        (kind, message) => format!(" ({kind}: {message})"),
    }
}

fn read_json(path: &str) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// `value` written to a fresh file beside `path`, created exclusively and
/// readable by its owner alone, then renamed over `path`: a reader never
/// parses half a file, and a renewal interrupted before the rename leaves
/// the file as it was.
#[allow(
    clippy::disallowed_methods,
    reason = "the one write of a harness's own credentials file, beside itself and renamed into place, under the credentials lock"
)]
fn write_whole(path: &Path, value: &Value) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let temp = dir.join(format!(".credentials.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|e| {
            format!(
                "no temporary file could be created in {}: {e}",
                dir.display()
            )
        })?;
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())? + "\n";
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| std::fs::rename(&temp, path)) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!(
            "the renewed credentials could not be written to {}: {e}",
            path.display()
        ));
    }
    Ok(())
}

/// The home of one Codex renewal, removed when the value drops.
struct CodexHome(PathBuf);

impl CodexHome {
    fn new(links: &LinkRecords, auth: &Path, now: u64) -> std::io::Result<CodexHome> {
        let records = links.dir.as_deref().expect("a renewal has link records");
        std::fs::create_dir_all(records)?;
        let home = records.join(format!("codex-renewal-{now}-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&home)?;
        let home = CodexHome(home);
        symlink(auth, home.0.join("auth.json"))?;
        Ok(home)
    }
}

impl Drop for CodexHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The Codex renewal is the CLI's own: a second refresher of one
/// `auth.json` races every Codex session on the account, and the loser
/// holds a revoked login. `codex app-server` is asked `account/read` with
/// `refreshToken` and writes `auth.json` as any Codex run does; its answer
/// does not say whether the refresh worked, so the file read back is the
/// verdict.
///
/// A worker writes the account folder, and Codex runs programs and replaces
/// files by what its home holds. So the home of this run is a fresh folder
/// beside the link records, where no worker writes, with one link to the
/// sign-in. Codex follows that link, takes its lock beside the file, through
/// a link there too, and renames the new sign-in over it (rust-v0.180.0,
/// `login/src/auth/storage.rs`, `storage_commit.rs`). So the account
/// folder's record judges both links first.
#[allow(
    clippy::disallowed_methods,
    reason = "the one run of the Codex CLI's own renewal, `codex app-server` in a home of its own through the one runner under its tag, the requests on its stdin held open for the answer; the CLI writes auth.json and this reads it back"
)]
fn codex(dir: &str, links: &LinkRecords, now: u64) -> Result<Live, Refused> {
    let path = usage::credential_path(Harness::Codex, dir);
    let unstarted = |cause: String| {
        Refused::own(
            "error",
            format!("codex was not started to renew it: {cause}"),
        )
    };
    let auth = links.resolve(Path::new(&path));
    let auth = auth.map_err(|e| unstarted(e.to_string()))?.place;
    let lock = links.resolve(&auth.with_extension("json.lock"));
    lock.map_err(|e| unstarted(e.to_string()))?;
    let refresh = read_json(&path)
        .pointer("/tokens/refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if refresh.is_empty() {
        return Err(Refused::own(
            "expired",
            format!(
                "there is no refresh token in {path} to renew with; log in again with CODEX_HOME={dir} codex login"
            ),
        ));
    }
    if !on_path(Harness::Codex.binary()) {
        return Err(Refused::own(
            "expired",
            format!(
                "no codex command is on PATH to renew it; install the Codex CLI and run codex once with CODEX_HOME={dir}"
            ),
        ));
    }
    let home = CodexHome::new(links, &auth, now)
        .map_err(|e| unstarted(format!("its folder could not be made: {e}")))?;
    let out = host::run_tagged_fed_own_group(
        TAG,
        Harness::Codex.binary(),
        Path::new(Harness::Codex.binary()),
        "renew",
        &["app-server"],
        Place {
            cwd: Some(&home.0),
            env: &[("CODEX_HOME", home.0.as_os_str())],
        },
        CODEX_RENEW_REQUESTS.as_bytes(),
        Some(Hold {
            answered: answers_request_1,
            limit: CODEX_ANSWER_WAIT,
        }),
        CODEX_BOUND,
    );
    drop(home);
    let (said, answer) = match &out {
        Ok(out) => (
            last_failure(&String::from_utf8_lossy(&out.stderr)),
            error_answer(&String::from_utf8_lossy(&out.stdout)),
        ),
        Err(_) => (String::new(), String::new()),
    };
    match usage::credential(Harness::Codex, dir) {
        Credential::Token {
            token, expires_ms, ..
        } if !usage::expired(expires_ms, now) => Ok(Live {
            token,
            expires_ms,
            renewed: true,
        }),
        Credential::Token { .. } => Err(codex_refusal(dir, &said, &answer)),
        Credential::Missing(_) | Credential::Invalid(_) | Credential::NoToken { .. } => {
            Err(Refused::own(
                "expired",
                format!(
                    "codex left no access token in {path}; run codex once with CODEX_HOME={dir}"
                ),
            ))
        }
    }
}

/// Why a `codex app-server` run left the token expired: one table over the
/// last `Failed to refresh token:` line the CLI logged and its answer to
/// request 1, each pattern a codex-cli 0.159.0 message. Only a refresh
/// token the endpoint refused is a dead login; a request that never
/// reached the endpoint, or an error answer, leaves it untested.
fn codex_refusal(dir: &str, said: &str, answer: &str) -> Refused {
    if said.contains("Your access token could not be refreshed") {
        return Refused::own(
            "expired",
            format!(
                "codex could not renew it: {said}; log in again with CODEX_HOME={dir} codex login"
            ),
        );
    }
    if said.contains("error sending request for url (https://auth.openai.com/") {
        return Refused::own(
            "unreachable",
            format!("codex could not reach the token endpoint: {said}"),
        );
    }
    let said = if said.is_empty() {
        String::new()
    } else {
        format!("codex could not renew it: {said}; ")
    };
    if !answer.is_empty() {
        return Refused::own(
            "unreachable",
            format!("{said}codex answered the renewal with an error: {answer}"),
        );
    }
    let said = if said.is_empty() {
        "codex did not renew it; ".to_owned()
    } else {
        said
    };
    Refused::own(
        "expired",
        format!("{said}run codex once with CODEX_HOME={dir}"),
    )
}

fn answers_request_1(stdout: &[u8]) -> bool {
    String::from_utf8_lossy(stdout).lines().any(|line| {
        serde_json::from_str::<Value>(line)
            .ok()
            .and_then(|reply| reply.get("id").and_then(Value::as_f64))
            == Some(1.0)
    })
}

fn last_failure(stderr: &str) -> String {
    stderr
        .lines()
        .filter_map(|line| line.rsplit_once("Failed to refresh token: "))
        .map(|(_, rest)| rest.to_owned())
        .next_back()
        .unwrap_or_default()
}

/// The CLI's error answers to request 1, one line each: the error's
/// message, or the whole error where it carries none.
fn error_answer(stdout: &str) -> String {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|reply| {
            reply.get("id").and_then(Value::as_f64) == Some(1.0)
                && reply.get("error").is_some_and(|e| !e.is_null())
        })
        .map(
            |reply| match reply["error"].get("message").and_then(Value::as_str) {
                Some(message) => message.to_owned(),
                None => reply["error"].to_string(),
            },
        )
        .collect::<Vec<String>>()
        .join("\n")
}

/// Whether `program` is an executable file on this process's `PATH`, the
/// path the runner resolves it on.
fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

/// Who ran a renewal attempt, as its log line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    Schedule,
    Listing,
}

/// What one renewal attempt came to: a token renewed, one not yet inside
/// its window (left alone, or renewed by a peer first), a refusal, or a
/// due token nothing could be asked for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Attempt<'a> {
    Renewed { expires_ms: u64 },
    NotDue { expires_ms: u64 },
    Refused(&'a Refused),
    Skipped(Skip),
}

/// Why a scheduled renewal asked nothing.
#[derive(Debug, Clone, Copy)]
pub(super) enum Skip {
    /// The refresh token is past its expiry: only a fresh sign-in helps.
    RefreshExpired,
    /// The token endpoint's refusal is recorded for its window.
    RefusalRecorded,
}

impl<'a> Attempt<'a> {
    pub(super) fn of(answer: &'a Result<Live, Refused>) -> Attempt<'a> {
        match answer {
            Ok(live) if live.renewed => Attempt::Renewed {
                expires_ms: live.expires_ms,
            },
            Ok(live) => Attempt::NotDue {
                expires_ms: live.expires_ms,
            },
            Err(refused) => Attempt::Refused(refused),
        }
    }
}

/// One attempt's line in the renewal log under `root`, the account records'
/// root: the UTC time `now`, the account (its alias where the settings name
/// one, else its home, [`log_value`]-escaped), who ran it and the outcome,
/// `cause` last and to the end of the line. The log moves to `renewal.log.1` once it reaches 1 MiB;
/// two writers crossing the cap together can drop that older generation.
/// `Err` is why the line was not written, which stops no renewal.
pub(super) fn log_attempt(
    root: &Path,
    accounts: &AccountSettings,
    dir: &str,
    by: By,
    attempt: Attempt,
    now: u64,
) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let account = accounts
        .aliases
        .iter()
        .find(|a| super::lane_named(dir, &a.name))
        .map_or(dir, |a| a.alias.as_str());
    let account = log_value(account);
    let by = match by {
        By::Schedule => "schedule",
        By::Listing => "listing",
    };
    let outcome = match attempt {
        Attempt::Renewed { expires_ms } => {
            format!(
                "outcome=renewed expires={}",
                crate::clock::iso_utc(expires_ms / 1000)
            )
        }
        Attempt::NotDue { expires_ms } => {
            format!(
                "outcome=not-due expires={}",
                crate::clock::iso_utc(expires_ms / 1000)
            )
        }
        Attempt::Refused(refused) => {
            let code = refused
                .code
                .map(|c| format!(" code={c}"))
                .unwrap_or_default();
            format!(
                "outcome=refused status={}{code} cause={}",
                refused.status,
                refused.cause.replace(['\n', '\r'], " ")
            )
        }
        Attempt::Skipped(skip) => format!(
            "outcome=skipped cause={}",
            match skip {
                Skip::RefreshExpired => "refresh-expired",
                Skip::RefusalRecorded => "refusal-recorded",
            }
        ),
    };
    let line = format!(
        "{} account-renewal account={account} by={by} {outcome}\n",
        crate::clock::iso_utc(now)
    );
    let path = root.join(LOG);
    let failed = |what: &str, e: std::io::Error| format!("{what} {}: {e}", path.display());
    std::fs::create_dir_all(root).map_err(|e| failed("no folder for", e))?;
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() >= LOG_CAP => {
            match std::fs::rename(&path, root.join(LOG_PREVIOUS)) {
                // A peer writer rotated it first.
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(failed("could not rotate", e));
                }
                Ok(()) | Err(_) => {}
            }
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed("could not read", e)),
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()))
        .map_err(|e| failed("could not append to", e))
}

/// A field value as one word of a log line: `%` and each whitespace
/// character written as `%XX` escapes of its UTF-8 bytes, so a folder named
/// with a space or a newline neither splits the field nor starts a line,
/// and the value reads back whole.
fn log_value(value: &str) -> String {
    let mut word = String::with_capacity(value.len());
    for c in value.chars() {
        if c == '%' || c.is_whitespace() {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                word.push_str(&format!("%{byte:02X}"));
            }
        } else {
            word.push(c);
        }
    }
    word
}

/// The host's renewal schedule, one pass of it: each configured Claude
/// account a confined Claude worker of this user runs on, whatever fleet
/// started it, renewed inside the window such a worker leaves to the host,
/// through the same renewal and refusal record an account read uses. A
/// worker is found by the command name of `binaries`' Claude program as
/// well as Claude's own. With no confined Claude worker running it reads
/// no setting or credential and writes nothing. The answer is the lines
/// for the caller's own log: a process or setting it could not read, a
/// home it would not renew, a log line it could not write.
pub fn renew_ahead<'a>(
    env: &Env<'a>,
    binaries: &Judged<BTreeMap<Harness, PathBuf>>,
    time: ReadTime<'a>,
    aliases: impl FnOnce() -> crate::Result<Vec<crate::settings::Alias>>,
) -> Vec<String> {
    let mut notes = Vec::new();
    let program = match binaries.get() {
        Ok(binaries) => binaries.get(&Harness::Claude).cloned(),
        Err(e) => {
            notes.push(format!("account-renewal-unread cause={e}"));
            return notes;
        }
    };
    let homes = confined_homes(&running_claude(program.as_deref(), &mut notes), &mut notes);
    #[cfg(not(test))]
    renew_homes(env, &homes, time, &mut notes, aliases);
    #[cfg(test)]
    renew_homes(env, &homes, time, &mut notes, aliases, &renew);
    notes
}

/// The schedule's pass over `homes`, each a confined worker's pid and the
/// Claude home its environment names, under `env`'s account settings, read
/// only once a home is found. A home is renewed only as the configured
/// account folder it resolves to: the environment of a process this
/// user can start is no authority over which folder the host writes
/// credentials in, so an unmatched one is a note naming its pid alone.
fn renew_homes<'a>(
    env: &Env<'a>,
    homes: &[(u32, String)],
    time: ReadTime<'a>,
    notes: &mut Vec<String>,
    aliases: impl FnOnce() -> crate::Result<Vec<crate::settings::Alias>>,
    #[cfg(test)] renew: &listing::TestRenewal,
) {
    if homes.is_empty() {
        return;
    }
    let mut accounts = match env.accounts.get() {
        Ok(accounts) => accounts,
        Err(e) => {
            notes.push(format!("account-renewal-unread cause={e}"));
            return;
        }
    };
    // Each entry is resolved alone and no folder is opened, so an entry
    // that cannot be read keeps no other home from its renewal. A home
    // whose folder holds no Claude credentials renews nothing.
    let mut configured = BTreeMap::new();
    for entry in &accounts.account_dirs {
        match listing::entry_dir(entry, env.home) {
            Ok(dir) => {
                configured.entry(super::wall::canon(&dir)).or_insert(dir);
            }
            Err(note) => notes.push(note),
        }
    }
    let mut dirs = BTreeSet::new();
    for (pid, home) in homes {
        match configured.get(&super::wall::canon(home)) {
            Some(dir) => {
                dirs.insert(dir.as_str());
            }
            None => notes.push(format!(
                "account-renewal-skipped pid={pid} cause=unconfigured"
            )),
        }
    }
    if dirs.is_empty() {
        return;
    }
    match aliases() {
        Ok(aliases) => accounts.aliases = aliases,
        Err(e) => notes.push(format!("account-renewal-aliases-unread cause={e}")),
    }
    match listing::Ctx::with_time(env, &accounts, time) {
        Ok(mut ctx) => {
            // A test's rows judge the window as an unconfined host does,
            // whatever confinement the test process itself runs under.
            #[cfg(test)]
            {
                ctx.confined = false;
                ctx.renew = renew;
            }
            for dir in dirs {
                listing::renew_scheduled(&mut ctx, dir);
            }
            notes.append(&mut ctx.notes);
        }
        Err(cause) => notes.push(format!("account-renewal-unread cause={cause}")),
    }
}

/// This user's Claude processes: by the command name a Claude session is
/// observed by, or `program`'s, the configured Claude binary. Only Linux
/// confines a worker (`confine`'s macOS profile is unbuilt) and shows
/// another process's environment under `/proc`, so elsewhere there is none
/// to find.
#[cfg(target_os = "linux")]
fn running_claude(program: Option<&Path>, notes: &mut Vec<String>) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let owner = |pid: &str| std::fs::metadata(Path::new("/proc").join(pid)).map(|m| m.uid());
    let Ok(me) = owner("self") else {
        notes.push("account-renewal-unread cause=proc-unreadable".to_owned());
        return Vec::new();
    };
    match crate::process::table() {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| {
                Harness::Claude.owns_process_of(program, &row.name)
                    && owner(&row.pid.to_string()).is_ok_and(|uid| uid == me)
            })
            .map(|row| row.pid)
            .collect(),
        Err(unreadable) => {
            notes.push(format!("account-renewal-unread cause={}", unreadable.cause));
            Vec::new()
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn running_claude(_program: Option<&Path>, _notes: &mut Vec<String>) -> Vec<u32> {
    Vec::new()
}

/// The confined ones among `pids`, each with the Claude home its own
/// environment names ([`crate::effects::claude_home_of`]): a process whose
/// environment holds `AGENT_RUNTIME_CONFINED=1`. Those values are all this
/// takes from an environment, which also holds the worker's secrets. A
/// process that ended meanwhile is passed over; one that could not be read
/// is a note.
fn confined_homes(pids: &[u32], notes: &mut Vec<String>) -> Vec<(u32, String)> {
    let mut homes = Vec::new();
    for &pid in pids {
        let read = match crate::process::identity(pid) {
            crate::reading::Reading::Live(identity) => {
                crate::effects::process_var(pid, crate::confine::CONFINED_VAR).and_then(
                    |confined| match confined.as_deref() {
                        Some("1") => crate::effects::claude_home_of(&identity).map(Some),
                        _ => Ok(None),
                    },
                )
            }
            crate::reading::Reading::Gone => Err("process-gone"),
            crate::reading::Reading::Unreadable { cause } => Err(cause),
        };
        match read {
            Ok(None) | Err("process-gone") => {}
            Ok(Some(kept)) => homes.push((pid, kept.home.display().to_string())),
            Err(cause) => notes.push(format!("account-renewal-unread pid={pid} cause={cause}")),
        }
    }
    homes
}

/// The order of a Claude renewal against the fenced assignments on its
/// account: admission closed while the renewal runs, and no grant while an
/// admitted assignment may still run.
#[cfg(test)]
mod fenced_tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const NOW: u64 = 1_800_000_000;

    /// A Claude account folder whose access token is due, as the renewal step
    /// is asked to renew it.
    fn due_account(dir: &Path) -> Step {
        std::fs::write(
            usage::credential_path(Harness::Claude, dir.to_str().unwrap()),
            json!({"claudeAiOauth": {
                "accessToken": "fixture-access", "refreshToken": "fixture-refresh",
                "expiresAt": (NOW - 60) * 1000,
            }})
            .to_string(),
        )
        .unwrap();
        Step {
            harness: Harness::Claude,
            dir: dir.to_str().unwrap().to_owned(),
            links: LinkRecords::default(),
            now: NOW,
            client_id: None,
            token_url: String::new(),
        }
    }

    fn granted() -> Result<Live, Refused> {
        Ok(Live {
            token: "fixture-renewed".to_owned(),
            expires_ms: (NOW + 28_800) * 1000,
            renewed: true,
        })
    }

    /// One renewal of the account at `step`: its answer and how many grants
    /// it sent, `during` run inside each grant.
    fn renew_counting(step: &Step, during: impl Fn()) -> (Result<Live, Refused>, usize) {
        let grants = AtomicUsize::new(0);
        let answer = renew_here(
            step,
            false,
            || NOW,
            |_, _| {
                grants.fetch_add(1, Ordering::SeqCst);
                during();
                granted()
            },
        );
        (answer, grants.into_inner())
    }

    /// What lane-host-worker registers for an assignment: its name in the
    /// account's fenced folder and its group record's path.
    fn register(account: &Path, name: &str, process: &Path) {
        let registry = account.join(FENCED);
        std::fs::create_dir_all(&registry).unwrap();
        std::fs::write(registry.join(name), json!({"process": process}).to_string()).unwrap();
    }

    /// A process group this test leads and records as `process lead` does,
    /// killed and reaped on drop, with any member it left behind.
    struct Group {
        leader: Child,
        member: Option<u32>,
    }

    impl Group {
        /// `script` run by `sh` as the leader of a new group; it says `ready`
        /// once running, with any pid it adds, then waits on its stdin.
        fn start(script: &str) -> (Group, crate::process::Identity) {
            let mut leader = Command::new("sh")
                .args(["-c", script])
                .process_group(0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut said = String::new();
            BufReader::new(leader.stdout.take().unwrap())
                .read_line(&mut said)
                .unwrap();
            let member = said.trim().strip_prefix("ready").unwrap().trim();
            let member = (!member.is_empty()).then(|| member.parse().unwrap());
            let identity = match crate::process::identity(leader.id()) {
                crate::reading::Reading::Live(identity) => identity,
                other => panic!("the leader's identity: {other:?}"),
            };
            (Group { leader, member }, identity)
        }

        /// The leader exits and is reaped; a member it left keeps running.
        fn end_leader(&mut self) {
            drop(self.leader.stdin.take());
            self.leader.wait().unwrap();
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            let _ = self.leader.kill();
            let _ = self.leader.wait();
            if let Some(member) = self.member {
                let _ = Command::new("kill")
                    .args(["-KILL", &member.to_string()])
                    .status();
            }
        }
    }

    #[test]
    fn a_claude_renewal_sends_its_grant_only_once_each_fenced_assignment_on_the_account_reads_stopped()
     {
        #[derive(Clone, Copy)]
        enum Plant {
            /// The leader still runs.
            Running,
            /// The leader exited; a process it started in its group still runs.
            MemberLeft,
            /// The leader exited with no member left.
            Gone,
            /// Staged, with no group record yet.
            NotStarted,
            /// A group record that does not read.
            RecordUnreadable,
            /// A registration that does not read.
            RegistrationUnreadable,
            /// A write's temporary file, which registers nothing.
            Temporary,
        }
        struct Row {
            name: &'static str,
            plants: &'static [(&'static str, Plant)],
            /// No fenced folder at all.
            no_folder: bool,
            /// The registrations the refusal names; empty where the grant goes.
            named: &'static [&'static str],
        }
        let rows = [
            Row {
                name: "no fenced folder",
                plants: &[],
                no_folder: true,
                named: &[],
            },
            Row {
                name: "an empty fenced folder",
                plants: &[],
                no_folder: false,
                named: &[],
            },
            Row {
                name: "a write's temporary file",
                plants: &[(".tmp-a", Plant::Temporary)],
                no_folder: false,
                named: &[],
            },
            Row {
                name: "a stopped assignment",
                plants: &[("lane-a.g1", Plant::Gone)],
                no_folder: false,
                named: &[],
            },
            Row {
                name: "a running assignment",
                plants: &[("lane-a.g1", Plant::Running)],
                no_folder: false,
                named: &["lane-a.g1"],
            },
            Row {
                name: "a leader gone with a member of its group left",
                plants: &[("lane-a.g1", Plant::MemberLeft)],
                no_folder: false,
                named: &["lane-a.g1"],
            },
            Row {
                name: "an assignment staged and not yet started",
                plants: &[("lane-a.g1", Plant::NotStarted)],
                no_folder: false,
                named: &["lane-a.g1"],
            },
            Row {
                name: "an unreadable group record",
                plants: &[("lane-a.g1", Plant::RecordUnreadable)],
                no_folder: false,
                named: &["lane-a.g1"],
            },
            Row {
                name: "an unreadable registration",
                plants: &[("lane-a.g1", Plant::RegistrationUnreadable)],
                no_folder: false,
                named: &["lane-a.g1"],
            },
            Row {
                name: "one stopped beside one running",
                plants: &[("lane-a.g1", Plant::Gone), ("lane-b.g2", Plant::Running)],
                no_folder: false,
                named: &["lane-b.g2"],
            },
        ];
        for row in rows {
            let temp = tempfile::tempdir().unwrap();
            let account = temp.path().join("account");
            let provider = temp.path().join("provider");
            std::fs::create_dir(&account).unwrap();
            std::fs::create_dir(&provider).unwrap();
            if !row.no_folder {
                std::fs::create_dir(account.join(FENCED)).unwrap();
            }
            let mut groups = Vec::new();
            for &(name, plant) in row.plants {
                let process = provider.join(format!("{name}.process"));
                let record = |identity: &crate::process::Identity| {
                    std::fs::write(&process, serde_json::to_vec(identity).unwrap()).unwrap();
                };
                match plant {
                    Plant::Running => {
                        let (group, identity) = Group::start("echo ready; read go");
                        record(&identity);
                        groups.push(group);
                    }
                    Plant::MemberLeft => {
                        let (mut group, identity) = Group::start(
                            "sleep 300 </dev/null >/dev/null 2>&1 & echo ready $!; read go",
                        );
                        record(&identity);
                        group.end_leader();
                        groups.push(group);
                    }
                    Plant::Gone => {
                        let (mut group, identity) = Group::start("echo ready; read go");
                        record(&identity);
                        group.end_leader();
                        groups.push(group);
                    }
                    Plant::NotStarted => {}
                    Plant::RecordUnreadable => std::fs::write(&process, "not a record").unwrap(),
                    Plant::RegistrationUnreadable => {
                        std::fs::write(account.join(FENCED).join(name), "{}").unwrap();
                        continue;
                    }
                    Plant::Temporary => {
                        std::fs::write(account.join(FENCED).join(name), "{").unwrap();
                        continue;
                    }
                }
                register(&account, name, &process);
            }
            let step = due_account(&account);
            let (answer, grants) = renew_counting(&step, || {});
            if row.named.is_empty() {
                assert_eq!(answer, granted(), "{}", row.name);
                assert_eq!(grants, 1, "{}", row.name);
                continue;
            }
            assert_eq!(grants, 0, "{}: a grant was sent", row.name);
            let refused = answer.expect_err(row.name);
            assert_eq!(
                (refused.status.as_str(), refused.code),
                ("unreachable", None),
                "{}",
                row.name
            );
            for &(name, _) in row.plants {
                assert!(
                    refused.cause.contains(name) == row.named.contains(&name),
                    "{}: assignment {name}",
                    row.name
                );
            }
        }
    }

    /// lane-host-worker's own admission of a fenced Claude assignment on the
    /// account at `account`, named `name` with its group record at `process`:
    /// `admitted`, or the refusal's key.
    fn admit(account: &Path, name: &str, process: &Path) -> String {
        const SCRIPT: &str = r#"
import os, runpy, sys, types
from pathlib import Path
entry, seat, name, process = sys.argv[1:5]
worker = runpy.run_path(entry, run_name="lane-host-worker-fixture")
seat = Path(seat)
args = types.SimpleNamespace(seat_dir=seat, seat_harness="claude", uid=os.getuid(),
                             root=seat.parent.parent.parent / "root")
try:
    with worker["WorkerSeat"](args, seat.parent.parent.name).admission(name, Path(process)):
        pass
    print("admitted")
except worker["Refusal"] as refusal:
    print(refusal.key)
"#;
        let entry =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../orch/scripts/lane-host-worker");
        assert!(
            entry.is_file(),
            "orch's lane-host-worker beside this package: {}",
            entry.display()
        );
        let out = Command::new("python3")
            .arg("-c")
            .arg(SCRIPT)
            .arg(&entry)
            .arg(account)
            .arg(name)
            .arg(process)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn lane_host_worker_admits_no_fenced_assignment_while_a_claude_renewal_holds_the_account() {
        let temp = tempfile::tempdir().unwrap();
        // The enrolled seat's canonical place: PROVIDER/claude/SEAT.
        let account = temp.path().join("provider").join("claude").join("seat");
        std::fs::create_dir_all(&account).unwrap();
        let process = temp.path().join("lane-a.g1.process");
        let registration = account.join(FENCED).join("lane-a.g1");

        let step = due_account(&account);
        let (answer, grants) = renew_counting(&step, || {
            assert_eq!(
                admit(&account, "lane-a.g1", &process),
                "worker-seat-renewing"
            );
            assert!(!registration.exists(), "a refused admission registered");
        });
        assert_eq!((answer, grants), (granted(), 1));

        // Admitted once the renewal ends, its registration holds the next
        // renewal until the assignment reads stopped.
        assert_eq!(admit(&account, "lane-a.g1", &process), "admitted");
        let (answer, grants) = renew_counting(&step, || {});
        assert_eq!(grants, 0);
        assert!(answer.unwrap_err().cause.contains("lane-a.g1"));
        let (mut group, identity) = Group::start("echo ready; read go");
        std::fs::write(&process, serde_json::to_vec(&identity).unwrap()).unwrap();
        let (_, grants) = renew_counting(&step, || {});
        assert_eq!(grants, 0, "a grant under a running assignment");
        group.end_leader();
        let (answer, grants) = renew_counting(&step, || {});
        assert_eq!((answer, grants), (granted(), 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A made-up Pi account, and a made-up `pi` that runs `script` with
    /// `OUT` naming a folder the step does not own.
    struct PiWorld {
        root: PathBuf,
        home: PathBuf,
        pi: PathBuf,
        _temp: tempfile::TempDir,
    }

    impl PiWorld {
        fn new(script: &str) -> PiWorld {
            use std::os::unix::fs::PermissionsExt as _;
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let world = PiWorld {
                home: root.join("account"),
                pi: root.join("pi"),
                root,
                _temp: temp,
            };
            for dir in [&world.home, &world.root.join("out")] {
                std::fs::create_dir(dir).unwrap();
            }
            // The step takes a private folder above its own alone.
            let private = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(&world.root, private.clone()).unwrap();
            let script = format!(
                "#!/bin/sh\nset -eu\numask 077\nOUT='{0}/out'\nROOT='{0}'\nexport OUT ROOT\n{script}",
                world.root.display()
            );
            std::fs::write(&world.pi, script).unwrap();
            std::fs::set_permissions(&world.pi, private).unwrap();
            world
        }

        fn plant(&self, name: &str, value: &Value) -> Vec<u8> {
            let bytes = serde_json::to_vec_pretty(value).unwrap();
            std::fs::write(self.home.join(name), &bytes).unwrap();
            bytes
        }

        fn read(&self, path: &str) -> Value {
            serde_json::from_slice(&std::fs::read(self.root.join(path)).unwrap()).unwrap()
        }

        fn export(&self, model: Option<&str>) -> crate::Result<PiSignIn> {
            export_pi_sign_in(&self.home, &self.pi, model, &self.root.join("scratch"))
        }
    }

    /// Copies the folder Pi was given and names it, then answers `none`.
    const PI_COPIES_ITS_FOLDER: &str = r#"
cp -R "$PI_CODING_AGENT_DIR" "$OUT/home"
printf '"%s"' "$PI_CODING_AGENT_DIR" > "$OUT/name"
printf '{"status":"none"}' > "$KENDEX_PI_SIGN_IN_REPLY"
"#;

    #[test]
    fn the_pi_step_gives_pi_a_folder_with_no_command_and_no_token() {
        let world = PiWorld::new(PI_COPIES_ITS_FOLDER);
        let standing = world.plant(
            PI_AUTH,
            &json!({
                "github-copilot": {"type": "oauth", "access": "fixture-access", "refresh": "fixture-refresh",
                    "expires": 7, "availableModelIds": ["fixture"]},
                "openai": {"type": "api_key", "key": "!fixture-command", "env": {"A": "!fixture-env"}},
            }),
        );
        world.plant(
            "models.json",
            &json!({"providers": {"openai": {"apiKey": "!fixture"}}}),
        );
        world.plant(
            "settings.json",
            &json!({"defaultProvider": "github-copilot", "httpProxy": "http://proxy.example",
                "npmCommand": ["fixture"], "packages": ["npm:fixture"]}),
        );
        let catalog = json!({"github-copilot": {"models": []}});
        world.plant("models-store.json", &catalog);

        let exported = world.export(Some("fixture")).unwrap();

        assert_ne!(world.read("out/name"), json!(world.home));
        let mut names: Vec<_> = std::fs::read_dir(world.root.join("out/home"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["auth.json", "models-store.json", "settings.json"]);
        assert_eq!(
            world.read("out/home/auth.json"),
            json!({
                "github-copilot": {"type": "oauth", "access": "", "refresh": "", "expires": 7,
                    "availableModelIds": ["fixture"]},
                "openai": {"type": "api_key", "key": "-"},
            })
        );
        assert_eq!(
            world.read("out/home/settings.json"),
            json!({"httpProxy": "http://proxy.example"})
        );
        assert_eq!(world.read("out/home/models-store.json"), catalog);
        // The person's own command stays in the account and in the worker's view.
        assert_eq!(std::fs::read(world.home.join(PI_AUTH)).unwrap(), standing);
        let view: Value = serde_json::from_slice(&exported.auth).unwrap();
        assert_eq!(view["openai"]["key"], "!fixture-command");
        assert!(!world.root.join("scratch").exists());
    }

    #[test]
    fn the_pi_step_reads_no_settings_or_catalog_through_a_link_or_a_pipe() {
        for kind in ["symlink", "second-name", "pipe"] {
            let world = PiWorld::new(PI_COPIES_ITS_FOLDER);
            world.plant(
                PI_AUTH,
                &json!({"openai-codex": {"type": "oauth", "access": "a", "refresh": "r", "expires": 0}}),
            );
            let elsewhere = world.root.join("elsewhere.json");
            std::fs::write(&elsewhere, r#"{"httpProxy":"http://elsewhere.example"}"#).unwrap();
            for name in ["settings.json", "models-store.json"] {
                let path = world.home.join(name);
                match kind {
                    "symlink" => std::os::unix::fs::symlink(&elsewhere, path).unwrap(),
                    "second-name" => std::fs::hard_link(&elsewhere, path).unwrap(),
                    _ => assert!(
                        std::process::Command::new("mkfifo")
                            .arg(path)
                            .status()
                            .unwrap()
                            .success()
                    ),
                }
            }
            world.export(Some("fixture")).unwrap();
            assert_eq!(world.read("out/home/settings.json"), json!({}), "{kind}");
            assert!(
                !world.root.join("out/home/models-store.json").exists(),
                "{kind}"
            );
        }
    }

    /// Runs the real extension on a made-up Pi library, which has one Codex
    /// model and renews each sign-in through the store it is given. `BEFORE` runs ahead of the store's first read
    /// and `DURING` while the renewal is open.
    const PI_RUNS_THE_EXTENSION: &str = r#"
lib="$ROOT/node_modules/@earendil-works/pi-coding-agent"
mkdir -p "$lib/node_modules/proper-lockfile"
printf '{"type":"module","exports":"./index.js"}' > "$lib/package.json"
cat > "$lib/index.js" <<'EOF'
import { execSync } from "node:child_process";
import { writeFileSync } from "node:fs";
export const getPackageDir = () => import.meta.dirname;
const baseUrl = "https://codex.example";
export const ModelRuntime = { create: async ({ credentials }) => ({
  getAuth: async (provider) => {
    execSync(process.env.BEFORE, { shell: "/bin/sh" });
    const renewed = await credentials.modify(provider, async (current) => {
      writeFileSync(process.env.OUT + "/handed", JSON.stringify(current ?? null));
      execSync(process.env.DURING, { shell: "/bin/sh" });
      return current && { ...current, access: "renewed", refresh: "next" };
    });
    return renewed && { auth: { apiKey: renewed.access, baseUrl } };
  },
  getAvailableOfType: async (type) => type === "chat" ? [{ id: "fixture", baseUrl }] : [],
}) };
EOF
cat > "$lib/node_modules/proper-lockfile/index.js" <<'EOF'
const { appendFileSync, realpathSync } = require("node:fs");
const log = (line) => appendFileSync(process.env.OUT + "/lock", line + "\n");
exports.lock = async (path, { realpath }) => { log(realpath ? realpathSync(path) : path); return async () => log("released"); };
EOF
cat > "$ROOT/start.mjs" <<'EOF'
const args = process.argv;
let start;
(await import(args[args.indexOf("--extension") + 1])).default({ on: (_event, run) => { start = run; } });
await start({}, { isProjectTrusted: () => false, model: { provider: "openai-codex", id: "fixture" } });
EOF
BEFORE=$(cat "$ROOT/before") DURING=$(cat "$ROOT/during") exec node --no-warnings --experimental-strip-types "$ROOT/start.mjs" "$@"
"#;

    #[test]
    fn the_pi_step_saves_a_renewed_sign_in_into_the_file_it_opened_alone() {
        const LINK: &str = r#"ln -s "$ROOT/elsewhere.json" "$ROOT/link"; mv -f "$ROOT/link" "$ROOT/account/auth.json""#;
        const COMMAND: &str = r#"printf '{"openai-codex":{"type":"api_key","key":"!fixture-planted"}}' > "$ROOT/account/auth.json""#;
        // Longer than its renewed form, so a save without a cut leaves a tail.
        let old = "old".repeat(200);
        let sign_in = json!({"type": "oauth", "access": old, "refresh": "first", "expires": 0});
        for (case, before, during, handed, saved) in [
            ("undisturbed", ":", ":", Some(&sign_in), true),
            ("linked-before-the-read", LINK, ":", None, false),
            (
                "linked-during-the-renewal",
                ":",
                LINK,
                Some(&sign_in),
                false,
            ),
            (
                "command-before-the-read",
                COMMAND,
                ":",
                Some(&Value::Null),
                false,
            ),
        ] {
            let world = PiWorld::new(PI_RUNS_THE_EXTENSION);
            std::fs::write(world.root.join("before"), before).unwrap();
            std::fs::write(world.root.join("during"), during).unwrap();
            let own = json!({"type": "api_key", "key": "!fixture-own"});
            world.plant(PI_AUTH, &json!({"openai-codex": sign_in, "openai": own}));
            let elsewhere = json!({"openai-codex": sign_in}).to_string();
            std::fs::write(world.root.join("elsewhere.json"), &elsewhere).unwrap();

            let exported = world.export(Some("openai-codex/fixture"));

            assert_eq!(
                std::fs::read_to_string(world.root.join("elsewhere.json")).unwrap(),
                elsewhere,
                "{case}"
            );
            assert_eq!(
                world
                    .root
                    .join("out/handed")
                    .exists()
                    .then(|| world.read("out/handed"))
                    .as_ref(),
                handed,
                "{case}"
            );
            // Pi's own lock on a regular file: its resolved name and `.lock`.
            assert_eq!(
                std::fs::read_to_string(world.root.join("out/lock")).unwrap(),
                format!("{}\nreleased\n", world.home.join(PI_AUTH).display()),
                "{case}"
            );
            assert_eq!(
                exported
                    .ok()
                    .and_then(|exported| exported.provider)
                    .map(|provider| provider.access),
                saved.then(|| "renewed".to_owned()),
                "{case}"
            );
            if saved {
                assert_eq!(
                    world.read("account/auth.json"),
                    json!({"openai-codex": {"type": "oauth", "access": "renewed", "refresh": "next", "expires": 0},
                        "openai": own})
                );
            }
        }
    }

    #[test]
    fn a_pi_start_that_names_no_model_is_refused_before_pi_runs_on_a_sign_in() {
        for provider in ["openai-codex", "anthropic"] {
            for model in [None, Some("")] {
                let world = PiWorld::new(PI_COPIES_ITS_FOLDER);
                world.plant(
                    PI_AUTH,
                    &json!({provider: {"type": "oauth", "access": "a", "refresh": "r", "expires": 0},
                        "openai": {"type": "api_key", "key": "fixture"}}),
                );
                let refused = world.export(model).err().expect("the start is refused");
                assert!(
                    matches!(refused, crate::Error::Refused { key, .. } if key == "pi-host-model-unnamed"),
                    "{provider} {model:?}"
                );
                assert!(
                    !world.root.join("out/name").exists(),
                    "{provider} {model:?}"
                );
            }
        }
    }

    #[test]
    fn a_pi_start_that_names_no_model_exports_no_sign_in_where_keys_alone_are_stored() {
        let world = PiWorld::new(PI_COPIES_ITS_FOLDER);
        let keys = json!({"openai": {"type": "api_key", "key": "!fixture-command"}});
        world.plant(PI_AUTH, &keys);
        let exported = world.export(None).unwrap();
        assert!(exported.provider.is_none());
        assert_eq!(
            serde_json::from_slice::<Value>(&exported.auth).unwrap(),
            keys
        );
        assert!(!world.root.join("out/name").exists());
    }

    #[test]
    fn locked_claude_read_renews_only_when_the_current_access_token_is_due() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let step = Step {
            harness: Harness::Claude,
            dir: root.to_str().unwrap().to_owned(),
            links: LinkRecords::default(),
            now: 1_800_000_000,
            // Refuse before curl if the locked read tries to renew.
            client_id: None,
            token_url: String::new(),
        };
        let path = usage::credential_path(step.harness, &step.dir);
        let plant = |token: &str, expiry| {
            std::fs::write(
                &path,
                json!({"claudeAiOauth": {
                    "accessToken": token, "refreshToken": "fixture-refresh", "expiresAt": expiry,
                }})
                .to_string(),
            )
            .unwrap();
        };
        let locked_at = step.now + 10;
        let lock_time = || {
            let mut probe = record::lock(&root.join(".lanes-refresh")).unwrap();
            let deadline = record::Wait {
                limit: Duration::ZERO,
                ..record::Wait::DEFAULT
            }
            .start();
            assert_eq!(
                probe.with_wait(&deadline, || Ok(())).unwrap_err().key(),
                "lock-timeout"
            );
            locked_at
        };
        let taken = |confined| {
            let live = renew_here(&step, confined, lock_time, claude).unwrap();
            (live.token, live.renewed)
        };
        plant("fixture-due", (locked_at + 600) * 1000);
        assert_eq!(taken(true), ("fixture-due".to_owned(), false));
        let refused = renew_here(&step, false, lock_time, claude).unwrap_err();
        assert_eq!((refused.status.as_str(), refused.code), ("error", None));
        assert!(refused.cause.contains("AGENT_RUNTIME_CLAUDE_CLIENT_ID"));

        plant("fixture-peer", (locked_at + 600) * 1000 + 1);
        assert_eq!(taken(false), ("fixture-peer".to_owned(), false));
        plant("fixture-no-expiry", 0);
        assert_eq!(taken(false), ("fixture-no-expiry".to_owned(), false));
    }

    const NOW: u64 = 1_800_000_000;

    struct FixedClock(std::time::Instant);

    impl crate::clock::Clock for FixedClock {
        fn now(&self) -> std::time::Instant {
            self.0
        }
        fn wall(&self) -> std::time::SystemTime {
            UNIX_EPOCH + Duration::from_secs(NOW)
        }
        fn sleep(&self, _: Duration) {
            panic!("the schedule waits on no fixture clock")
        }
    }

    /// One host: an account records' root and a configured Claude home,
    /// the folder `folder`, whose token expires `expires_in` seconds after
    /// [`NOW`], named `alias` where set.
    struct Host {
        temp: tempfile::TempDir,
        state: crate::settings::Judged<std::path::PathBuf>,
        accounts: crate::settings::Judged<AccountSettings>,
        tokens: crate::settings::Judged<Vec<(String, std::path::PathBuf)>>,
        home: String,
        clock: FixedClock,
    }

    impl Host {
        fn new(folder: &str, expires_in: u64, alias: Option<&str>) -> Host {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let home = root.join(folder);
            std::fs::create_dir(&home).unwrap();
            let home = home.to_str().unwrap().to_owned();
            plant_credentials(&home, (NOW + expires_in) * 1000, 0);
            let mut accounts = super::super::tests::settings();
            accounts.account_dirs = vec![home.clone()];
            accounts.aliases = alias
                .map(|alias| crate::settings::Alias {
                    name: folder.to_owned(),
                    alias: alias.to_owned(),
                })
                .into_iter()
                .collect();
            Host {
                state: crate::settings::Judged::of("state", Ok(root.join("state"))),
                accounts: crate::settings::Judged::of("accounts", Ok(accounts)),
                tokens: crate::settings::Judged::of("tokens", Ok(Vec::new())),
                temp,
                home,
                clock: FixedClock(crate::clock::Clock::now(&crate::clock::SystemClock)),
            }
        }

        fn env(&self) -> Env<'_> {
            Env {
                accounts: &self.accounts,
                account_state: &self.state,
                home: None,
                copilot_home: None,
                controller_preference: "",
                account_tokens: &self.tokens,
            }
        }

        /// One scheduled pass over `homes`, each a worker's pid and home,
        /// renewing through `renew`: the notes it left.
        fn pass(&self, homes: &[(u32, String)], renew: &listing::TestRenewal) -> Vec<String> {
            let time = ReadTime {
                snapshot: NOW,
                clock: &self.clock,
            };
            let mut notes = Vec::new();
            let aliases = || self.accounts.get().map(|accounts| accounts.aliases);
            renew_homes(&self.env(), homes, time, &mut notes, aliases, renew);
            notes
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.state.get().unwrap().join("renewal.log"))
                .unwrap_or_default()
        }
    }

    fn plant_credentials(home: &str, expires_ms: u64, refresh_expires_ms: u64) {
        std::fs::write(
            usage::credential_path(Harness::Claude, home),
            json!({"claudeAiOauth": {
                "accessToken": "fixture-access", "refreshToken": "fixture-refresh",
                "expiresAt": expires_ms, "refreshTokenExpiresAt": refresh_expires_ms,
            }})
            .to_string(),
        )
        .unwrap();
    }

    /// A log line's fields as its reader takes them: its time, its event
    /// word, each `key=value` with its `%XX` escapes read back, and `cause`,
    /// which runs to the end of the line.
    fn fields(line: &str) -> BTreeMap<String, String> {
        let unescape = |value: &str| {
            let mut bytes = Vec::new();
            let mut rest = value.as_bytes();
            while let Some((&byte, tail)) = rest.split_first() {
                if byte == b'%' {
                    let hex = std::str::from_utf8(&tail[..2]).unwrap();
                    bytes.push(u8::from_str_radix(hex, 16).unwrap());
                    rest = &tail[2..];
                } else {
                    bytes.push(byte);
                    rest = tail;
                }
            }
            String::from_utf8(bytes).unwrap()
        };
        let (head, cause) = match line.split_once(" cause=") {
            Some((head, cause)) => (head, Some(cause)),
            None => (line, None),
        };
        let mut words = head.split(' ');
        let mut fields = BTreeMap::from([
            ("time".to_owned(), words.next().unwrap().to_owned()),
            ("event".to_owned(), words.next().unwrap().to_owned()),
        ]);
        for word in words {
            let (key, value) = word.split_once('=').unwrap();
            fields.insert(key.to_owned(), unescape(value));
        }
        if let Some(cause) = cause {
            fields.insert("cause".to_owned(), cause.to_owned());
        }
        fields
    }

    fn renewed() -> Result<Live, Refused> {
        Ok(Live {
            token: "fixture-renewed".to_owned(),
            expires_ms: (NOW + 28_800) * 1000,
            renewed: true,
        })
    }

    fn refused() -> Result<Live, Refused> {
        Err(Refused {
            status: "expired".to_owned(),
            code: Some(400),
            retry_after: None,
            cause: "fixture refusal (invalid_grant)".to_owned(),
        })
    }

    #[test]
    fn a_scheduled_pass_with_no_account_read_logs_each_attempt_by_its_outcome() {
        type Line = &'static [(&'static str, &'static str)];
        struct Row {
            name: &'static str,
            folder: &'static str,
            expires_in: u64,
            refresh_expired: bool,
            alias: Option<&'static str>,
            accounts_unread: bool,
            /// A file stands where the renewal log's folder goes.
            log_blocked: bool,
            /// Another configured entry, ahead of the home, is a folder
            /// nobody can read.
            unreadable_entry: bool,
            /// Whether the pass is given the home, else an idle host's
            /// empty set.
            given: bool,
            passes: usize,
            /// The renewal's answers, one per call, in order.
            answers: &'static [fn() -> Result<Live, Refused>],
            notes: &'static [&'static str],
            /// One line per pass that logs, over the fields every line has.
            lines: &'static [Line],
        }
        let base = Row {
            name: "",
            folder: "lane-a",
            expires_in: 300,
            refresh_expired: false,
            alias: None,
            accounts_unread: false,
            log_blocked: false,
            unreadable_entry: false,
            given: true,
            passes: 1,
            answers: &[],
            notes: &[],
            lines: &[],
        };
        let rows = [
            Row {
                name: "due and renewed",
                alias: Some("10claude"),
                answers: &[renewed],
                lines: &[&[
                    ("account", "10claude"),
                    ("outcome", "renewed"),
                    ("expires", "2027-01-15T16:00:00Z"),
                ]],
                ..base
            },
            Row {
                name: "refused, then held by the recorded refusal",
                alias: Some("10claude"),
                passes: 2,
                answers: &[refused],
                lines: &[
                    &[
                        ("account", "10claude"),
                        ("outcome", "refused"),
                        ("status", "expired"),
                        ("code", "400"),
                        ("cause", "fixture refusal (invalid_grant)"),
                    ],
                    &[
                        ("account", "10claude"),
                        ("outcome", "skipped"),
                        ("cause", "refusal-recorded"),
                    ],
                ],
                ..base
            },
            Row {
                name: "outside the window",
                expires_in: 3600,
                lines: &[&[("outcome", "not-due"), ("expires", "2027-01-15T09:00:00Z")]],
                ..base
            },
            Row {
                name: "refresh token expired",
                refresh_expired: true,
                lines: &[&[("outcome", "skipped"), ("cause", "refresh-expired")]],
                ..base
            },
            Row {
                name: "a folder named with a space",
                folder: "lane a",
                expires_in: 3600,
                lines: &[&[("outcome", "not-due"), ("expires", "2027-01-15T09:00:00Z")]],
                ..base
            },
            Row {
                name: "due, beside an unreadable configured entry",
                unreadable_entry: true,
                answers: &[renewed],
                lines: &[&[("outcome", "renewed"), ("expires", "2027-01-15T16:00:00Z")]],
                ..base
            },
            Row {
                name: "a log line that cannot be written",
                expires_in: 3600,
                log_blocked: true,
                notes: &["account-renewal-unlogged"],
                ..base
            },
            Row {
                name: "idle host, accounts unreadable",
                accounts_unread: true,
                given: false,
                ..base
            },
            Row {
                name: "one home, accounts unreadable",
                accounts_unread: true,
                notes: &["account-renewal-unread"],
                ..base
            },
        ];
        for row in rows {
            let mut host = Host::new(row.folder, row.expires_in, row.alias);
            if row.refresh_expired {
                plant_credentials(&host.home, (NOW + row.expires_in) * 1000, (NOW - 1) * 1000);
            }
            let locked = host.temp.path().join("locked");
            if row.unreadable_entry {
                use std::os::unix::fs::PermissionsExt;
                std::fs::create_dir(&locked).unwrap();
                std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
                let mut accounts = host.accounts.get().unwrap();
                accounts
                    .account_dirs
                    .insert(0, locked.to_str().unwrap().to_owned());
                host.accounts = crate::settings::Judged::of("accounts", Ok(accounts));
            }
            if row.log_blocked {
                std::fs::write(host.state.get().unwrap(), "").unwrap();
            }
            if row.accounts_unread {
                host.accounts = crate::settings::Judged::of("accounts", Err("fixture-unread"));
            }
            let homes: Vec<(u32, String)> = if row.given {
                vec![(1, host.home.clone())]
            } else {
                Vec::new()
            };
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let renew = |_: &AccountSettings, _: &Path, harness, dir: &str, now| {
                let call = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert_eq!(
                    (harness, dir, now),
                    (Harness::Claude, host.home.as_str(), NOW)
                );
                row.answers.get(call).expect("an unexpected renewal")()
            };
            let mut notes = Vec::new();
            for _ in 0..row.passes {
                notes.extend(host.pass(&homes, &renew));
            }
            let keys: Vec<&str> = notes
                .iter()
                .map(|note| note.split(' ').next().unwrap())
                .collect();
            assert_eq!(keys, row.notes, "{}: {notes:?}", row.name);
            assert_eq!(calls.into_inner(), row.answers.len(), "{}", row.name);
            let log = host.log();
            let lines: Vec<BTreeMap<String, String>> = log.lines().map(fields).collect();
            let want: Vec<BTreeMap<String, String>> = row
                .lines
                .iter()
                .map(|expected| {
                    let mut want = BTreeMap::from([
                        ("time", "2027-01-15T08:00:00Z"),
                        ("event", "account-renewal"),
                        ("account", host.home.as_str()),
                        ("by", "schedule"),
                    ]);
                    want.extend(expected.iter().copied());
                    want.into_iter()
                        .map(|(k, v)| (k.to_owned(), v.to_owned()))
                        .collect()
                })
                .collect();
            assert_eq!(lines, want, "{}: {log}", row.name);
            if row.unreadable_entry {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
    }

    #[test]
    fn two_schedules_on_one_due_home_renew_it_once() {
        let host = Host::new("lane-a", 300, None);
        let homes = [(1, host.home.clone())];
        let both_due = std::sync::Barrier::new(2);
        let grants = std::sync::atomic::AtomicUsize::new(0);
        let grant = |step: &Step, now: u64| {
            grants.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let expires_ms = (now + 28_800) * 1000;
            std::fs::write(
                usage::credential_path(Harness::Claude, &step.dir),
                json!({"claudeAiOauth": {
                    "accessToken": "fixture-renewed", "refreshToken": "fixture-rotated",
                    "expiresAt": expires_ms,
                }})
                .to_string(),
            )
            .unwrap();
            Ok(Live {
                token: "fixture-renewed".to_owned(),
                expires_ms,
                renewed: true,
            })
        };
        // The step's own run under the credentials lock, its process left out.
        let renew = |accounts: &AccountSettings, state: &Path, harness, dir: &str, now| {
            both_due.wait();
            let step = Step {
                harness,
                dir: dir.to_owned(),
                links: LinkRecords::of(state),
                now,
                client_id: accounts.claude_client_id.clone(),
                token_url: accounts.claude_token_url.clone(),
            };
            renew_here(&step, false, || now, grant)
        };
        let notes = std::thread::scope(|scope| {
            let passes = [
                scope.spawn(|| host.pass(&homes, &renew)),
                scope.spawn(|| host.pass(&homes, &renew)),
            ];
            passes.map(|pass| pass.join().unwrap())
        });
        assert_eq!(notes, [Vec::<String>::new(), Vec::new()]);
        assert_eq!(grants.into_inner(), 1);
        let log = host.log();
        let mut outcomes: Vec<(String, String)> = log
            .lines()
            .map(fields)
            .map(|line| (line["outcome"].clone(), line["expires"].clone()))
            .collect();
        outcomes.sort();
        let renewed_expiry = "2027-01-15T16:00:00Z".to_owned();
        assert_eq!(
            outcomes,
            [
                ("not-due".to_owned(), renewed_expiry.clone()),
                ("renewed".to_owned(), renewed_expiry),
            ]
        );
    }

    /// A process the test started under a program named `name` (the
    /// command name the kernel records is the name it was run by, cut to
    /// 15 bytes), with `vars` its whole environment; killed and reaped on
    /// drop. The program is the system shell, which runs whatever name it
    /// is started by: a multi-call `sleep` such as uutils coreutils refuses
    /// a name other than its own and exits at once.
    #[cfg(target_os = "linux")]
    struct Worker(std::process::Child);

    #[cfg(target_os = "linux")]
    impl Worker {
        fn start(dir: &Path, name: &str, vars: &[(&str, &str)]) -> Worker {
            use std::io::BufRead;
            use std::os::unix::process::CommandExt;
            use std::process::Stdio;
            let program = dir.join(name);
            if std::fs::symlink_metadata(&program).is_err() {
                std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
            }
            // The shell says it runs, then waits on its stdin, which the
            // fixture holds open until it ends the worker.
            let mut child = std::process::Command::new(&program)
                .arg0("sh")
                .args(["-c", "echo ready; read held"])
                .env_clear()
                .envs(vars.iter().copied())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut said = String::new();
            let read = std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut said);
            if said.trim_end() != "ready" {
                let ended = child.try_wait();
                panic!("worker {name} exited before it ran: {read:?} {said:?} {ended:?}");
            }
            let comm = std::fs::read_to_string(format!("/proc/{}/comm", child.id())).unwrap();
            let expected = &name[..name.len().min(15)];
            assert_eq!(
                comm.trim_end(),
                expected,
                "the kernel's name for worker {name}"
            );
            Worker(child)
        }

        fn pid(&self) -> u32 {
            self.0.id()
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_schedule_renews_a_confined_claude_worker_s_configured_home_and_carries_no_other_environment_value()
     {
        let secret = ["sk", "ant", "oat01-fixture-planted-secret"].join("-");
        let host = Host::new("lane-a", 300, Some("10claude"));
        let bin = tempfile::tempdir().unwrap();
        // A configured Claude binary whose name the kernel cuts to 15 bytes.
        let configured_binary = "claude-fixture-wrapper";
        let confined = Worker::start(
            bin.path(),
            configured_binary,
            &[
                ("AGENT_RUNTIME_CONFINED", "1"),
                ("CLAUDE_CONFIG_DIR", &host.home),
                ("CLAUDE_CODE_OAUTH_TOKEN", secret.as_str()),
                ("ANTHROPIC_API_KEY", secret.as_str()),
            ],
        );
        // A home no setting names, holding a due token.
        let planted = host.temp.path().join("planted");
        std::fs::create_dir(&planted).unwrap();
        let planted = planted.to_str().unwrap().to_owned();
        plant_credentials(&planted, (NOW + 300) * 1000, 0);
        let unconfigured = Worker::start(
            bin.path(),
            "claude",
            &[
                ("AGENT_RUNTIME_CONFINED", "1"),
                ("CLAUDE_CONFIG_DIR", &planted),
            ],
        );
        let unconfined = Worker::start(
            bin.path(),
            "claude",
            &[
                ("CLAUDE_CONFIG_DIR", "/fixture/unconfined"),
                ("ANTHROPIC_API_KEY", secret.as_str()),
            ],
        );
        let other = Worker::start(
            bin.path(),
            "not-claude",
            &[
                ("AGENT_RUNTIME_CONFINED", "1"),
                ("CLAUDE_CONFIG_DIR", "/fixture/other"),
            ],
        );

        let mut notes = Vec::new();
        let program = bin.path().join(configured_binary);
        let running = running_claude(Some(&program), &mut notes);
        for (worker, found) in [
            (&confined, true),
            (&unconfigured, true),
            (&unconfined, true),
            (&other, false),
        ] {
            assert_eq!(running.contains(&worker.pid()), found, "{}", worker.pid());
        }
        assert!(!running_claude(None, &mut notes).contains(&confined.pid()));

        // An idle host: no confined Claude worker, so nothing to renew.
        assert_eq!(confined_homes(&[unconfined.pid()], &mut notes), []);
        let homes = confined_homes(
            &[unconfined.pid(), confined.pid(), unconfigured.pid()],
            &mut notes,
        );
        assert_eq!(
            homes,
            [
                (confined.pid(), host.home.clone()),
                (unconfigured.pid(), planted.clone())
            ]
        );

        let calls = std::sync::atomic::AtomicUsize::new(0);
        let renew = |_: &AccountSettings, _: &Path, _, dir: &str, _| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(dir, host.home);
            renewed()
        };
        notes.extend(host.pass(&homes, &renew));
        assert_eq!(calls.into_inner(), 1);
        let log = host.log();
        for said in notes.iter().chain([&log]) {
            assert!(
                !said.contains(&secret),
                "renewal output exposed the fixture credential"
            );
        }
        assert_eq!(
            notes,
            [format!(
                "account-renewal-skipped pid={} cause=unconfigured",
                unconfigured.pid()
            )]
        );
        let lines: Vec<BTreeMap<String, String>> = log.lines().map(fields).collect();
        assert_eq!(lines.len(), 1, "{log}");
        assert_eq!(
            (lines[0]["account"].as_str(), lines[0]["outcome"].as_str()),
            ("10claude", "renewed")
        );
    }
}
