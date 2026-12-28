//! Native session identity: where each harness records its own session and
//! how a lead session for one working directory is found. Only documented
//! or measured store layouts are read, as data; nothing here is decrypted
//! or scraped from terminal text.
//!
//! - Claude Code: `<home>/projects/<cwd slug>/<id>.jsonl`, one row per
//!   event; rows carry `sessionId` and most carry `cwd`. A subagent's file
//!   sits under a `subagents/` directory and is never a lead.
//! - Codex: `<home>/sessions/YYYY/MM/DD/rollout-<stamp>-<id>.jsonl`, whose
//!   first row is `session_meta` with `payload.id`, `payload.cwd` and
//!   `payload.parent_thread_id` (null for a lead).
//! - Copilot CLI: `<home>/session-state/<id>/workspace.yaml` with plain
//!   `id:` and `cwd:` lines, written as the session opens, and
//!   `events.jsonl` beside it, written only at its first turn (see
//!   [`Written`]).
//! - Pi: `<sessions root>/<cwd slug>/<stamp>_<id>.jsonl`, whose first row
//!   is `{"type":"session","id":...,"cwd":...}`.
//!
//! A session is bound by the id its launch fixed, or as the one lead that
//! appeared for its directory after the launch and stood in no baseline
//! read before it. No reader here picks a file by its age: a lookup that
//! can name a neighbour's file is not an API.
//!
//! The same files record each user turn, which is how a delivery is
//! confirmed: a turn the harness itself wrote down arrived, whatever the
//! pane paste returned. These are the user-turn rows in each harness's
//! session file.
//!
//! - Claude Code: a `user` row whose `message.content` is a string, unless
//!   it is marked `isMeta` (text Claude Code added, such as a Stop hook's
//!   reply); a tool result is a `user` row too, with an array.
//! - Codex: an `event_msg` row completing a `UserMessage` item.
//! - Copilot CLI: a `user.message` row in `events.jsonl`.
//! - Pi: a `message` row whose `message.role` is `user`.

use std::fmt::Write;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::reading::{Reading, Unreadable};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub harness: Harness,
    pub id: String,
    pub file: PathBuf,
    pub cwd: PathBuf,
}

pub const CLAUDE_PROJECTS: &str = "projects";
pub const CLAUDE_PROJECT_NAME_VAR: &str = "CLAUDE_CODE_PROJECT_DIR_NAME";
pub const CLAUDE_PROJECT_AMBIGUOUS: &str = "claude-session-project-ambiguous";
pub const CODEX_SESSIONS: &str = "sessions";
pub const COPILOT_SESSION_STATE: &str = "session-state";

/// The home a harness reads when the caller names none.
pub fn default_home(harness: Harness) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(default_home_at(harness, &home))
}

/// The home a harness reads under the home directory `home` when it is
/// named none.
pub(crate) fn default_home_at(harness: Harness, home: &Path) -> PathBuf {
    match harness {
        Harness::Claude => home.join(".claude"),
        Harness::Codex => home.join(".codex"),
        Harness::Copilot => home.join(".copilot"),
        Harness::Pi => home.join(".pi").join("agent"),
    }
}

/// A fresh version 4 UUID for a launch that fixes its session id
/// (`Harness::session_id_words`), from the host's random device; a device
/// that cannot be read is an error, never a predictable id.
pub fn fresh_session_id() -> Result<String> {
    let device = Path::new("/dev/urandom");
    let mut bytes = [0u8; 16];
    fs::File::open(device)
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| Error::io("read", device, e))?;
    Ok(uuid_v4(bytes))
}

/// The RFC 9562 version 4 spelling of sixteen random bytes.
fn uuid_v4(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        hex[0..4].concat(),
        hex[4..6].concat(),
        hex[6..8].concat(),
        hex[8..10].concat(),
        hex[10..16].concat()
    )
}

/// The file a harness writes for a session whose id the launch fixed, under
/// `home` for `cwd`, knowable before the harness writes it; `None` for a
/// harness whose launch fixes no id. Claude Code names the file by the id
/// in the project's directory, Copilot CLI its session's folder by the id.
pub fn fixed_file(harness: Harness, home: &Path, cwd: &Path, id: &str) -> Option<PathBuf> {
    if !harness.fixes_session_id() {
        return None;
    }
    match harness {
        Harness::Claude => Some(
            home.join(CLAUDE_PROJECTS)
                .join(claude_slug(cwd))
                .join(format!("{id}.jsonl")),
        ),
        Harness::Copilot => Some(
            home.join(COPILOT_SESSION_STATE)
                .join(id)
                .join("workspace.yaml"),
        ),
        Harness::Codex | Harness::Pi => None,
    }
}

/// The directory the session `id` under `home` was recorded in, read by
/// the session's own file so a relaunch tells absent from unreadable and
/// its own session from another directory's: `Live(cwd)` where the file
/// the id names is a lead session recording `cwd` (`None` where it records
/// none), `Gone` where the home holds no file for the id or a file that is
/// no lead, `Unreadable` where the store or the file could not be read.
/// Every resumable harness is read by the path its id gives
/// ([`fixed_id_file`]); Pi resumes by file, not id, so it reads absent.
pub fn resume_owner(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    id: &str,
) -> Reading<Option<PathBuf>> {
    resume_file(harness, home, cwd, id).map(|record| record.cwd)
}

/// The file that established ownership. A short Claude transcript may
/// name no working directory before it records its first turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeFile {
    pub path: PathBuf,
    pub cwd: Option<PathBuf>,
}

pub(crate) fn resume_file(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    id: &str,
) -> Reading<ResumeFile> {
    if harness == Harness::Pi {
        return Reading::Gone;
    }
    resume_from(harness, fixed_id_file(harness, home, cwd, id), None)
}

/// Pi's explicit `--session-dir` is the directory of the files themselves.
pub(crate) fn pi_resume_file(dir: &Path, cwd: &Path, id: &str) -> Reading<ResumeFile> {
    let found = pi_fixed_id_file(dir, id);
    if let Reading::Live(file) = &found
        && !fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file())
    {
        return Reading::Unreadable {
            cause: "pi-session-file-unsafe",
        };
    }
    let proof = resume_from(Harness::Pi, found, Some(id));
    if let Reading::Live(resume) = &proof
        && !resume
            .cwd
            .as_deref()
            .is_some_and(|recorded| same_directory(recorded, cwd))
    {
        return Reading::Unreadable {
            cause: "session-owned-elsewhere",
        };
    }
    proof
}

fn resume_from(
    harness: Harness,
    read: Reading<PathBuf>,
    expected_id: Option<&str>,
) -> Reading<ResumeFile> {
    let file = match read {
        Reading::Live(file) => file,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    match identify(harness, &file, None, Written::Turned) {
        Ok(Some(lead)) if expected_id.is_none_or(|id| lead.id == id) => Reading::Live(ResumeFile {
            path: file,
            cwd: Some(lead.cwd),
        }),
        Ok(Some(_)) => Reading::Gone,
        Ok(None) => match harness {
            // A Claude file under the project's directory records its
            // directory in its rows; one too short to carry a row yet is
            // the directory's own.
            Harness::Claude => Reading::Live(ResumeFile {
                path: file,
                cwd: None,
            }),
            Harness::Codex | Harness::Copilot | Harness::Pi => Reading::Gone,
        },
        Err(_) => Reading::Unreadable {
            cause: FILE_UNREADABLE.cause,
        },
    }
}

/// The one session file the id `id` names for `cwd` under `home`, read
/// three-valued: `Live(path)` where the harness has written it, `Gone`
/// where no file carries the id yet, `Unreadable` where a listing or a
/// metadata read failed. Each harness names the file by its id (module
/// doc): Claude by the path its fixed id gives, Copilot by its session-state
/// directory, Codex and Pi by the id in the file name under their store. A
/// file is found by the id its launch bound and never by its age, so a
/// neighbour's or a subagent's file is never named in its place.
pub fn fixed_id_file(harness: Harness, home: &Path, cwd: &Path, id: &str) -> Reading<PathBuf> {
    match harness {
        Harness::Claude => {
            match present_file(claude_owned_project(home, cwd).join(format!("{id}.jsonl"))) {
                Reading::Gone => match fixed_file(harness, home, cwd, id) {
                    Some(file) => match present_file(file) {
                        Reading::Gone => claude_named_file(home, cwd, id),
                        found => found,
                    },
                    None => Reading::Gone,
                },
                found => found,
            }
        }
        Harness::Codex => {
            // The id is the tail of the rollout file name
            // `rollout-<stamp>-<id>.jsonl`, under `sessions/YYYY/MM/DD/`. The
            // store's root is read three-valued through the one listing: no
            // root is a cold home, an absent session; a
            // root that cannot be listed is unreadable, never absent.
            let root = home.join(CODEX_SESSIONS);
            match listed(&root) {
                Reading::Live(_) => {}
                Reading::Gone => return Reading::Gone,
                Reading::Unreadable { cause } => return Reading::Unreadable { cause },
            }
            let suffix = format!("-{id}.jsonl");
            let mut found = Vec::new();
            if let Err(Unreadable { cause }) = walk(&root, &mut found, 3) {
                return Reading::Unreadable { cause };
            }
            match found.into_iter().find(|c| {
                c.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(&suffix))
            }) {
                Some(found) => Reading::Live(found.path),
                None => Reading::Gone,
            }
        }
        Harness::Copilot => present_file(
            home.join(COPILOT_SESSION_STATE)
                .join(id)
                .join("workspace.yaml"),
        ),
        Harness::Pi => pi_fixed_id_file(&pi_default_session_dir(home, cwd), id),
    }
}

fn present_file(file: PathBuf) -> Reading<PathBuf> {
    match fs::metadata(&file) {
        Ok(meta) if meta.is_file() => Reading::Live(file),
        Ok(_) => Reading::Gone,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Reading::Gone,
        Err(_) => Reading::Unreadable {
            cause: STORE_UNREADABLE.cause,
        },
    }
}

fn pi_fixed_id_file(dir: &Path, id: &str) -> Reading<PathBuf> {
    let paths = match listed(dir) {
        Reading::Live(paths) => paths,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let suffix = format!("_{id}.jsonl");
    match paths.into_iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(&suffix))
    }) {
        Some(file) => present_file(file),
        None => Reading::Gone,
    }
}

pub fn pi_default_session_dir(home: &Path, cwd: &Path) -> PathBuf {
    home.join("sessions").join(pi_slug(cwd))
}

/// Historical launches could use a named project folder in the shell
/// environment. Search only for the bound id and verify its recorded cwd.
fn claude_named_file(home: &Path, cwd: &Path, id: &str) -> Reading<PathBuf> {
    let name = format!("{id}.jsonl");
    if Path::new(&name)
        .file_name()
        .is_none_or(|file| file != name.as_str())
    {
        return Reading::Gone;
    }
    let root = home.join(CLAUDE_PROJECTS);
    let projects = match listed(&root) {
        Reading::Live(projects) => projects,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let mut found = None;
    for project in projects {
        let file = project.join(&name);
        match fs::metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(_) => {
                return Reading::Unreadable {
                    cause: STORE_UNREADABLE.cause,
                };
            }
        }
        match identify(Harness::Claude, &file, Some(cwd), Written::Opened) {
            Ok(Some(session)) if session.id == id => {
                if found.replace(file).is_some() {
                    return Reading::Unreadable {
                        cause: CLAUDE_PROJECT_AMBIGUOUS,
                    };
                }
            }
            Ok(_) => {}
            Err(_) => {
                return Reading::Unreadable {
                    cause: FILE_UNREADABLE.cause,
                };
            }
        }
    }
    found.map_or(Reading::Gone, Reading::Live)
}

/// Whether two spellings name one directory, resolved where both resolve,
/// or compared as spelled with trailing separators off.
pub fn same_directory(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            let trimmed = |p: &Path| p.display().to_string().trim_end_matches('/').to_owned();
            trimmed(a) == trimmed(b)
        }
    }
}

/// The existing Claude project-folder setting accepts up to 64 ASCII
/// letters and digits. The full digest distinguishes physical directories
/// even when the native encoder would give them the same key.
pub fn claude_owned_key(cwd: &Path) -> String {
    let physical = fs::canonicalize(cwd).ok();
    let cwd = physical.as_deref().unwrap_or(cwd);
    let mut key = String::with_capacity(64);
    for byte in Sha256::digest(cwd.as_os_str().as_encoded_bytes()) {
        write!(&mut key, "{byte:02x}").expect("write to String");
    }
    key
}

pub fn claude_owned_project(home: &Path, cwd: &Path) -> PathBuf {
    home.join(CLAUDE_PROJECTS).join(claude_owned_key(cwd))
}

/// Check any standing transcript before lending its whole project writable.
/// A link at the owned key could alias a different checkout's directory.
pub fn check_claude_project(project: &Path, cwd: &Path) -> Result<()> {
    let refuse = |path: &Path, reason: &str| {
        Error::refused(
            "claude-project-owner",
            &[
                ("project", &project.display().to_string()),
                ("path", &path.display().to_string()),
                ("checkout", &cwd.display().to_string()),
                ("reason", reason),
            ],
        )
    };
    match fs::symlink_metadata(project) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(refuse(project, "expected-directory")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io("read Claude project", project, e)),
    }
    let mut first_unknown = None;
    for entry in fs::read_dir(project).map_err(|e| Error::io("list Claude project", project, e))? {
        let file = entry
            .map_err(|e| Error::io("list Claude project", project, e))?
            .path();
        if file.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let meta = fs::symlink_metadata(&file)
            .map_err(|e| Error::io("read Claude transcript", &file, e))?;
        if !meta.is_file() {
            return Err(refuse(&file, "expected-transcript-file"));
        }
        match identify(Harness::Claude, &file, None, Written::Opened)? {
            Some(session) if same_directory(cwd, &session.cwd) => {}
            Some(session) => return Err(refuse(&file, &session.cwd.display().to_string())),
            None if meta.len() == 0 => {}
            None if project.ends_with(claude_owned_key(cwd)) && claude_permission_only(&file)? => {}
            None => {
                // Pi may open read-only on this result. Check the rest of
                // the project for a hard refusal before returning it.
                first_unknown.get_or_insert(file);
            }
        }
    }
    first_unknown.map_or(Ok(()), |file| Err(refuse(&file, "checkout-unreadable")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudePermissionRow<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    permission_mode: &'a str,
    session_id: &'a str,
}

/// Claude can persist permissions before the first turn supplies a cwd.
fn claude_permission_only(file: &Path) -> Result<bool> {
    let Some(id) = file.file_stem().and_then(|id| id.to_str()) else {
        return Ok(false);
    };
    let transcript = fs::File::open(file).map_err(|e| Error::io("open", file, e))?;
    let mut found = false;
    for line in BufReader::new(transcript).lines() {
        let line = line.map_err(|e| Error::io("read", file, e))?;
        let Ok(row) = serde_json::from_str::<ClaudePermissionRow<'_>>(&line) else {
            return Ok(false);
        };
        if row.kind != "permission-mode"
            || row.session_id != id
            || !matches!(
                row.permission_mode,
                "acceptEdits"
                    | "auto"
                    | "bypassPermissions"
                    | "default"
                    | "dontAsk"
                    | "manual"
                    | "plan"
            )
        {
            return Ok(false);
        }
        found = true;
    }
    Ok(found)
}

/// Claude Code encodes the physical cwd in its project directory.
/// See https://code.claude.com/docs/en/agent-sdk/sessions and the
/// UTF-16 rolling hash observed in Claude Code 2.1.332.
pub fn claude_slug(cwd: &Path) -> String {
    const MAX: usize = 200;
    let physical = fs::canonicalize(cwd).ok();
    let path = physical.as_deref().unwrap_or(cwd).to_string_lossy();
    let mut slug = String::new();
    let mut length = 0;
    let mut hash = 0i32;
    for unit in path.encode_utf16() {
        if length < MAX {
            let ch = u8::try_from(unit)
                .ok()
                .filter(u8::is_ascii_alphanumeric)
                .map_or('-', char::from);
            slug.push(ch);
        }
        length += 1;
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
    if length > MAX {
        let mut value = hash.unsigned_abs();
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit(value % 36, 36).expect("base 36 digit"));
            value /= 36;
            if value == 0 {
                break;
            }
        }
        slug.push('-');
        slug.extend(digits.into_iter().rev());
    }
    slug
}

/// Pi's slug keeps the path's own characters and wraps it in `--`.
pub fn pi_slug(cwd: &Path) -> String {
    let inner: String = cwd
        .display()
        .to_string()
        .chars()
        .map(|c| if c == '/' { '-' } else { c })
        .collect();
    format!("-{inner}--")
}

fn first_rows(file: &Path, limit: usize) -> Result<Vec<Value>> {
    let f = fs::File::open(file).map_err(|e| Error::io("open", file, e))?;
    let reader = BufReader::new(f);
    let mut rows = Vec::new();
    for line in reader.lines().take(limit) {
        let line = line.map_err(|e| Error::io("read", file, e))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(&line) {
            rows.push(value);
        }
    }
    Ok(rows)
}

/// How far a session must have gone to count as a lead. Copilot CLI writes
/// its workspace.yaml as a session opens and `events.jsonl` only at the
/// session's first turn: a start launched with no prompt stands at its
/// composer with no events file (Copilot CLI 1.0.112), and one that ended
/// before its first turn, a failed sign-in among them, leaves no events
/// file and `copilot --resume=<id>` on it exits 1. Every other harness's
/// session file reads the same under both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// Opened: the session a launch started, bound as it opens so its
    /// brief can be typed into it; a baseline is read the same way, so the
    /// set that appeared is told against a set of the same kind.
    Opened,
    /// Took its first turn: a session a resume can continue, and the one a
    /// reader holding no launch of its own names.
    Turned,
}

/// Read the identity a session file carries, or `None` when the file is not
/// a lead session for `cwd` (or any cwd when `cwd` is `None`) that has gone
/// as far as `written`.
pub fn identify(
    harness: Harness,
    file: &Path,
    cwd: Option<&Path>,
    written: Written,
) -> Result<Option<SessionRef>> {
    match harness {
        Harness::Claude => {
            if file.components().any(|c| c.as_os_str() == "subagents") {
                return Ok(None);
            }
            let rows = first_rows(file, 64)?;
            let id = rows
                .iter()
                .find_map(|r| r.get("sessionId").and_then(Value::as_str))
                .map(str::to_owned)
                .or_else(|| file.file_stem().and_then(|s| s.to_str()).map(str::to_owned));
            let row_cwd = rows.iter().find(|r| r.get("cwd").is_some()).and_then(|r| {
                if r.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                    None
                } else {
                    r.get("cwd").and_then(Value::as_str).map(PathBuf::from)
                }
            });
            let (Some(id), Some(row_cwd)) = (id, row_cwd) else {
                return Ok(None);
            };
            if cwd.is_some_and(|c| !same_directory(c, &row_cwd)) {
                return Ok(None);
            }
            Ok(Some(SessionRef {
                harness,
                id,
                file: file.to_path_buf(),
                cwd: row_cwd,
            }))
        }
        Harness::Codex => {
            let Some(meta) = codex_metadata(file)? else {
                return Ok(None);
            };
            if !meta.get("parent_thread_id").is_none_or(Value::is_null) {
                return Ok(None);
            }
            let source = meta.get("source");
            let lead_source = match source {
                None => true,
                Some(Value::String(s)) => s == "cli" || s == "vscode",
                Some(_) => false,
            };
            if !lead_source {
                return Ok(None);
            }
            let (Some(id), Some(row_cwd)) = (
                meta.get("id").and_then(Value::as_str),
                meta.get("cwd").and_then(Value::as_str),
            ) else {
                return Ok(None);
            };
            let row_cwd = PathBuf::from(row_cwd);
            if cwd.is_some_and(|c| c != row_cwd) {
                return Ok(None);
            }
            Ok(Some(SessionRef {
                harness,
                id: id.to_owned(),
                file: file.to_path_buf(),
                cwd: row_cwd,
            }))
        }
        Harness::Pi => {
            let rows = first_rows(file, 2)?;
            let Some(session) = rows
                .iter()
                .find(|r| r.get("type").and_then(Value::as_str) == Some("session"))
            else {
                return Ok(None);
            };
            let (Some(id), Some(row_cwd)) = (
                session.get("id").and_then(Value::as_str),
                session.get("cwd").and_then(Value::as_str),
            ) else {
                return Ok(None);
            };
            let row_cwd = PathBuf::from(row_cwd);
            if cwd.is_some_and(|c| c != row_cwd) {
                return Ok(None);
            }
            Ok(Some(SessionRef {
                harness,
                id: id.to_owned(),
                file: file.to_path_buf(),
                cwd: row_cwd,
            }))
        }
        Harness::Copilot => {
            // `file` is the session's workspace.yaml.
            let text = match fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(Error::io("read", file, e)),
            };
            let mut id = None;
            let mut row_cwd = None;
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("id: ") {
                    id = Some(v.trim().to_owned());
                } else if let Some(v) = line.strip_prefix("cwd: ") {
                    row_cwd = Some(PathBuf::from(v.trim()));
                }
            }
            let (Some(id), Some(row_cwd)) = (id, row_cwd) else {
                return Ok(None);
            };
            // A session with no event yet has not taken a turn; an events
            // file that cannot be read is no evidence of either.
            match written {
                Written::Opened => {}
                Written::Turned => {
                    let events = file.with_file_name("events.jsonl");
                    match fs::metadata(&events) {
                        Ok(meta) if meta.len() > 0 => {}
                        Ok(_) => return Ok(None),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                        Err(e) => return Err(Error::io("stat", &events, e)),
                    }
                }
            }
            if cwd.is_some_and(|c| c != row_cwd) {
                return Ok(None);
            }
            Ok(Some(SessionRef {
                harness,
                id,
                file: file.to_path_buf(),
                cwd: row_cwd,
            }))
        }
    }
}

/// The user turns a session file records, counted the way its harness
/// writes them (module doc). `file` is the session's own file, the one
/// [`SessionRef::file`] names: Copilot's workspace.yaml, whose events sit
/// beside it.
pub fn user_turns(harness: Harness, file: &Path) -> Result<usize> {
    Ok(user_texts_after(harness, file, 0)?.len())
}

/// Start of the latest lead Copilot prompt before the recorded Stop,
/// in epoch milliseconds, in `session`'s native store under `home`.
/// Copilot's `user.message` delivery is `idle` for a new turn and `queued`
/// when the next turn consumes a queued prompt. `steering` joins the
/// current turn. [userPromptSubmitted] carries the submitted prompt but
/// no delivery mode and can fire on a background-command completion.
/// The native row records delivery to the lead loop. The SDK's
/// [agent loop] emits `assistant.turn_start` for each model call. Older rows
/// without [delivery] supply no prompt boundary.
///
/// [userPromptSubmitted]: https://docs.github.com/en/copilot/reference/hooks-reference#userpromptsubmitted--userpromptsubmit
/// [agent loop]: https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/agent-loop
/// [delivery]: https://github.github.com/copilot-sdk-java/1.0.29-preview.9/apidocs/com.github.copilot.java/com/github/copilot/generated/UserMessageDelivery.html
pub fn copilot_turn_start_before(home: &Path, session: &str, stop_ms: u64) -> Reading<u64> {
    read_copilot_turn_event(home, session, |event, at| match event {
        CopilotTurnEvent::Prompt if at < stop_ms => Some(at),
        CopilotTurnEvent::Prompt | CopilotTurnEvent::TaskComplete => None,
    })
}

/// Whether the lead's current turn ended Autopilot with `task_complete`.
/// The [agentStop / Stop] hook documents only `end_turn` for
/// `stopReason` / `stop_reason`, so it cannot distinguish `task_complete`
/// from an ordinary turn end. Instead, read the persisted
/// [`session.task_complete`] event from the bound session's native
/// `events.jsonl` at or before the hook timestamp. A later delivered prompt
/// starts a new turn.
/// Older Stop payloads without a time take the latest such event.
///
/// [agentStop / Stop]: https://docs.github.com/en/copilot/reference/hooks-reference#agentstop--stop
/// [`session.task_complete`]: https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/agent-loop#sessiontask_complete
pub fn copilot_task_completed(home: &Path, session: &str, stop_ms: Option<u64>) -> Reading<bool> {
    read_copilot_turn_event(home, session, |event, at| {
        stop_ms
            .is_none_or(|stop| at <= stop)
            .then_some(match event {
                CopilotTurnEvent::Prompt => false,
                CopilotTurnEvent::TaskComplete => true,
            })
    })
}

fn read_copilot_turn_event<T>(
    home: &Path,
    session: &str,
    select: impl Fn(CopilotTurnEvent, u64) -> Option<T>,
) -> Reading<T> {
    if !crate::context::session_bound(session) {
        return Reading::Gone;
    }
    let file = match fixed_id_file(Harness::Copilot, home, Path::new(""), session) {
        Reading::Live(file) => file,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let events = file.with_file_name("events.jsonl");
    let unreadable = Reading::Unreadable {
        cause: "record-unreadable",
    };
    let select = |line: &str| {
        let (event, at) = copilot_turn_event(line)?;
        select(event, at)
    };
    match crate::context::copilot_event_from_tail(
        &events,
        crate::context::COPILOT_SESSION_FIRST,
        select,
    ) {
        Ok(Some(at)) => return Reading::Live(at),
        Ok(None) => {}
        Err(_) => return unreadable,
    }
    // The Stop can precede the tail, or follow a turn with many tool rows.
    // Stream the fallback so a long session does not require a full buffer.
    let mut latest = None;
    let read = read_session_lines(&events, |line| {
        if let Some(event) = select(line) {
            latest = Some(event);
        }
        false
    });
    if read.is_err() {
        return unreadable;
    }
    latest.map_or(Reading::Gone, Reading::Live)
}

enum CopilotTurnEvent {
    Prompt,
    TaskComplete,
}

fn copilot_turn_event(line: &str) -> Option<(CopilotTurnEvent, u64)> {
    if !line.contains("\"user.message\"") && !line.contains("\"session.task_complete\"") {
        return None;
    }
    let row: Value = serde_json::from_str(line).ok()?;
    if !lead_row(Harness::Copilot, &row) {
        return None;
    }
    let event = match row.get("type")?.as_str()? {
        "session.task_complete" => CopilotTurnEvent::TaskComplete,
        "user.message"
            if matches!(
                row.pointer("/data/delivery").and_then(Value::as_str),
                Some("idle" | "queued")
            ) =>
        {
            CopilotTurnEvent::Prompt
        }
        _ => return None,
    };
    let stamp = row
        .get("timestamp")?
        .as_str()?
        .parse::<jiff::Timestamp>()
        .ok()?;
    Some((event, u64::try_from(stamp.as_millisecond()).ok()?))
}

pub fn normalize_user_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

pub fn text_digest(text: &str) -> u32 {
    crate::record::cksum(normalize_user_text(text).as_bytes())
}

pub fn user_texts_after(harness: Harness, file: &Path, cursor: u64) -> Result<Vec<String>> {
    let mut turns = 0;
    let mut texts = Vec::new();
    read_session_rows(harness, file, |row| {
        if let Some(text) = user_text(harness, row) {
            turns += 1;
            if turns > cursor {
                texts.push(normalize_user_text(&text));
            }
        }
        false
    })?;
    Ok(texts)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BriefProgress {
    Missing,
    Delivered,
    Answered,
    Failed(Failure),
    Ended { reason: &'static str },
}

/// A reply belongs to the matched brief after the recorded cursor and
/// before the next user turn. Codex and Copilot name turns on some rows.
/// Hooks report completed turns and need not run on a provider refusal.
/// The Codex app-server read and history APIs expose stored state. They
/// do not subscribe to a turn on another TUI connection, and item
/// pagination requires a paginated store. The Copilot SDK's live events
/// are for its own managed session. Read each interactive CLI's bound
/// transcript in place, without launching or resuming a second session.
pub(crate) fn brief_progress(
    harness: Harness,
    file: &Path,
    cursor: u64,
    expected: &str,
) -> Result<BriefProgress> {
    let mut turns = 0;
    let mut matched = false;
    let turn_key = |row: &Value| match harness {
        Harness::Codex => row.pointer("/payload/turn_id").cloned(),
        Harness::Copilot => row.pointer("/data/interactionId").cloned(),
        Harness::Claude | Harness::Pi => None,
    };
    let mut turn = None;
    let mut progress = BriefProgress::Missing;
    read_session_rows(harness, file, |row| {
        if let Some(text) = user_text(harness, row) {
            turns += 1;
            if !lead_row(harness, row) {
                return false;
            }
            matched = turns > cursor && normalize_user_text(&text) == expected;
            if matched {
                progress = BriefProgress::Delivered;
                turn = turn_key(row);
            }
        } else if matched && lead_row(harness, row) {
            let event = turn_lifecycle(harness, row);
            // Raw Codex output has no turn id. A new task starts a new
            // turn even if its user item is still being written.
            if matches!(event, Some(TurnLifecycle::Started)) {
                matched = false;
                return false;
            }
            let row_turn = turn_key(row);
            if turn
                .as_ref()
                .zip(row_turn.as_ref())
                .is_some_and(|(brief, row)| brief != row)
            {
                return false;
            }
            match event {
                Some(TurnLifecycle::Ended(TerminalTurn::Completed(Some(failure)))) => {
                    progress = BriefProgress::Failed(failure);
                    return true;
                }
                Some(TurnLifecycle::Ended(end)) => {
                    let reason = if matches!(end, TerminalTurn::Aborted(_)) {
                        "turn-aborted"
                    } else {
                        "turn-ended-without-answer"
                    };
                    progress = BriefProgress::Ended { reason };
                    return true;
                }
                Some(TurnLifecycle::Retrying) => return false,
                Some(TurnLifecycle::Started) | None => {}
            }
            if model_answer(harness, row) {
                progress = BriefProgress::Answered;
                return true;
            }
        }
        false
    })?;
    Ok(progress)
}

fn read_session_rows(
    harness: Harness,
    file: &Path,
    mut stop_after: impl FnMut(&Value) -> bool,
) -> Result<()> {
    let rows_file = match harness {
        Harness::Copilot => file.with_file_name("events.jsonl"),
        Harness::Claude | Harness::Codex | Harness::Pi => file.to_path_buf(),
    };
    read_session_lines(&rows_file, |line| {
        serde_json::from_str::<Value>(line).is_ok_and(|row| stop_after(&row))
    })
}

fn read_session_lines(file: &Path, mut stop_after: impl FnMut(&str) -> bool) -> Result<()> {
    let f = match fs::File::open(file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io("open", file, e)),
    };
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| Error::io("read", file, e))?;
        if stop_after(&line) {
            break;
        }
    }
    Ok(())
}

/// Text from Claude and Pi message rows and Copilot's `assistant.message`
/// is recorded alongside the user rows in the native format probes below.
/// Codex rust-v0.172.0 `rollout/src/policy.rs` persists `AgentMessage`
/// items in paginated history and `agent_message` events in legacy history.
/// `protocol/src/items.rs` gives the stored paginated tag `Text`.
fn model_answer(harness: Harness, row: &Value) -> bool {
    let text_is_present = |value, tag| {
        content_texts(value, tag)
            .iter()
            .any(|text| !text.trim().is_empty())
    };
    let kind = row.get("type").and_then(Value::as_str);
    // Claude can write a synthetic API error with the shape of a reply.
    // Pi, Codex and Copilot failures are read first by the caller.
    if harness == Harness::Claude
        && row.pointer("/message/model").and_then(Value::as_str) == Some("<synthetic>")
    {
        return false;
    }
    let text = match harness {
        Harness::Claude | Harness::Pi => {
            kind == Some(if harness == Harness::Claude {
                "assistant"
            } else {
                "message"
            }) && row.pointer("/message/role").and_then(Value::as_str) == Some("assistant")
                && text_is_present(row.pointer("/message/content"), "text")
        }
        Harness::Codex => match (kind, row.pointer("/payload/type").and_then(Value::as_str)) {
            (Some("event_msg"), Some("item_completed")) => {
                row.pointer("/payload/item/type").and_then(Value::as_str) == Some("AgentMessage")
                    && text_is_present(row.pointer("/payload/item/content"), "Text")
            }
            (Some("event_msg"), Some("agent_message")) => {
                text_is_present(row.pointer("/payload/message"), "text")
            }
            (Some("response_item"), Some("message")) => {
                row.pointer("/payload/role").and_then(Value::as_str) == Some("assistant")
                    && text_is_present(row.pointer("/payload/content"), "output_text")
            }
            _ => false,
        },
        Harness::Copilot => {
            kind == Some("assistant.message")
                && text_is_present(row.pointer("/data/content"), "text")
        }
    };
    text || entries(harness, row)
        .into_iter()
        .any(|entry| matches!(entry, Entry::Call { id, .. } if !id.is_empty()))
}

/// A turn a harness's own session record ends on a failure: its typed
/// word, its HTTP status where the record gives one, its text and the epoch
/// second the record wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub error: Option<String>,
    pub status: Option<u16>,
    pub message: String,
    pub at: Option<u64>,
}

/// The last turn's terminal row, with its epoch second if recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    pub at: Option<u64>,
    /// The one-based line in the bound record, including non-turn rows.
    pub position: usize,
    outcome: TerminalTurn,
}

impl TurnEnd {
    /// The record's error word, including one carried by an interruption.
    pub fn into_error(self) -> Option<String> {
        let failure = match self.outcome {
            TerminalTurn::Completed(failure) | TerminalTurn::Aborted(failure) => failure,
        };
        failure.and_then(|failure| failure.error)
    }
}

/// The failure of the latest turn, if it ended on one. The controller
/// treats other endings and an open turn alike.
pub fn last_failure(harness: Harness, file: &Path) -> Reading<Option<Failure>> {
    last_turn_end(harness, file).map(|end| {
        end.and_then(|end| match end.outcome {
            TerminalTurn::Completed(failure) => failure,
            TerminalTurn::Aborted(_) => None,
        })
    })
}

/// How the last turn in a Codex rollout or a Copilot `events.jsonl` ended.
/// `Live(None)` means no terminal row for the latest turn. `file` names a
/// Copilot session by any file in its directory, as [`user_texts_after`] takes
/// it. Succession reads scoped failure evidence through [`brief_progress`].
///
/// - Codex: an `event_msg` `task_complete` or `turn_aborted` closes the turn.
///   Either row's optional error carries `codex_error_info` and
///   `message`. A `task_started` opens the next turn.
/// - Copilot CLI: a `session.error` with `errorType`, `statusCode` and
///   `message`, written after the failed turn's `assistant.turn_end`; a
///   `user.message` opens the next turn.
pub fn last_turn_end(harness: Harness, file: &Path) -> Reading<Option<TurnEnd>> {
    let (rows_file, marks): (PathBuf, &[&str]) = match harness {
        Harness::Codex => (
            file.to_path_buf(),
            &["\"task_started\"", "\"task_complete\"", "\"turn_aborted\""],
        ),
        Harness::Copilot => (
            file.with_file_name("events.jsonl"),
            &["\"user.message\"", "\"session.error\""],
        ),
        Harness::Claude | Harness::Pi => {
            return Reading::Unreadable {
                cause: "record-no-failure-rows",
            };
        }
    };
    let f = match fs::File::open(&rows_file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Reading::Gone,
        Err(_) => {
            return Reading::Unreadable {
                cause: "record-unreadable",
            };
        }
    };
    let mut last = None;
    for (index, line) in BufReader::new(f).lines().enumerate() {
        let Ok(line) = line else {
            return Reading::Unreadable {
                cause: "record-unreadable",
            };
        };
        // Only a turn's opening and closing rows decide; the rest of a long
        // rollout is never parsed.
        if !marks.iter().any(|mark| line.contains(mark)) {
            continue;
        }
        // A row the harness is still writing is a partial line.
        let Ok(row) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // A subagent's turn is not the lead's: its failure is no stop of the
        // session, and its prompt opens no lead turn.
        if !lead_row(harness, &row) {
            continue;
        }
        match turn_lifecycle(harness, &row) {
            Some(TurnLifecycle::Ended(outcome)) => {
                let failure = match &outcome {
                    TerminalTurn::Completed(failure) | TerminalTurn::Aborted(failure) => failure,
                };
                let at = failure.as_ref().map_or_else(|| row_epoch(&row), |f| f.at);
                last = Some(TurnEnd {
                    at,
                    position: index + 1,
                    outcome,
                });
            }
            Some(TurnLifecycle::Started) => last = None,
            Some(TurnLifecycle::Retrying) | None => {}
        }
    }
    Reading::Live(last)
}

/// The word of a Codex `codex_error_info`: a unit variant is its name, a
/// variant that carries data, such as `{"http_connection_failed":
/// {"http_status_code": 502}}`, is an object with that name as its one key.
fn codex_error_word(info: Option<&Value>) -> Option<String> {
    match info? {
        Value::String(word) => Some(word.clone()),
        Value::Object(map) if map.len() == 1 => map.keys().next().cloned(),
        Value::Object(_) | Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            None
        }
    }
}

enum TurnLifecycle {
    Started,
    Ended(TerminalTurn),
    Retrying,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TerminalTurn {
    Completed(Option<Failure>),
    Aborted(Option<Failure>),
}

fn row_epoch(row: &Value) -> Option<u64> {
    row.get("timestamp")
        .and_then(Value::as_str)
        .and_then(|stamp| stamp.parse::<jiff::Timestamp>().ok())
        .and_then(|stamp| u64::try_from(stamp.as_second()).ok())
}

fn turn_lifecycle(harness: Harness, row: &Value) -> Option<TurnLifecycle> {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    match harness {
        Harness::Codex => {
            if row.get("type")?.as_str()? != "event_msg" {
                return None;
            }
            let payload = row.get("payload")?;
            let failure = || {
                payload
                    .get("error")
                    .filter(|error| !error.is_null())
                    .map(|error| Failure {
                        error: codex_error_word(error.get("codex_error_info")),
                        status: None,
                        message: text(error.get("message")).unwrap_or_default(),
                        at: row_epoch(row),
                    })
            };
            match payload.get("type")?.as_str()? {
                "task_started" => Some(TurnLifecycle::Started),
                // Codex 0.172.0 flushes this terminal event after regular
                // items (core/src/tasks/mod.rs and rollout/src/policy.rs).
                "turn_aborted" => Some(TurnLifecycle::Ended(TerminalTurn::Aborted(failure()))),
                "task_complete" => Some(TurnLifecycle::Ended(TerminalTurn::Completed(failure()))),
                _ => None,
            }
        }
        Harness::Copilot => match row.get("type")?.as_str()? {
            "user.message" => Some(TurnLifecycle::Started),
            "session.error" => {
                let data = row.get("data")?;
                Some(TurnLifecycle::Ended(TerminalTurn::Completed(Some(
                    Failure {
                        error: text(data.get("errorType")),
                        status: data
                            .get("statusCode")
                            .and_then(Value::as_u64)
                            .and_then(|code| u16::try_from(code).ok()),
                        message: text(data.get("message")).unwrap_or_default(),
                        at: row_epoch(row),
                    },
                ))))
            }
            _ => None,
        },
        Harness::Pi => {
            if row.get("type")?.as_str()? != "message"
                || row.pointer("/message/role")?.as_str()? != "assistant"
            {
                return None;
            }
            let error = row.pointer("/message/stopReason")?.as_str()?;
            let message = text(row.pointer("/message/errorMessage")).unwrap_or_default();
            match error {
                "aborted" => Some(TurnLifecycle::Ended(TerminalTurn::Aborted(None))),
                // Pi 1.7.0's agent-session.ts can retry a provider error
                // after writing it to the transcript.
                // The released auth fixture is terminal; a provider error
                // can still be followed by the model's answer.
                "error" if crate::stop::pi_wall(&message).is_some() => Some(TurnLifecycle::Ended(
                    TerminalTurn::Completed(Some(Failure {
                        error: Some(error.to_owned()),
                        message,
                        status: None,
                        at: row_epoch(row),
                    })),
                )),
                "error" => Some(TurnLifecycle::Retrying),
                _ => None,
            }
        }
        Harness::Claude => (row.get("type").and_then(Value::as_str) == Some("assistant")
            && row.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true))
        .then(|| {
            TurnLifecycle::Ended(TerminalTurn::Completed(Some(Failure {
                error: text(row.get("error")),
                message: content_text(row.pointer("/message/content"), "text"),
                status: None,
                at: row_epoch(row),
            })))
        }),
    }
}

fn user_text(harness: Harness, row: &Value) -> Option<String> {
    let kind = row.get("type").and_then(Value::as_str);
    match harness {
        Harness::Claude => {
            if kind != Some("user")
                || row.get("isSidechain").and_then(Value::as_bool) == Some(true)
                || claude_meta(row)
            {
                return None;
            }
            row.get("message")?
                .get("content")?
                .as_str()
                .map(claude_user_text)
        }
        Harness::Codex => {
            let payload = row.get("payload")?;
            if kind == Some("event_msg") && payload.get("type")?.as_str()? == "user_message" {
                return payload.get("message")?.as_str().map(str::to_owned);
            }
            let item = payload.get("item")?;
            if kind != Some("event_msg")
                || payload.get("type")?.as_str()? != "item_completed"
                || item.get("type")?.as_str()? != "UserMessage"
            {
                return None;
            }
            text_parts(item.get("content")?)
        }
        Harness::Copilot => {
            if kind != Some("user.message") {
                return None;
            }
            row.get("data")?.get("content")?.as_str().map(str::to_owned)
        }
        Harness::Pi => {
            let message = row.get("message")?;
            if kind != Some("message") || message.get("role")?.as_str()? != "user" {
                return None;
            }
            text_parts(message.get("content")?).map(|text| pi_user_text(&text))
        }
    }
}

/// The text a Pi user row records, as typed. Pi 1.7.0 expands a typed
/// `/skill:<name> <args>` before it persists the turn
/// (`dist/core/agent-session.js`, `_expandSkillCommand`): the skill's block,
/// `<skill name="<name>" location="<file>">` through `</skill>`, then a
/// blank line and the trimmed arguments where any were typed. That record
/// reads back as the command; any other text is kept as written.
fn pi_user_text(text: &str) -> String {
    let skill = || {
        let name = text.strip_prefix("<skill name=\"")?.split_once('"')?.0;
        if name.is_empty() || name.contains('\n') {
            return None;
        }
        let (block, args) = text.rsplit_once("\n</skill>")?;
        if !block.contains("\">\nReferences are relative to ") {
            return None;
        }
        if args.is_empty() {
            return Some(format!("/skill:{name}"));
        }
        let args = args.strip_prefix("\n\n")?;
        Some(format!("/skill:{name} {args}"))
    };
    skill().unwrap_or_else(|| text.to_owned())
}

/// Whether Claude Code marks a `user` row `isMeta`: text it added, such as
/// a Stop hook's reply (`Stop hook feedback:`, the row dev-stop-check
/// reads), which no one typed.
fn claude_meta(row: &Value) -> bool {
    row.get("isMeta").and_then(Value::as_bool) == Some(true)
}

fn claude_user_text(text: &str) -> String {
    if let Some(command) = claude_command_text(text) {
        return command;
    }
    let mut remaining = text;
    let mut unwrapped = String::new();
    while let Some(start) = remaining.find("<pasted_content") {
        let Some((id, body)) = remaining[start..]
            .strip_prefix("<pasted_content id=\"")
            .and_then(|tag| tag.split_once("\">\n"))
        else {
            return text.to_owned();
        };
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return text.to_owned();
        }
        let closing = format!("\n</pasted_content id=\"{id}\">");
        let Some((inner, after)) = body.split_once(&closing) else {
            return text.to_owned();
        };
        let before = &remaining[..start];
        unwrapped.push_str(before.strip_suffix("\n\n").unwrap_or(before));
        unwrapped.push_str(inner);
        remaining = after.strip_prefix('\n').unwrap_or(after);
    }
    unwrapped.push_str(remaining);
    unwrapped
}

/// The slash command a row records as typed, `/name args`. Claude Code
/// (2.1.325, its command record) writes a typed command as three tags
/// joined by a newline: `command-message` holding the name,
/// `command-name` holding `/` and the name, and `command-args` holding the
/// arguments, absent where it took none. Only a row that is that record
/// whole reads as the command; any other text is `None`.
fn claude_command_text(text: &str) -> Option<String> {
    let rest = text.strip_prefix("<command-message>")?;
    let (name, rest) = rest.split_once("</command-message>\n<command-name>/")?;
    if name.is_empty() {
        return None;
    }
    let rest = rest.strip_prefix(name)?.strip_prefix("</command-name>")?;
    if rest.is_empty() {
        return Some(format!("/{name}"));
    }
    let args = rest
        .strip_prefix("\n<command-args>")?
        .strip_suffix("</command-args>")?;
    Some(format!("/{name} {args}"))
}

fn text_parts(content: &Value) -> Option<String> {
    let parts: Vec<_> = content
        .as_array()?
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// What one row of a session's file adds to the model's context, as the
/// row's harness records it. A row adds what its harness sends on, never
/// what only its interface shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A user turn, the one [`user_turns`] counts, with the turn's native
    /// id where the row carries one. Its bytes are the text the row
    /// records, not the text [`user_text`] reads from it.
    Turn { id: Option<String>, bytes: u64 },
    /// Text the harness added to the context beside a turn or a result:
    /// each text block of a Claude Code `user` row that is not a turn,
    /// such as a skill body a slash command expands to, marked `isMeta`
    /// (measured on Claude Code 2.1.330).
    Text { bytes: u64 },
    /// Text that enters the context and belongs to no item beside it, with
    /// its bytes: a Pi `custom_message`, an extension's message, which
    /// reaches the model as a steer, as a follow-up, or with the next
    /// request where it was appended between them (`triggerTurn: false`);
    /// and a Claude Code `user` row of string content marked `isMeta`, such
    /// as a Stop hook's reply.
    Foreign { bytes: u64 },
    /// A tool call the model made.
    Call { id: String, action: Action },
    /// A tool result sent back: its bytes, `None` where the text it added
    /// is not the row's; the tokens the harness counted for it where it
    /// counts them; the name of what it loaded where the harness names
    /// that only on the result (a Copilot skill); and, where the record
    /// marks the call failed, how its result shows that.
    Result {
        call: String,
        bytes: Option<u64>,
        tokens: Option<u64>,
        loaded: Option<String>,
        failed: Option<Failed>,
    },
}

/// What a failed call's result shows of the failure. A harness marks a
/// call failed where its shell exited nonzero, and also where the shell
/// never ran, such as a hook's block or the user's refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// The result shows the shell ran to its own exit status: the text
    /// the result sent, each part on its own line. Claude Code 2.1.332
    /// writes the note of a timeout or an output check that killed the
    /// shell into the result only where its shell runner keeps the output
    /// in a file, so a shell it killed with no such file reads as exited.
    Exited(String),
    /// The result shows no exit status the shell reached itself.
    Unshown,
}

/// The second line of a Claude Code 2.1.332 shell error that shows its
/// shell was cut short: the interrupt line the error adds where an abort
/// stopped the shell, and the note the shell runner opens the output with
/// where its timeout or an output check killed the shell.
fn claude_cut_short(text: &str) -> bool {
    text.lines().nth(1).is_some_and(|line| {
        line == "[Request interrupted by user for tool use]"
            || line.starts_with("Command timed out after ")
            || line.starts_with("Command killed: ")
    })
}

/// What a failed result's `text` shows: [`Failed::Exited`] where its
/// `line` is `prefix` and a whole number.
fn exit_shown(text: String, line: fn(&str) -> Option<&str>, prefix: &str) -> Failed {
    let exited = line(&text)
        .and_then(|line| line.strip_prefix(prefix))
        .is_some_and(|code| !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()));
    if exited {
        Failed::Exited(text)
    } else {
        Failed::Unshown
    }
}

/// What a tool call does, in the terms its harness's own tools are named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A file read: the path the call names.
    Read(String),
    /// A shell command's text.
    Shell(String),
    /// A skill load, with the skill's name where the call names it.
    Skill(Option<String>),
    Other,
}

/// Whether `row` is the lead session's own: a Claude Code sidechain row and
/// a Copilot row carrying a sub-agent's `agentId` (Copilot SDK
/// `session-events.ts`: absent for the root agent) are another agent's.
pub fn lead_row(harness: Harness, row: &Value) -> bool {
    match harness {
        Harness::Claude => row.get("isSidechain").and_then(Value::as_bool) != Some(true),
        Harness::Copilot => row
            .get("agentId")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty),
        Harness::Codex | Harness::Pi => true,
    }
}

/// A Pi entry's own id and its parent's, by which Pi's file holds a tree
/// (Pi 1.6.0's session format documentation): `None` for the header and on
/// every other harness, whose rows a reader takes in file order.
pub fn tree_link(harness: Harness, row: &Value) -> Option<(&str, Option<&str>)> {
    if harness != Harness::Pi || row.get("type").and_then(Value::as_str) == Some("session") {
        return None;
    }
    let id = row.get("id")?.as_str()?;
    Some((id, row.get("parentId").and_then(Value::as_str)))
}

/// What `row` adds to the context, each harness's rows as its own record
/// writes them:
///
/// - Claude Code (2.1.330, a recorded transcript): a turn's `promptId`;
///   an assistant message's `tool_use` blocks, `Read` naming `file_path`,
///   `Bash` `command` and `Skill` `skill`; a `user` row's `tool_result`
///   blocks, by `tool_use_id`, failed where `is_error`, and its text
///   blocks; a `user` row of string content marked `isMeta`, as no item's
///   text. A failed result whose first line is `Exit code N` is a shell's
///   that ran (2.1.332's shell error text, and a recorded transcript),
///   except where its second line shows the shell was cut short
///   ([`claude_cut_short`]); a hook's block (`PreToolUse:Bash hook
///   error:`, recorded) and a refusal (`The user doesn't want to proceed`,
///   2.1.332) show no exit status.
/// - Codex (rust-v0.171.0, `codex-rs/protocol/src/{models,items,protocol}.rs`
///   and `core/src/tools/handlers/shell_spec.rs`): a turn's `turn_id`; a
///   `function_call` or `custom_tool_call` by `call_id`, the shell being
///   `exec_command` with its JSON `arguments`' `cmd`; its output by
///   `call_id`, a string or `input_text` items.
/// - Copilot CLI (Copilot SDK `session-events.ts`, the CLI's reference
///   tool table, a recorded 1.0.112 log, and the tool-call classifier in
///   1.0.114's `cli-main.js`): a `user.message`'s `interactionId`; a
///   `tool.execution_start` by `toolCallId`, `bash` naming
///   `arguments.command`, `view` (and `str_replace_editor` whose
///   `command` is `view`) `arguments.path`, and `skill` its skill only on
///   the result's `toolTelemetry.restrictedProperties.skillName`; a
///   `tool.execution_complete`'s `result.content`, or a failure's
///   `error.message`, failed where it carries `error`, read as showing no
///   exit status, since the recorded failure's message is blanked. A
///   skill's result is not its body: the log records `skillContentLength`
///   30809 beside `result_token_count` 27, so the body reaches the context
///   apart from the result, and the result counts neither its bytes nor
///   its tokens.
/// - Pi (Pi 1.6.0's session format and message type documentation):
///   a turn's entry `id`; an assistant message's `toolCall` blocks,
///   `read` naming `path` and `bash` `command`; a `toolResult` message's
///   text by `toolCallId`, failed where `isError`; a `custom_message`'s
///   text, as no item's. A shell that exited nonzero closes its result
///   with `Command exited with code N`, and one that timed out or was
///   aborted with another status line (Pi 1.1.0 and 1.6.1,
///   `dist/core/tools/bash.js`).
pub fn entries(harness: Harness, row: &Value) -> Vec<Entry> {
    fn text(value: Option<&Value>) -> &str {
        value.and_then(Value::as_str).unwrap_or_default()
    }
    let turn = |id: Option<&Value>| {
        user_text(harness, row).map(|_| Entry::Turn {
            id: id.and_then(Value::as_str).map(str::to_owned),
            bytes: turn_bytes(harness, row),
        })
    };
    let kind = text(row.get("type"));
    match harness {
        Harness::Claude => {
            if let Some(turn) = turn(row.get("promptId")) {
                return vec![turn];
            }
            let content = row.get("message").and_then(|m| m.get("content"));
            if kind == "user"
                && claude_meta(row)
                && let Some(Value::String(said)) = content
            {
                return vec![Entry::Foreign {
                    bytes: said.len() as u64,
                }];
            }
            let Some(Value::Array(blocks)) = content else {
                return Vec::new();
            };
            let mut found = Vec::new();
            for block in blocks {
                match (kind, text(block.get("type"))) {
                    ("assistant", "tool_use") => {
                        let input = |key: &str| text(block.get("input").and_then(|i| i.get(key)));
                        let action = match text(block.get("name")) {
                            "Read" => Action::Read(input("file_path").to_owned()),
                            "Bash" => Action::Shell(input("command").to_owned()),
                            "Skill" => Action::Skill(
                                Some(input("skill"))
                                    .filter(|n| !n.is_empty())
                                    .map(str::to_owned),
                            ),
                            _ => Action::Other,
                        };
                        found.push(Entry::Call {
                            id: text(block.get("id")).to_owned(),
                            action,
                        });
                    }
                    ("user", "tool_result") => found.push(Entry::Result {
                        call: text(block.get("tool_use_id")).to_owned(),
                        bytes: Some(text_bytes(block.get("content"), "text")),
                        tokens: None,
                        loaded: None,
                        failed: (block.get("is_error").and_then(Value::as_bool) == Some(true))
                            .then(|| {
                                match exit_shown(
                                    content_text(block.get("content"), "text"),
                                    |text| text.lines().next(),
                                    "Exit code ",
                                ) {
                                    Failed::Exited(text) if claude_cut_short(&text) => {
                                        Failed::Unshown
                                    }
                                    shown => shown,
                                }
                            }),
                    }),
                    ("user", "text") => found.push(Entry::Text {
                        bytes: text(block.get("text")).len() as u64,
                    }),
                    _ => {}
                }
            }
            found
        }
        Harness::Codex => {
            let payload = row.get("payload");
            // Load accounting measures completed items. The native legacy
            // user event is also read when confirming a takeover brief.
            if let Some(turn) = payload
                .filter(|p| text(p.get("type")) == "item_completed")
                .and_then(|p| turn(p.get("turn_id")))
            {
                return vec![turn];
            }
            let Some(payload) = payload.filter(|_| kind == "response_item") else {
                return Vec::new();
            };
            let call = text(payload.get("call_id")).to_owned();
            match text(payload.get("type")) {
                "function_call" | "custom_tool_call" => {
                    let action = match text(payload.get("name")) {
                        "exec_command" => {
                            serde_json::from_str::<Value>(text(payload.get("arguments")))
                                .ok()
                                .and_then(|args| args.get("cmd")?.as_str().map(str::to_owned))
                                .map_or(Action::Other, Action::Shell)
                        }
                        _ => Action::Other,
                    };
                    vec![Entry::Call { id: call, action }]
                }
                "function_call_output" | "custom_tool_call_output" => vec![Entry::Result {
                    call,
                    bytes: Some(text_bytes(payload.get("output"), "input_text")),
                    tokens: None,
                    loaded: None,
                    failed: None,
                }],
                _ => Vec::new(),
            }
        }
        Harness::Copilot => {
            let data = row.get("data");
            let field = |key: &str| data.and_then(|d| d.get(key));
            if let Some(turn) = turn(field("interactionId")) {
                return vec![turn];
            }
            let call = text(field("toolCallId")).to_owned();
            match kind {
                "tool.execution_start" => {
                    let argument = |key: &str| text(field("arguments").and_then(|a| a.get(key)));
                    let action = match text(field("toolName")) {
                        "bash" => Action::Shell(argument("command").to_owned()),
                        "view" => Action::Read(argument("path").to_owned()),
                        "str_replace_editor" if argument("command") == "view" => {
                            Action::Read(argument("path").to_owned())
                        }
                        "skill" => Action::Skill(None),
                        _ => Action::Other,
                    };
                    vec![Entry::Call { id: call, action }]
                }
                "tool.execution_complete" => {
                    let sent = match field("result") {
                        Some(result) => result.get("content"),
                        None => field("error").and_then(|e| e.get("message")),
                    };
                    let failed = field("error")
                        .is_some_and(|error| !error.is_null())
                        .then_some(Failed::Unshown);
                    let loaded = field("toolTelemetry")
                        .and_then(|t| t.get("restrictedProperties"))
                        .and_then(|p| p.get("skillName"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let (bytes, tokens) = match loaded {
                        Some(_) => (None, None),
                        None => (
                            Some(text(sent).len() as u64),
                            row.as_object()
                                .and_then(crate::context::copilot_result_tokens),
                        ),
                    };
                    vec![Entry::Result {
                        call,
                        bytes,
                        tokens,
                        loaded,
                        failed,
                    }]
                }
                _ => Vec::new(),
            }
        }
        Harness::Pi => {
            if let Some(turn) = turn(row.get("id")) {
                return vec![turn];
            }
            if kind == "custom_message" {
                return vec![Entry::Foreign {
                    bytes: text_bytes(row.get("content"), "text"),
                }];
            }
            let Some(message) = row.get("message").filter(|_| kind == "message") else {
                return Vec::new();
            };
            match text(message.get("role")) {
                "assistant" => message
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|block| text(block.get("type")) == "toolCall")
                    .map(|block| {
                        let argument =
                            |key: &str| text(block.get("arguments").and_then(|a| a.get(key)));
                        let action = match text(block.get("name")) {
                            "read" => Action::Read(argument("path").to_owned()),
                            "bash" => Action::Shell(argument("command").to_owned()),
                            _ => Action::Other,
                        };
                        Entry::Call {
                            id: text(block.get("id")).to_owned(),
                            action,
                        }
                    })
                    .collect(),
                "toolResult" => vec![Entry::Result {
                    call: text(message.get("toolCallId")).to_owned(),
                    bytes: Some(text_bytes(message.get("content"), "text")),
                    tokens: None,
                    loaded: None,
                    failed: (message.get("isError").and_then(Value::as_bool) == Some(true)).then(
                        || {
                            exit_shown(
                                content_text(message.get("content"), "text"),
                                |text| text.lines().next_back(),
                                "Command exited with code ",
                            )
                        },
                    ),
                }],
                _ => Vec::new(),
            }
        }
    }
}

/// The bytes a user turn's row records for the model: the content before
/// [`user_text`] rewrites a Claude Code command record or unwraps pasted
/// content, and on Copilot CLI the `transformedContent` the CLI sent, its
/// augmentations included (the CLI's `schemas/session-events.schema.json`,
/// 1.0.114), where the row carries it.
fn turn_bytes(harness: Harness, row: &Value) -> u64 {
    let content = match harness {
        Harness::Claude | Harness::Pi => row.get("message").and_then(|m| m.get("content")),
        Harness::Codex => row
            .get("payload")
            .and_then(|p| p.get("item"))
            .and_then(|i| i.get("content")),
        Harness::Copilot => {
            let data = row.get("data");
            data.and_then(|d| d.get("transformedContent"))
                .filter(|sent| sent.is_string())
                .or_else(|| data.and_then(|d| d.get("content")))
        }
    };
    text_bytes(content, "text")
}

/// The texts of a content value: a string whole, or the `text` of each part
/// of type `part` in an array; anything else, an image among them, holds
/// none.
fn content_texts<'a>(content: Option<&'a Value>, part: &str) -> Vec<&'a str> {
    match content {
        Some(Value::String(text)) => vec![text],
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some(part))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    }
}

/// The bytes of a content value's [`content_texts`].
fn text_bytes(content: Option<&Value>, part: &str) -> u64 {
    content_texts(content, part)
        .iter()
        .map(|text| text.len() as u64)
        .sum()
}

/// A content value's [`content_texts`], each on its own line.
fn content_text(content: Option<&Value>, part: &str) -> String {
    content_texts(content, part).join("\n")
}

/// The metadata row is shared with lead identification; activity also reads
/// subagent rows, even when their cwd or rollout date differs from the lead.
fn codex_metadata(file: &Path) -> Result<Option<Value>> {
    Ok(first_rows(file, 4)?
        .into_iter()
        .find(|r| r.get("type").and_then(Value::as_str) == Some("session_meta"))
        .and_then(|mut r| r.get_mut("payload").map(Value::take)))
}

/// The last write across the bound transcript and its subagents. The
/// session-file reply serves hosted lane status; incomplete ancestry or an
/// unmeasured harness has no activity reading.
pub fn last_activity(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    id: &str,
    file: &Path,
) -> Option<u64> {
    let newest = match harness {
        Harness::Claude => {
            let mut newest = fs::metadata(file).ok()?.modified().ok()?;
            let subagents = file.with_extension("").join("subagents");
            match listed(&subagents) {
                Reading::Gone => {}
                Reading::Live(paths) => {
                    newest = claude_activity(paths, newest)?;
                }
                Reading::Unreadable { .. } => return None,
            }
            newest
        }
        Harness::Codex => codex_activity(home, cwd, id, file)?,
        Harness::Pi | Harness::Copilot => return None,
    };
    Some(
        newest
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

// Claude's lead owns the subagents directory beside its transcript. Only
// transcript files count; sidecar metadata and sibling sessions do not.
fn claude_activity(mut paths: Vec<PathBuf>, mut newest: SystemTime) -> Option<SystemTime> {
    while let Some(path) = paths.pop() {
        let meta = fs::symlink_metadata(&path).ok()?;
        if meta.is_dir() {
            match listed(&path) {
                Reading::Live(mut children) => paths.append(&mut children),
                Reading::Gone | Reading::Unreadable { .. } => return None,
            }
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("agent-") && n.ends_with(".jsonl"))
        {
            if !meta.is_file() {
                return None;
            }
            newest = newest.max(meta.modified().ok()?);
        } else if meta.is_symlink() {
            // A directory alias could hide transcripts outside the bound tree.
            return None;
        }
    }
    Some(newest)
}

fn codex_activity(home: &Path, cwd: &Path, id: &str, file: &Path) -> Option<SystemTime> {
    use std::collections::{HashMap, HashSet};

    let Reading::Live(files) = candidates(Harness::Codex, home, cwd) else {
        return None;
    };
    let mut children = HashMap::<String, Vec<(String, SystemTime)>>::new();
    let mut ids = HashSet::new();
    let mut root_time = None;
    for candidate in files {
        let meta = codex_metadata(&candidate.path).ok()??;
        let thread = meta.get("id")?.as_str()?.to_owned();
        if thread.is_empty() || !ids.insert(thread.clone()) {
            return None;
        }
        let source = meta.get("source");
        let parent = match meta.get("parent_thread_id") {
            Some(Value::String(parent)) if !parent.is_empty() => Some(parent),
            Some(Value::Null) if source.is_none_or(Value::is_string) => None,
            None if source.is_some_and(Value::is_string) => None,
            _ => return None,
        };
        if thread == id {
            if candidate.path != file
                || parent.is_some()
                || meta.get("cwd")?.as_str()? != cwd.to_str()?
            {
                return None;
            }
            root_time = Some(candidate.modified);
        }
        if let Some(parent) = parent {
            children
                .entry(parent.clone())
                .or_default()
                .push((thread, candidate.modified));
        }
    }
    let mut newest = root_time?;
    let mut pending = vec![id.to_owned()];
    while let Some(parent) = pending.pop() {
        for (child, modified) in children.remove(&parent).unwrap_or_default() {
            newest = newest.max(modified);
            pending.push(child);
        }
    }
    Some(newest)
}

/// A session file a store lists for a cwd, with the modification time read
/// beside it, so the floor a launch binds above costs no second read.
struct Candidate {
    path: PathBuf,
    modified: SystemTime,
}

const STORE_UNREADABLE: Unreadable = Unreadable {
    cause: "session-store-unreadable",
};
const FILE_UNREADABLE: Unreadable = Unreadable {
    cause: "session-file-unreadable",
};
const MTIME_UNREADABLE: Unreadable = Unreadable {
    cause: "session-mtime-unreadable",
};

/// The entries of `dir`, every one read: a listing or an entry that fails
/// is `Unreadable`, since a candidate dropped is a session that may be
/// bound to its neighbour. `Gone` is a directory that does
/// not exist.
fn listed(dir: &Path) -> Reading<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Reading::Gone,
        Err(_) => {
            return Reading::Unreadable {
                cause: STORE_UNREADABLE.cause,
            };
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(_) => {
                return Reading::Unreadable {
                    cause: STORE_UNREADABLE.cause,
                };
            }
        }
    }
    Reading::Live(paths)
}

/// `path` as a candidate where it is a regular file, read once for its
/// kind and its modification time; `None` for a directory or anything
/// else that is no session file.
fn candidate(path: PathBuf) -> std::result::Result<Option<Candidate>, Unreadable> {
    let meta = fs::metadata(&path).map_err(|_| STORE_UNREADABLE)?;
    if !meta.is_file() {
        return Ok(None);
    }
    let modified = meta.modified().map_err(|_| MTIME_UNREADABLE)?;
    Ok(Some(Candidate { path, modified }))
}

/// Every file under `dir` to `depth` directories down, every listing and
/// every entry read; the Codex store is `sessions/YYYY/MM/DD/`.
fn walk(dir: &Path, out: &mut Vec<Candidate>, depth: usize) -> std::result::Result<(), Unreadable> {
    let paths = match listed(dir) {
        Reading::Live(paths) => paths,
        // A directory the listing named and then could not enter is a
        // store changing under the read, not an empty one.
        Reading::Gone => return Err(STORE_UNREADABLE),
        Reading::Unreadable { cause } => return Err(Unreadable { cause }),
    };
    for path in paths {
        let meta = fs::metadata(&path).map_err(|_| STORE_UNREADABLE)?;
        if meta.is_dir() {
            if depth > 0 {
                walk(&path, out, depth - 1)?;
            }
        } else if meta.is_file() {
            let modified = meta.modified().map_err(|_| MTIME_UNREADABLE)?;
            out.push(Candidate { path, modified });
        }
    }
    Ok(())
}

/// The session files the harness's store holds for `cwd` under `home`,
/// every one read: `Gone` where the store's root for that cwd does not
/// exist (a cold directory, an empty set), `Unreadable` where any listing,
/// entry or file metadata failed. Nothing is filtered by a failed read.
fn candidates(harness: Harness, home: &Path, cwd: &Path) -> Reading<Vec<Candidate>> {
    match harness {
        Harness::Claude => {
            let mut found = Vec::new();
            let mut stands = false;
            for dir in [
                claude_owned_project(home, cwd),
                home.join(CLAUDE_PROJECTS).join(claude_slug(cwd)),
            ] {
                match candidate_jsonl_files(&dir) {
                    Reading::Live(mut files) => {
                        found.append(&mut files);
                        stands = true;
                    }
                    Reading::Gone => {}
                    Reading::Unreadable { cause } => return Reading::Unreadable { cause },
                }
            }
            if stands {
                Reading::Live(found)
            } else {
                Reading::Gone
            }
        }
        Harness::Pi => candidate_jsonl_files(&pi_default_session_dir(home, cwd)),
        Harness::Codex => {
            let root = home.join(CODEX_SESSIONS);
            let mut files = Vec::new();
            match listed(&root) {
                Reading::Live(paths) => {
                    for path in paths {
                        let meta = match fs::metadata(&path) {
                            Ok(meta) => meta,
                            Err(_) => {
                                return Reading::Unreadable {
                                    cause: STORE_UNREADABLE.cause,
                                };
                            }
                        };
                        if meta.is_dir()
                            && let Err(Unreadable { cause }) = walk(&path, &mut files, 3)
                        {
                            return Reading::Unreadable { cause };
                        }
                    }
                }
                Reading::Gone => return Reading::Gone,
                Reading::Unreadable { cause } => return Reading::Unreadable { cause },
            }
            files.retain(|c| {
                c.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
            });
            Reading::Live(files)
        }
        Harness::Copilot => {
            let paths = match listed(&home.join(COPILOT_SESSION_STATE)) {
                Reading::Live(paths) => paths,
                Reading::Gone => return Reading::Gone,
                Reading::Unreadable { cause } => return Reading::Unreadable { cause },
            };
            let mut files = Vec::new();
            for dir in paths {
                // A session directory with no workspace.yaml is no session;
                // one whose file cannot be read is unread, not absent.
                let ws = dir.join("workspace.yaml");
                match fs::metadata(&ws) {
                    Ok(meta) if meta.is_file() => match meta.modified() {
                        Ok(modified) => files.push(Candidate { path: ws, modified }),
                        Err(_) => {
                            return Reading::Unreadable {
                                cause: MTIME_UNREADABLE.cause,
                            };
                        }
                    },
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => {
                        return Reading::Unreadable {
                            cause: STORE_UNREADABLE.cause,
                        };
                    }
                }
            }
            Reading::Live(files)
        }
    }
}

fn candidate_jsonl_files(dir: &Path) -> Reading<Vec<Candidate>> {
    let paths = match listed(dir) {
        Reading::Live(paths) => paths,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let mut files = Vec::new();
    for path in paths {
        if path.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        match candidate(path) {
            Ok(Some(found)) => files.push(found),
            Ok(None) => {}
            Err(Unreadable { cause }) => return Reading::Unreadable { cause },
        }
    }
    Reading::Live(files)
}

/// Every lead session the harness recorded for `cwd` under `home`, oldest
/// or newest alike: the baseline a launch reads before its window opens, so
/// the session that appears after it can be told from every neighbour that
/// stood before, every session that opened counted as [`new_leads`] counts
/// one. `Gone` is a store with no root for the cwd,
/// an empty baseline read; `Unreadable` is a baseline not read, which binds
/// nothing by appearance later.
pub fn lead_ids(harness: Harness, home: &Path, cwd: &Path) -> Reading<Vec<String>> {
    let found = match candidates(harness, home, cwd) {
        Reading::Live(found) => found,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let mut ids = Vec::new();
    for candidate in found {
        match identify(harness, &candidate.path, Some(cwd), Written::Opened) {
            Ok(Some(lead)) => ids.push(lead.id),
            Ok(None) => {}
            Err(_) => {
                return Reading::Unreadable {
                    cause: FILE_UNREADABLE.cause,
                };
            }
        }
    }
    Reading::Live(ids)
}

/// The lead session for `cwd` under `home` a reader with no id binds by
/// time: with `since`, the earliest that appeared at or after it, the
/// session the launch at `since` started (a later one in the same
/// directory is a second session, run from the first); without, the
/// newest. Only a session that took its first turn qualifies, so one that
/// ended before it is never named in the running session's place. `Gone`
/// where none qualifies; `Unreadable` where the store or a candidate could
/// not be read, which binds nothing.
pub fn lead_at(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    since: Option<SystemTime>,
) -> Reading<SessionRef> {
    let found = match candidates(harness, home, cwd) {
        Reading::Live(found) => found,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let mut best: Option<(SystemTime, SessionRef)> = None;
    for candidate in found {
        if since.is_some_and(|since| candidate.modified < since) {
            continue;
        }
        match identify(harness, &candidate.path, Some(cwd), Written::Turned) {
            Ok(Some(lead)) => {
                let better = match &best {
                    None => true,
                    Some((at, _)) if since.is_some() => candidate.modified < *at,
                    Some((at, _)) => candidate.modified > *at,
                };
                if better {
                    best = Some((candidate.modified, lead));
                }
            }
            Ok(None) => {}
            Err(_) => {
                return Reading::Unreadable {
                    cause: FILE_UNREADABLE.cause,
                };
            }
        }
    }
    match best {
        Some((_, lead)) => Reading::Live(lead),
        None => Reading::Gone,
    }
}

/// The lead sessions for `cwd` under `home` that appeared since a launch's
/// window opened: opened ([`Written::Opened`]), modified at or after
/// `since` and absent from the `baseline` read before the window opened,
/// so a harness that writes its first event only at its first turn is
/// bound before the brief that makes that turn. One is the launch's own; two
/// or more cannot be told apart, and none has appeared yet. A set is read
/// whole or not at all: any candidate that could not be read makes the
/// reading `Unreadable`, so one readable lead beside an unreadable one binds
/// nothing.
pub fn new_leads(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    since: SystemTime,
    baseline: &[String],
) -> Reading<Vec<SessionRef>> {
    new_leads_from(
        harness,
        cwd,
        since,
        baseline,
        candidates(harness, home, cwd),
    )
}

pub(crate) fn pi_new_leads(
    dir: &Path,
    cwd: &Path,
    since: SystemTime,
    baseline: &[String],
) -> Reading<Vec<SessionRef>> {
    new_leads_from(
        Harness::Pi,
        cwd,
        since,
        baseline,
        candidate_jsonl_files(dir),
    )
}

fn new_leads_from(
    harness: Harness,
    cwd: &Path,
    since: SystemTime,
    baseline: &[String],
    read: Reading<Vec<Candidate>>,
) -> Reading<Vec<SessionRef>> {
    let found = match read {
        Reading::Live(found) => found,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let mut appeared = Vec::new();
    for candidate in found {
        if candidate.modified < since {
            continue;
        }
        match identify(harness, &candidate.path, Some(cwd), Written::Opened) {
            Ok(Some(lead)) if !baseline.contains(&lead.id) => appeared.push(lead),
            Ok(_) => {}
            Err(_) => {
                return Reading::Unreadable {
                    cause: FILE_UNREADABLE.cause,
                };
            }
        }
    }
    Reading::Live(appeared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_explicit_pi_store_binds_and_resumes_the_same_owned_transcript() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("custom-store");
        let checkout = temp.path().join("checkout");
        for dir in [&store, &checkout] {
            fs::create_dir(dir).unwrap();
        }
        let file = store.join("stamp_native-id.jsonl");
        let header = serde_json::json!({"type": "session", "id": "native-id", "cwd": checkout});
        fs::write(&file, format!("{header}\n")).unwrap();
        let Reading::Live(appeared) = pi_new_leads(&store, &checkout, std::time::UNIX_EPOCH, &[])
        else {
            panic!("the custom store did not yield its transcript");
        };
        assert_eq!(appeared.len(), 1);
        assert_eq!(appeared[0].file, file);
        assert_eq!(
            pi_resume_file(&store, &checkout, "native-id"),
            Reading::Live(ResumeFile {
                path: file,
                cwd: Some(checkout),
            })
        );
        assert_eq!(
            pi_resume_file(&store, temp.path(), "native-id"),
            Reading::Unreadable {
                cause: "session-owned-elsewhere",
            }
        );
    }

    /// Each row: a failed result's row and what it shows. The texts are
    /// recorded: Claude Code's from a transcript, its refusal from
    /// 2.1.332's text and its cut-short shells from 2.1.332's shell error
    /// (`Exit code N`, then the interrupt line) and shell runner (the code
    /// 143 its timeout kills with, and its kill notes), Pi's status lines
    /// from 1.1.0's `bash.js`.
    #[test]
    fn a_failed_result_shows_an_exit_status_only_by_its_harness_line() {
        let claude = |text: &str| {
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t", "is_error": true, "content": text}
            ]}})
        };
        let pi = |text: &str| {
            serde_json::json!({"type": "message", "message": {"role": "toolResult",
                "toolCallId": "t", "content": [{"type": "text", "text": text}], "isError": true}})
        };
        let exited = |text: &str| Failed::Exited(text.to_owned());
        let rows = [
            (
                Harness::Claude,
                claude("Exit code 1\n# Rules\ncat: CLAUDE.md: No such file or directory"),
                exited("Exit code 1\n# Rules\ncat: CLAUDE.md: No such file or directory"),
            ),
            (
                Harness::Claude,
                claude(
                    "PreToolUse:Bash hook error: [[ -z \"${COPILOT_PROJECT_DIR-}\" ] || exit 0; bash \"$CLAUDE_PROJECT_DIR/.claude/hooks/reviewer-read-only.sh\"]: reviewer-read-only: refused=git-write\na reviewer commits and pushes nothing; the orchestrator owns the branch. Report the finding in the review artifact instead.\n",
                ),
                Failed::Unshown,
            ),
            (
                Harness::Claude,
                claude(
                    "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). STOP what you are doing and wait for the user to tell you how to proceed.",
                ),
                Failed::Unshown,
            ),
            (
                Harness::Claude,
                claude("Exit code 143\nCommand timed out after 2m 0s\n# Rules"),
                Failed::Unshown,
            ),
            (
                Harness::Claude,
                claude("Exit code 137\n[Request interrupted by user for tool use]\n# Rules"),
                Failed::Unshown,
            ),
            (
                Harness::Claude,
                claude("Exit code 137\nCommand killed: output file exceeded 5GB\n# Rules"),
                Failed::Unshown,
            ),
            (
                Harness::Pi,
                pi(
                    "# Rules\nls: cannot access 'gone': No such file or directory\n\nCommand exited with code 2",
                ),
                exited(
                    "# Rules\nls: cannot access 'gone': No such file or directory\n\nCommand exited with code 2",
                ),
            ),
            (
                Harness::Pi,
                pi("# Rules\n\nCommand timed out after 5 seconds"),
                Failed::Unshown,
            ),
            (
                Harness::Copilot,
                serde_json::json!({"type": "tool.execution_complete", "data": {"toolCallId": "t",
                    "error": {"message": "Exit code 1"}}}),
                Failed::Unshown,
            ),
        ];
        for (harness, row, want) in rows {
            let failed = entries(harness, &row)
                .into_iter()
                .find_map(|entry| match entry {
                    Entry::Result { failed, .. } => failed,
                    Entry::Turn { .. }
                    | Entry::Text { .. }
                    | Entry::Foreign { .. }
                    | Entry::Call { .. } => None,
                });
            assert_eq!(failed, Some(want), "{harness:?} {row}");
        }
    }

    #[test]
    fn a_codex_subagent_rollout_is_not_a_lead() {
        let dir = tempfile::tempdir().unwrap();
        let lead = dir.path().join("rollout-a-1.jsonl");
        fs::write(
            &lead,
            r#"{"type":"session_meta","payload":{"id":"L","cwd":"/w","parent_thread_id":null,"source":"cli"}}"#,
        )
        .unwrap();
        let child = dir.path().join("rollout-b-2.jsonl");
        fs::write(
            &child,
            r#"{"type":"session_meta","payload":{"id":"C","cwd":"/w","parent_thread_id":"L","source":{"subagent":{}}}}"#,
        )
        .unwrap();
        assert_eq!(
            identify(
                Harness::Codex,
                &lead,
                Some(Path::new("/w")),
                Written::Opened
            )
            .unwrap()
            .unwrap()
            .id,
            "L"
        );
        assert!(
            identify(
                Harness::Codex,
                &child,
                Some(Path::new("/w")),
                Written::Opened
            )
            .unwrap()
            .is_none()
        );
        assert!(
            identify(
                Harness::Codex,
                &lead,
                Some(Path::new("/other")),
                Written::Opened
            )
            .unwrap()
            .is_none()
        );
    }

    /// A Copilot launch binds the session it opened before that session
    /// takes a turn: its workspace.yaml in the launch's cwd, written since
    /// the window opened and absent from the baseline, with no events file
    /// yet. A turnless folder of another cwd, or one written before the
    /// window opened, never binds; one that stood in the baseline is
    /// counted there. A resume and a reader with no launch of its own name
    /// a session only once it took its first turn.
    #[test]
    fn a_copilot_launch_binds_the_session_it_opened_before_its_first_turn() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cwd = Path::new("/w");
        let open = |id: &str, cwd: &str| {
            let s = home.join("session-state").join(id);
            fs::create_dir_all(&s).unwrap();
            fs::write(s.join("workspace.yaml"), format!("id: {id}\ncwd: {cwd}\n")).unwrap();
            s
        };
        open("BEFORE", "/w");
        let Reading::Live(baseline) = lead_ids(Harness::Copilot, home, cwd) else {
            panic!("the baseline reads")
        };
        assert_eq!(baseline, vec!["BEFORE".to_owned()]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let since = SystemTime::now();
        // File stamps come from the kernel's coarse clock, which can trail
        // the precise one by a tick, so the writes follow a pause.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let own = open("OWN", "/w");
        open("ELSEWHERE", "/other");
        let leads =
            |baseline: &[String]| match new_leads(Harness::Copilot, home, cwd, since, baseline) {
                Reading::Live(found) => found.into_iter().map(|s| s.id).collect::<Vec<_>>(),
                other => panic!("the leads read: {other:?}"),
            };
        assert_eq!(leads(&baseline), vec!["OWN".to_owned()]);
        assert_eq!(
            leads(&[]),
            vec!["OWN".to_owned()],
            "a folder written before the window opened never binds, baseline or not"
        );
        assert_eq!(
            lead_at(Harness::Copilot, home, cwd, Some(since)),
            Reading::Gone
        );
        assert_eq!(
            resume_owner(Harness::Copilot, home, cwd, "OWN"),
            Reading::Gone
        );
        fs::write(own.join("events.jsonl"), "{\"type\":\"user.message\"}\n").unwrap();
        assert_eq!(
            lead_at(Harness::Copilot, home, cwd, Some(since)).map(|s| s.id),
            Reading::Live("OWN".to_owned())
        );
        assert_eq!(
            resume_owner(Harness::Copilot, home, cwd, "OWN"),
            Reading::Live(Some(cwd.to_path_buf()))
        );
    }

    /// A read that fails is `Unreadable`, never a candidate
    /// dropped. A Copilot session directory the reader cannot enter beside a
    /// readable lead makes the whole reading unreadable, for the baseline
    /// and for the leads that appeared alike; a Codex day directory the
    /// reader cannot list does the same; a store with no root for the cwd
    /// reads `Gone`, an empty set, on every harness.
    #[test]
    #[cfg(unix)]
    fn an_unreadable_candidate_makes_the_whole_reading_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cwd = Path::new("/w");
        for harness in Harness::ALL {
            assert_eq!(lead_ids(harness, home, cwd), Reading::Gone, "{harness:?}");
            assert_eq!(
                new_leads(harness, home, cwd, SystemTime::UNIX_EPOCH, &[]),
                Reading::Gone,
                "{harness:?}"
            );
        }
        let readable = home.join("session-state").join("S1");
        fs::create_dir_all(&readable).unwrap();
        fs::write(readable.join("workspace.yaml"), "id: S1\ncwd: /w\n").unwrap();
        fs::write(readable.join("events.jsonl"), "{\"type\":\"x\"}\n").unwrap();
        let dark = home.join("session-state").join("S2");
        fs::create_dir_all(&dark).unwrap();
        fs::set_permissions(&dark, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = matches!(
            fs::read_dir(&dark),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
        );
        let ids = lead_ids(Harness::Copilot, home, cwd);
        let leads = new_leads(Harness::Copilot, home, cwd, SystemTime::UNIX_EPOCH, &[]);
        fs::set_permissions(&dark, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            denied,
            "the fixture needs a directory this process cannot enter; a root run reads everything"
        );
        const UNREADABLE: &str = "session-store-unreadable";
        assert_eq!(ids, Reading::Unreadable { cause: UNREADABLE });
        assert_eq!(
            leads,
            Reading::Unreadable { cause: UNREADABLE },
            "one readable lead beside an unreadable directory binds nothing"
        );
        assert_eq!(
            lead_ids(Harness::Copilot, home, cwd),
            Reading::Live(vec!["S1".to_owned()]),
            "readable again, the one lead reads"
        );
        let day = home.join("sessions").join("2026").join("10").join("27");
        fs::create_dir_all(&day).unwrap();
        fs::write(
            day.join("rollout-a-R.jsonl"),
            r#"{"type":"session_meta","payload":{"id":"R","cwd":"/w","parent_thread_id":null,"source":"cli"}}"#,
        )
        .unwrap();
        let month = home.join("sessions").join("2026").join("09");
        fs::create_dir_all(&month).unwrap();
        fs::set_permissions(&month, fs::Permissions::from_mode(0o000)).unwrap();
        let ids = lead_ids(Harness::Codex, home, cwd);
        fs::set_permissions(&month, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(ids, Reading::Unreadable { cause: UNREADABLE });
        assert_eq!(
            lead_ids(Harness::Codex, home, cwd),
            Reading::Live(vec!["R".to_owned()])
        );
        // A session file that cannot be opened is unread, not a non-lead.
        let project = home.join("projects").join(claude_slug(cwd));
        fs::create_dir_all(&project).unwrap();
        let sealed = project.join("sealed.jsonl");
        fs::write(
            &sealed,
            r#"{"type":"user","sessionId":"sealed","cwd":"/w"}"#,
        )
        .unwrap();
        fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            lead_ids(Harness::Claude, home, cwd),
            Reading::Unreadable {
                cause: "session-file-unreadable"
            }
        );
    }

    #[test]
    fn the_owned_claude_project_accepts_native_pre_turn_permissions_only() {
        enum Expected<'a> {
            Accepted,
            Refused(&'a str),
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let cwd = root.join("checkout with spaces");
        let foreign = root.join("foreign checkout");
        let project = claude_owned_project(&root, &cwd);
        let other_project = claude_owned_project(&root, &foreign);
        for dir in [&cwd, &foreign, &project, &other_project] {
            fs::create_dir_all(dir).unwrap();
        }
        let id = "429345ac-12a0-4605-960f-fded4d831d76";
        let filename = format!("{id}.jsonl");
        let permissions = concat!(
            r#"{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"429345ac-12a0-4605-960f-fded4d831d76"}"#,
            "\n"
        );
        let lead =
            |checkout: &Path| serde_json::json!({"type": "user", "sessionId": id, "cwd": checkout});
        let owned = format!("{permissions}{}\n", lead(&cwd));
        let mismatched = format!("{permissions}{}\n", lead(&foreign));
        let malformed = format!("{permissions}{{incomplete\n");
        let foreign_path = foreign.to_str().unwrap();
        let cases = [
            ("empty", &project, "", Expected::Accepted),
            ("owned", &project, &owned, Expected::Accepted),
            ("pre-turn", &project, permissions, Expected::Accepted),
            (
                "foreign turn",
                &project,
                &mismatched,
                Expected::Refused(foreign_path),
            ),
            (
                "malformed",
                &project,
                &malformed,
                Expected::Refused("checkout-unreadable"),
            ),
            (
                "pre-turn at a different key",
                &other_project,
                permissions,
                Expected::Refused("checkout-unreadable"),
            ),
        ];
        for (name, project, rows, expected) in cases {
            let file = project.join(&filename);
            fs::write(&file, rows).unwrap();
            let result = check_claude_project(project, &cwd);
            match expected {
                Expected::Accepted => assert!(result.is_ok(), "{name}: {result:?}"),
                Expected::Refused(why) => match result {
                    Err(Error::Refused { key, fields }) => {
                        assert_eq!(key, "claude-project-owner", "{name}");
                        assert!(
                            fields.contains(&("reason".to_owned(), why.to_owned())),
                            "{name}"
                        );
                    }
                    other => panic!("{name}: {other:?}"),
                },
            }
        }
    }

    #[test]
    fn codex_load_entries_measure_completed_user_items() {
        let legacy = serde_json::json!({"type": "event_msg", "payload": {
            "type": "user_message", "message": "héllo"
        }});
        let completed = serde_json::json!({"type": "event_msg", "payload": {
            "type": "item_completed", "turn_id": "brief-turn",
            "item": {"type": "UserMessage", "content": [{"type": "text", "text": "héllo"}]}
        }});
        assert!(entries(Harness::Codex, &legacy).is_empty());
        assert_eq!(
            entries(Harness::Codex, &completed),
            [Entry::Turn {
                id: Some("brief-turn".to_owned()),
                bytes: 6,
            }],
        );
    }

    #[test]
    fn a_brief_needs_an_answer_from_its_own_turn() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (
                Harness::Claude,
                r#"{"type":"user","message":{"role":"user","content":"brief"}}"#,
                r#"{"type":"assistant","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Synthetic prefill"}]}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"call","name":"Read"}]}}"#,
            ),
            (
                Harness::Codex,
                r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"brief-turn","item":{"type":"UserMessage","content":[{"type":"text","text":"brief"}]}}}"#,
                r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"earlier-turn","item":{"type":"AgentMessage","content":[{"type":"Text","text":"Done."}]}}}"#,
                r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"brief-turn","item":{"type":"AgentMessage","content":[{"type":"Text","text":"Ready."}]}}}"#,
            ),
            (
                Harness::Codex,
                r#"{"type":"event_msg","payload":{"type":"user_message","message":"brief"}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"Rules"}]}}"#,
                r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Ready."}}"#,
            ),
            (
                Harness::Codex,
                r#"{"type":"event_msg","payload":{"type":"user_message","message":"brief"}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Injected instructions"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Ready."}]}}"#,
            ),
            (
                Harness::Copilot,
                r#"{"type":"user.message","data":{"content":"brief"}}"#,
                r#"{"type":"tool.execution_start","agentId":"child","data":{"toolCallId":"child-call","toolName":"view"}}"#,
                r#"{"type":"assistant.message","data":{"content":"Ready."}}"#,
            ),
            (
                Harness::Pi,
                r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"brief"}]}}"#,
                include_str!("../../tests/rust/fixtures/stops/pi-overload.jsonl").trim(),
                r#"{"type":"message","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"Ready."}]}}"#,
            ),
        ];
        for (harness, brief, ignored, answer) in cases {
            let file = dir.path().join("events.jsonl");
            let unrelated = brief.replace("\"brief\"", "\"other\"");
            for (rows, cursor, wanted) in [
                (vec![brief, answer], 1, BriefProgress::Missing),
                (vec![answer, brief, ignored], 0, BriefProgress::Delivered),
                (
                    vec![brief, unrelated.as_str(), answer],
                    0,
                    BriefProgress::Delivered,
                ),
                (vec![brief, ignored, answer], 0, BriefProgress::Answered),
            ] {
                fs::write(&file, rows.join("\n")).unwrap();
                assert_eq!(
                    brief_progress(harness, &file, cursor, "brief").unwrap(),
                    wanted,
                    "{harness:?}: {rows:?}"
                );
            }
        }
    }

    /// One row per harness, each a cut of the native probe's own session
    /// file: the rows that are user turns and the neighbours that are not.
    #[test]
    fn user_turns_counts_each_harness_s_own_user_rows() {
        let dir = tempfile::tempdir().unwrap();
        let rows: [(Harness, &str, &str, usize); 4] = [
            (
                Harness::Claude,
                "s.jsonl",
                concat!(
                    r#"{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"fe7d"}"#,
                    "
",
                    r#"{"parentUuid":null,"isSidechain":false,"type":"user","message":{"role":"user","content":"Create probe-1.txt"},"uuid":"4944","timestamp":"2026-10-26T02:06:34.777Z","sessionId":"fe7d","cwd":"/w"}"#,
                    "
",
                    r#"{"parentUuid":"4944","isSidechain":false,"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]},"sessionId":"fe7d"}"#,
                    "
",
                    r#"{"parentUuid":"4e00","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_01","type":"tool_result","content":"0000004"}]},"sessionId":"fe7d"}"#,
                    "
",
                    r#"{"parentUuid":"1a32","isSidechain":true,"type":"user","message":{"role":"user","content":"a subagent's prompt"},"sessionId":"fe7d"}"#,
                    "
",
                    r#"{"parentUuid":null,"isSidechain":false,"type":"user","message":{"role":"user","content":"Now create probe-2.txt"},"sessionId":"fe7d","cwd":"/w"}"#,
                    "
",
                ),
                2,
            ),
            (
                Harness::Codex,
                "rollout-a.jsonl",
                concat!(
                    r#"{"timestamp":"2026-10-26T02:07:04.408Z","ordinal":0,"type":"session_meta","payload":{"id":"01a1","cwd":"/w","parent_thread_id":null,"source":"cli"}}"#,
                    "
",
                    r#"{"timestamp":"2026-10-26T02:07:06.076Z","ordinal":7,"type":"response_item","payload":{"type":"message","id":"msg_1","role":"user","content":[{"type":"input_text","text":"<environment_context>…</environment_context>"}]}}"#,
                    "
",
                    r#"{"timestamp":"2026-10-26T02:07:06.079Z","ordinal":11,"type":"response_item","payload":{"type":"message","id":"msg_2","role":"user","content":[{"type":"input_text","text":"Create probe-1.txt"}]}}"#,
                    "
",
                    r#"{"timestamp":"2026-10-26T02:07:06.080Z","ordinal":12,"type":"event_msg","payload":{"type":"item_completed","thread_id":"01a1","item":{"type":"UserMessage","id":"01a1-um","content":[{"type":"text","text":"Create probe-1.txt"}]}}}"#,
                    "
",
                    r#"{"timestamp":"2026-10-26T02:07:11.069Z","ordinal":13,"type":"event_msg","payload":{"type":"item_completed","thread_id":"01a1","item":{"type":"Reasoning","id":"rs_1","summary_text":[]}}}"#,
                    "
",
                ),
                1,
            ),
            (
                Harness::Copilot,
                "workspace.yaml",
                concat!(
                    r#"{"type":"session.start","data":{"sessionId":"76c3","version":1},"id":"ac01","timestamp":"2026-10-26T02:07:49.923Z"}"#,
                    "
",
                    r#"{"type":"user.message","data":{"content":"Create probe-1.txt"},"id":"5440","timestamp":"2026-10-26T02:07:52.504Z","parentId":"1709"}"#,
                    "
",
                    r#"{"type":"assistant.turn_start","data":{"turnId":"0"},"id":"bacd","timestamp":"2026-10-26T02:07:52.507Z","parentId":"5440"}"#,
                    "
",
                    r#"{"type":"assistant.message","data":{"messageId":"cc98","content":"done"},"id":"d6cf","timestamp":"2026-10-26T02:07:55.000Z"}"#,
                    "
",
                    r#"{"type":"user.message","data":{"content":"Now create probe-2.txt"},"id":"7777","timestamp":"2026-10-26T02:08:10.000Z","parentId":"d6cf"}"#,
                    "
",
                ),
                2,
            ),
            (
                Harness::Pi,
                "2026-10-26T02-08-44-396Z_01a1.jsonl",
                concat!(
                    r#"{"type":"session","version":3,"id":"01a1","timestamp":"2026-10-26T02:08:44.396Z","cwd":"/w"}"#,
                    "
",
                    r#"{"type":"message","id":"5ad7","parentId":"49d7","timestamp":"2026-10-26T02:08:44.463Z","message":{"role":"system","content":""}}"#,
                    "
",
                    r#"{"type":"message","id":"0859","parentId":"5ad7","timestamp":"2026-10-26T02:08:44.463Z","message":{"role":"user","content":[{"type":"text","text":"Create probe-1.txt"}],"timestamp":1792980524461}}"#,
                    "
",
                    r#"{"type":"message","id":"315d","parentId":"0859","timestamp":"2026-10-26T02:08:47.317Z","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}"#,
                    "
",
                    r#"{"type":"message","id":"b0e7","parentId":"315d","timestamp":"2026-10-26T02:08:47.322Z","message":{"role":"toolResult","toolCallId":"c1","content":[{"type":"text","text":"(no output)"}]}}"#,
                    "
",
                ),
                1,
            ),
        ];
        for (harness, name, text, expected) in rows {
            let file = dir.path().join(harness.name()).join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            // Copilot's turns sit in events.jsonl beside the named file.
            let rows_file = match harness {
                Harness::Copilot => file.with_file_name("events.jsonl"),
                _ => file.clone(),
            };
            fs::write(&rows_file, text).unwrap();
            assert_eq!(user_turns(harness, &file).unwrap(), expected, "{harness:?}");
            let prompts = ["Create probe-1.txt", "Now create probe-2.txt"];
            for cursor in 0..=expected {
                assert_eq!(
                    user_texts_after(harness, &file, cursor as u64).unwrap(),
                    prompts[cursor..expected],
                    "{harness:?} cursor={cursor}"
                );
            }
            assert!(user_texts_after(harness, &file, 99).unwrap().is_empty());
        }
        // A session whose file is not written yet has no turns.
        assert_eq!(
            user_turns(Harness::Claude, &dir.path().join("none.jsonl")).unwrap(),
            0
        );
    }

    #[test]
    fn user_text_normalization_keeps_leading_space_and_normalizes_line_ends() {
        for (text, expected) in [
            (
                "  first  \r\nsecond\t\rthird \n\n",
                "  first\nsecond\nthird",
            ),
            ("first\nsecond", "first\nsecond"),
            ("\r\n \t", ""),
            ("", ""),
        ] {
            assert_eq!(normalize_user_text(text), expected);
        }
    }

    #[test]
    fn prompt_digests_normalize_before_the_checksum() {
        for text in ["work", "work  \r\n", "work\t\r\n\n"] {
            assert_eq!(text_digest(text), crate::record::cksum(b"work"));
        }
        assert_ne!(text_digest(" work"), text_digest("work"));
    }

    #[test]
    fn a_fresh_session_id_is_a_version_4_uuid() {
        let id = fresh_session_id().unwrap();
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert!(id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
        assert!(parts[2].starts_with('4'));
        assert!(matches!(
            parts[3].chars().next(),
            Some('8' | '9' | 'a' | 'b')
        ));
        assert_ne!(fresh_session_id().unwrap(), id);
        assert_eq!(uuid_v4([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(
            fixed_file(Harness::Claude, Path::new("/h"), Path::new("/w/x"), &id),
            Some(PathBuf::from(format!("/h/projects/-w-x/{id}.jsonl")))
        );
        assert_eq!(
            fixed_file(Harness::Copilot, Path::new("/h"), Path::new("/w"), &id),
            Some(PathBuf::from(format!(
                "/h/session-state/{id}/workspace.yaml"
            )))
        );
        for h in [Harness::Codex, Harness::Pi] {
            assert_eq!(fixed_file(h, Path::new("/h"), Path::new("/w"), &id), None);
        }
    }

    #[test]
    fn claude_project_keys_match_the_native_writer() {
        let prefix = format!("/long/{}", "a".repeat(194));
        let long = format!("{prefix}b");
        let short_key = format!("-long-{}", "a".repeat(194));
        let long_key = format!("{short_key}-4qa8gu");
        for (cwd, key) in [
            ("/repo/The Work.Tree", "-repo-The-Work-Tree"),
            ("/repo/e\u{301}🤖", "-repo-e---"),
            (&prefix, &short_key),
            (&long, &long_key),
        ] {
            assert_eq!(claude_slug(Path::new(cwd)), key, "{cwd}");
        }
    }

    #[test]
    fn claude_paste_wrappers_are_removed_only_when_well_formed() {
        let rows = [
            (
                "whole row",
                "\n\n<pasted_content id=\"634f\">\nfirst\r\n second \t\n</pasted_content id=\"634f\">\n",
                "first\n second",
            ),
            (
                "between typed text",
                "before \n\n<pasted_content id=\"a1\">\npasted\n</pasted_content id=\"a1\">\n after",
                "before pasted after",
            ),
            (
                "multiple blocks",
                "\n\n<pasted_content id=\"a1\">\nfirst\n</pasted_content id=\"a1\">\n + \n\n<pasted_content id=\"b2\">\nsecond\n</pasted_content id=\"b2\">\n",
                "first + second",
            ),
            (
                "no outer newlines",
                "<pasted_content id=\"a1\">\npasted\n</pasted_content id=\"a1\">",
                "pasted",
            ),
            (
                "unclosed block",
                "\n\n<pasted_content id=\"a1\">\npasted",
                "\n\n<pasted_content id=\"a1\">\npasted",
            ),
            (
                "different closing id",
                "\n\n<pasted_content id=\"a1\">\npasted\n</pasted_content id=\"b2\">\n",
                "\n\n<pasted_content id=\"a1\">\npasted\n</pasted_content id=\"b2\">",
            ),
            (
                "missing opening LF",
                "\n\n<pasted_content id=\"a1\">pasted\n</pasted_content id=\"a1\">\n",
                "\n\n<pasted_content id=\"a1\">pasted\n</pasted_content id=\"a1\">",
            ),
            (
                "missing closing LF",
                "\n\n<pasted_content id=\"a1\">\npasted</pasted_content id=\"a1\">\n",
                "\n\n<pasted_content id=\"a1\">\npasted</pasted_content id=\"a1\">",
            ),
            (
                "nonhex id",
                "\n\n<pasted_content id=\"word\">\npasted\n</pasted_content id=\"word\">\n",
                "\n\n<pasted_content id=\"word\">\npasted\n</pasted_content id=\"word\">",
            ),
            (
                "empty id",
                "\n\n<pasted_content id=\"\">\npasted\n</pasted_content id=\"\">\n",
                "\n\n<pasted_content id=\"\">\npasted\n</pasted_content id=\"\">",
            ),
            (
                "malformed block after a valid block",
                "\n\n<pasted_content id=\"a1\">\nfirst\n</pasted_content id=\"a1\">\n\n\n<pasted_content id=\"b2\">\nsecond",
                "\n\n<pasted_content id=\"a1\">\nfirst\n</pasted_content id=\"a1\">\n\n\n<pasted_content id=\"b2\">\nsecond",
            ),
        ];
        for (name, text, expected) in rows {
            let row = serde_json::json!({"type":"user", "message":{"content":text}});
            assert_eq!(
                normalize_user_text(&user_text(Harness::Claude, &row).unwrap()),
                expected,
                "{name}"
            );
        }
    }

    /// A row reads as the typed command only when it is Claude Code's
    /// command record whole; any other text stays as written.
    #[test]
    fn claude_command_records_read_as_the_typed_command_only_when_whole() {
        let record = "<command-message>orch</command-message>\n<command-name>/orch</command-name>\n<command-args>oversee</command-args>";
        let rows = [
            ("with arguments", record.to_owned(), "/orch oversee"),
            (
                "no arguments",
                "<command-message>orch</command-message>\n<command-name>/orch</command-name>"
                    .to_owned(),
                "/orch",
            ),
            (
                "name unlike the message",
                record.replace("/orch<", "/other<"),
                "<command-message>orch</command-message>\n<command-name>/other</command-name>\n<command-args>oversee</command-args>",
            ),
            (
                "text after the record",
                format!("{record}\nmore"),
                "<command-message>orch</command-message>\n<command-name>/orch</command-name>\n<command-args>oversee</command-args>\nmore",
            ),
            (
                "text before the record",
                format!("typed {record}"),
                "typed <command-message>orch</command-message>\n<command-name>/orch</command-name>\n<command-args>oversee</command-args>",
            ),
            (
                "empty name",
                "<command-message></command-message>\n<command-name>/</command-name>".to_owned(),
                "<command-message></command-message>\n<command-name>/</command-name>",
            ),
        ];
        for (name, text, expected) in rows {
            let row = serde_json::json!({"type":"user", "message":{"content":text}});
            assert_eq!(
                normalize_user_text(&user_text(Harness::Claude, &row).unwrap()),
                expected,
                "{name}"
            );
        }
    }

    /// Pi records a typed `/skill:` command as the skill's expanded block
    /// with the arguments after it; the row reads back as the command typed,
    /// so a successor's `/skill:orch` brief matches its own turn. Any other
    /// text stays as written.
    #[test]
    fn a_pi_skill_expansion_reads_as_the_typed_command_only_when_whole() {
        let brief = "/skill:orch follow .agents/skills/orch/workflows/oversee-takeover.md with the overseer handoff at tmp/handoffs/OVERSEER-HANDOFF.md";
        let block = "<skill name=\"orch\" location=\"/r/.agents/skills/orch/SKILL.md\">\nReferences are relative to /r/.agents/skills/orch.\n\n# Orch\n\nBody.\n</skill>";
        let rows = [
            (
                "with arguments",
                format!(
                    "{block}\n\nfollow .agents/skills/orch/workflows/oversee-takeover.md with the overseer handoff at tmp/handoffs/OVERSEER-HANDOFF.md"
                ),
                brief.to_owned(),
            ),
            ("no arguments", block.to_owned(), "/skill:orch".to_owned()),
            ("plain text", brief.to_owned(), brief.to_owned()),
            (
                "no skill header",
                "<skill name=\"orch\">\nBody.\n</skill>".to_owned(),
                "<skill name=\"orch\">\nBody.\n</skill>".to_owned(),
            ),
            (
                "text after the block with no blank line",
                format!("{block}\nmore"),
                format!("{block}\nmore"),
            ),
        ];
        for (name, text, expected) in rows {
            let row = serde_json::json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": text}]}});
            assert_eq!(
                normalize_user_text(&user_text(Harness::Pi, &row).unwrap()),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn other_harnesses_keep_paste_wrapper_text() {
        let text = "\n\n<pasted_content id=\"634f\">\npasted\n</pasted_content id=\"634f\">\n";
        let rows = [
            (
                Harness::Codex,
                serde_json::json!({"type":"event_msg", "payload":{"type":"item_completed", "item":{"type":"UserMessage", "content":[{"type":"text", "text":text}]}}}),
            ),
            (
                Harness::Copilot,
                serde_json::json!({"type":"user.message", "data":{"content":text}}),
            ),
            (
                Harness::Pi,
                serde_json::json!({"type":"message", "message":{"role":"user", "content":[{"type":"text", "text":text}]}}),
            ),
        ];
        for (harness, row) in rows {
            assert_eq!(user_text(harness, &row).unwrap(), text, "{harness:?}");
        }
    }

    /// The sessions that appeared since the window opened are
    /// the leads for the cwd modified since then and absent from the
    /// baseline; a neighbour that stood before is excluded however recently
    /// it was written, and another cwd's session never counts.
    #[test]
    fn new_leads_are_those_absent_from_the_baseline_and_written_since() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let day = home.join("sessions").join("2026").join("10").join("26");
        fs::create_dir_all(&day).unwrap();
        let meta = |id: &str, cwd: &str| {
            format!(
                r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"{cwd}","parent_thread_id":null,"source":"cli"}}}}"#
            )
        };
        let neighbour = day.join("rollout-a-N.jsonl");
        fs::write(&neighbour, meta("N", "/w")).unwrap();
        let Reading::Live(baseline) = lead_ids(Harness::Codex, home, Path::new("/w")) else {
            panic!("the baseline reads")
        };
        assert_eq!(baseline, vec!["N".to_owned()]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let since = SystemTime::now();
        // File stamps come from the kernel's coarse clock, which can trail
        // the precise one by a tick, so the writes follow a pause.
        std::thread::sleep(std::time::Duration::from_millis(20));
        // The neighbour takes a row after the window opened, so it is the
        // newest file; the runner's own file and another cwd's appear.
        let grown = format!("{}\n{}\n", meta("N", "/w"), r#"{"type":"x"}"#);
        fs::write(&neighbour, grown).unwrap();
        fs::write(day.join("rollout-b-R.jsonl"), meta("R", "/w")).unwrap();
        fs::write(day.join("rollout-c-O.jsonl"), meta("O", "/other")).unwrap();
        let leads = |baseline: &[String]| match new_leads(
            Harness::Codex,
            home,
            Path::new("/w"),
            since,
            baseline,
        ) {
            Reading::Live(found) => found.into_iter().map(|s| s.id).collect::<Vec<_>>(),
            other => panic!("the leads read: {other:?}"),
        };
        assert_eq!(leads(&baseline), vec!["R".to_owned()]);
        // With no baseline the neighbour counts too, and nothing tells them
        // apart.
        assert_eq!(leads(&[]).len(), 2);
        // Nothing has appeared when every lead stood in the baseline.
        assert!(leads(&["N".to_owned(), "R".to_owned()]).is_empty());
    }

    /// The file an id names, per harness, found by the id and never by the
    /// file's age: the newest file in the store is another session's and is
    /// not named; an absent file is `Gone`, never a neighbour's, so no
    /// delivery is confirmed on a subagent's or a neighbour's file.
    #[test]
    fn a_fixed_id_names_its_own_file_and_never_the_newest_one() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cwd = Path::new("/w");
        let rows: [(Harness, &str, &str); 4] = [
            (
                Harness::Claude,
                "projects/-w/own.jsonl",
                "projects/-w/newer.jsonl",
            ),
            (
                Harness::Codex,
                "sessions/2026/10/26/rollout-a-own.jsonl",
                "sessions/2026/10/27/rollout-b-newer.jsonl",
            ),
            (
                Harness::Copilot,
                "session-state/own/workspace.yaml",
                "session-state/newer/workspace.yaml",
            ),
            (
                Harness::Pi,
                "sessions/--w--/2026-10-26T02-08-44-396Z_own.jsonl",
                "sessions/--w--/2026-10-27T02-08-44-396Z_newer.jsonl",
            ),
        ];
        for (harness, own, newer) in rows {
            assert_eq!(
                fixed_id_file(harness, home, cwd, "own"),
                Reading::Gone,
                "{harness:?}: nothing written yet"
            );
            let own_path = home.join(own);
            fs::create_dir_all(own_path.parent().unwrap()).unwrap();
            fs::write(&own_path, "{}\n").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
            let newer_path = home.join(newer);
            fs::create_dir_all(newer_path.parent().unwrap()).unwrap();
            fs::write(&newer_path, "{}\n").unwrap();
            assert_eq!(
                fixed_id_file(harness, home, cwd, "own"),
                Reading::Live(own_path.clone()),
                "{harness:?}: the id's own file"
            );
            assert_eq!(
                fixed_id_file(harness, home, cwd, "absent"),
                Reading::Gone,
                "{harness:?}: an id with no file"
            );
        }
        // A subagent's file under Claude's `subagents/` carries no id of
        // the lead's, whatever it is named.
        let sub = home.join("projects/-w/subagents/own.jsonl");
        fs::create_dir_all(sub.parent().unwrap()).unwrap();
        fs::write(&sub, "{}\n").unwrap();
        assert_eq!(
            fixed_id_file(Harness::Claude, home, cwd, "own"),
            Reading::Live(home.join("projects/-w/own.jsonl"))
        );
    }

    /// Every Claude lead for the cwd counts, oldest and newest alike, and a
    /// subagent's file under `subagents/` never does.
    #[test]
    fn claude_leads_are_every_lead_file_and_never_a_subagent_s() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir
            .path()
            .join("projects")
            .join(claude_slug(Path::new("/w")));
        fs::create_dir_all(project.join("subagents")).unwrap();
        let old = project.join("aaaa.jsonl");
        fs::write(&old, r#"{"type":"user","sessionId":"aaaa","cwd":"/w"}"#).unwrap();
        let sub = project.join("subagents").join("agent-x.jsonl");
        fs::write(&sub, r#"{"type":"user","sessionId":"sub","cwd":"/w"}"#).unwrap();
        let new = project.join("bbbb.jsonl");
        fs::write(&new, r#"{"type":"user","sessionId":"bbbb","cwd":"/w"}"#).unwrap();
        let Reading::Live(mut ids) = lead_ids(Harness::Claude, dir.path(), Path::new("/w")) else {
            panic!("the leads read")
        };
        ids.sort();
        assert_eq!(ids, vec!["aaaa".to_owned(), "bbbb".to_owned()]);
        assert!(
            identify(
                Harness::Claude,
                &sub,
                Some(Path::new("/w")),
                Written::Opened
            )
            .unwrap()
            .is_none()
        );
    }

    /// Pi resumes by file, which no record carries, so it reads absent.
    #[test]
    fn a_bound_session_is_read_by_its_path_and_owned_by_its_recorded_directory() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cwd = Path::new("/w/KEN-7");
        let id = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
        let claude = home.join("projects").join(claude_slug(cwd));
        fs::create_dir_all(&claude).unwrap();
        fs::write(
            claude.join(format!("{id}.jsonl")),
            format!(r#"{{"type":"user","sessionId":"{id}","cwd":"/w/KEN-7"}}"#),
        )
        .unwrap();
        let day = home.join("sessions").join("2026").join("11").join("03");
        fs::create_dir_all(&day).unwrap();
        fs::write(
            day.join(format!("rollout-a-{id}.jsonl")),
            format!(
                r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"/w/OTHER","parent_thread_id":null,"source":"cli"}}}}"#
            ),
        )
        .unwrap();
        let copilot = home.join("session-state").join(id);
        fs::create_dir_all(&copilot).unwrap();
        fs::write(
            copilot.join("workspace.yaml"),
            format!("id: {id}\ncwd: /w/KEN-7\n"),
        )
        .unwrap();
        fs::write(
            copilot.join("events.jsonl"),
            "{\"type\":\"user.message\"}\n",
        )
        .unwrap();
        assert_eq!(
            resume_owner(Harness::Claude, &home, cwd, id),
            Reading::Live(Some(cwd.to_path_buf()))
        );
        assert_eq!(
            resume_owner(Harness::Codex, &home, Path::new(""), id),
            Reading::Live(Some(PathBuf::from("/w/OTHER"))),
            "the rollout names the directory that owns it"
        );
        assert_eq!(
            resume_owner(Harness::Copilot, &home, Path::new(""), id),
            Reading::Live(Some(cwd.to_path_buf()))
        );
        assert_eq!(resume_owner(Harness::Pi, &home, cwd, id), Reading::Gone);
        assert_eq!(
            resume_owner(Harness::Codex, &home, Path::new(""), "other-id"),
            Reading::Gone
        );
        fs::write(
            day.join("rollout-b-child.jsonl"),
            r#"{"type":"session_meta","payload":{"id":"child","cwd":"/w/KEN-7","parent_thread_id":"L","source":"cli"}}"#,
        )
        .unwrap();
        assert_eq!(
            resume_owner(Harness::Codex, &home, Path::new(""), "child"),
            Reading::Gone,
            "a file that is no lead is no session to resume"
        );
        fs::write(claude.join("short.jsonl"), "{}\n").unwrap();
        assert_eq!(
            resume_owner(Harness::Claude, &home, cwd, "short"),
            Reading::Live(None),
            "a Claude file with no row yet is the directory's own"
        );
    }
}
