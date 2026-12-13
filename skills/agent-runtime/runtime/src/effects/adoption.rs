//! The adoption's one store write: the controller record a hand-opened
//! controller's adoption writes or heals, on the pane read only this
//! module's reader mints.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Recorded, predecessor_identity};
use crate::accounts::wall::canon;
use crate::controller::views::PERMISSION_UNREAD;
use crate::controller::{
    AdoptController, AdoptionHostRead, AdoptionRead, ControllerAdopted, HERDR_BINDING, MEMBER,
    Overseer, record_home_mode,
};
use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::intent::Intent;
use crate::journal;
use crate::record::{self, Document, Locking};
use crate::settings::Judged;

/// Apply an adoption: the one transition of the read-then-record
/// `adopt-controller`, on the identity the effects read in the pane. The
/// read travels as the token only the operation module mints from its own
/// pane read, so no caller supplies
/// adoption evidence. The adopted controller's seat on the account its
/// record names is recorded under `account_state` before the record is
/// written, so a seat that cannot be recorded refuses the adoption.
/// `permission_unread` is why the controller's permission could not be
/// read, recorded in place of its posture.
pub(super) fn apply_adoption(
    path: &Path,
    r: &AdoptController,
    read: &Recorded<AdoptionRead>,
    permission_unread: Option<&str>,
    expected: Option<&Overseer>,
    account_state: &Judged<PathBuf>,
    locking: Locking,
) -> Result<ControllerAdopted> {
    journal::journal_kind(path, "adopt-controller")?;
    let read_doc = record::read_document(path)?.ok_or_else(|| Error::RecordMissing {
        path: path.to_path_buf(),
    })?;
    if matches!(read.evidence().host, AdoptionHostRead::Herdr(_))
        && record::field::<Overseer>(path, &read_doc, MEMBER)?.as_ref() != expected
    {
        return Err(Error::refused("hc-adoption-predecessor-moved", &[]));
    }
    let mut doc = read_doc.clone();
    let adopted = adopt_controller(path, &mut doc, r, read.evidence(), permission_unread)?;
    let adopted_record: Option<Overseer> = record::field(path, &doc, MEMBER)?;
    if let Some(account) = adopted_record
        .as_ref()
        .and_then(|o| o.extra.get("account"))
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
    {
        crate::group::seat(
            &account_state.get()?,
            path,
            &read.evidence().identity,
            account,
        )?;
    }
    record::store(path, &read_doc, &doc, locking)?;
    Ok(adopted)
}

pub(super) fn refuse_open(intents: &[Intent]) -> Result<()> {
    if let Some(intent) = intents.iter().find(|i| i.open() && i.op.on_controller()) {
        return Err(Error::IntentOpen {
            intent: intent.id.clone(),
            op: intent.op.word(),
            target: intent.target.clone(),
        });
    }
    Ok(())
}

/// The record a hand-opened controller's adoption writes, or heals. The
/// same pane on the same server keeps its record and its
/// generation: every launch field the request names replaces the recorded
/// one, a field it leaves out is kept, and the native `session_id` is the
/// request's or none, so a session resumed under a new id in the same pane
/// binds that id at its next hook run; the identity read in the pane is
/// written as the active one, and `pending`, `exit` and `off` are dropped.
/// Another session's record, or none, is replaced by this session's at the
/// next generation, with the fields of the session that ended left out. A
/// Claude home the read settled is recorded with its mode; otherwise the
/// request's home with none, so a mode never outlives the process it was
/// read for. A permission the adoption could not read is recorded as its
/// cause, `permission_unread`, with no posture; a posture it read, or an
/// adoption into a harness whose posture no stated mode decides, drops that
/// cause.
fn adopt_controller(
    path: &Path,
    doc: &mut Document,
    r: &AdoptController,
    read: &AdoptionRead,
    permission_unread: Option<&str>,
) -> Result<ControllerAdopted> {
    refuse_open(&journal::intents_matching(path, doc, Intent::open)?)?;
    let current: Option<Overseer> = record::field(path, doc, MEMBER)?;
    let prior_generation = current.as_ref().and_then(|o| o.generation).unwrap_or(0);
    let home = match &read.home {
        Some(kept) => Some(kept.home.display().to_string()),
        None => r.home.clone().or_else(|| r.account.clone()),
    };
    let home_mode = read.home.as_ref().map(|kept| !kept.named);
    let rows = r.session_rows.as_ref().map(|p| p.display().to_string());
    if read.same {
        let record = record::object_mut(path, doc, MEMBER)?;
        // A cwd-less adoption can heal a pane after its process was replaced.
        // The prior process's rows binding cannot stand for the replacement.
        if rows.is_none()
            && current.as_ref().and_then(predecessor_identity).as_ref() != Some(&read.identity)
        {
            record::delete(record, "session_rows");
        }
        let generation = prior_generation.max(1);
        record::set(record, "generation", generation);
        match &read.host {
            AdoptionHostRead::Tmux {
                server_start,
                socket,
                ..
            } => {
                record::set(record, "server_start", *server_start);
                record::set(record, "server_socket", socket.as_str());
                record::set(record, "harness_pid", read.identity.pid);
                record::set(record, "harness_start", read.identity.start.as_str());
            }
            AdoptionHostRead::Herdr(binding) => {
                record::set(record, "runtime", "herdr");
                record::set(record, HERDR_BINDING, json!(binding));
            }
        }
        record::set(record, "harness", r.harness.as_str());
        for (key, value) in [
            ("account", &r.account),
            ("home", &home),
            ("model", &r.model),
            ("effort", &r.effort),
            ("cwd", &r.cwd),
            ("session_rows", &rows),
        ] {
            if let Some(value) = value {
                record::set(record, key, value.as_str());
            }
        }
        record_home_mode(record, home_mode);
        record::set(record, "session_id", json!(r.session_id));
        for (key, value) in adopted_posture(path, r)? {
            record::set(record, key, value);
        }
        match permission_unread {
            Some(cause) => {
                record::delete(record, "permission");
                record::set(record, PERMISSION_UNREAD, cause);
            }
            None if r.permission.is_some() || !states_mode(&r.harness) => {
                record::delete(record, PERMISSION_UNREAD);
            }
            None => {}
        }
        for key in ["pending", "exit", "off"] {
            record::delete(record, key);
        }
        // A controller now runs on the adopted account, which proves it:
        // a failed attempt's mark on it no longer stands.
        if let (Some(account), Some(Value::Array(marked))) =
            (&r.account, record.get_mut("unproved"))
        {
            marked.retain(|entry| {
                entry
                    .get("account")
                    .and_then(Value::as_str)
                    .is_none_or(|marked| canon(marked) != canon(account))
            });
        }
        return Ok(ControllerAdopted {
            generation,
            healed: true,
            notices: Vec::new(),
        });
    }
    let generation = prior_generation + 1;
    let mut record = json!({
        "generation": generation,
        "session_rows": rows,
        "session_id": r.session_id,
        "harness": r.harness,
        "account": r.account,
        "home": home,
        "model": r.model,
        "effort": r.effort,
        "cwd": r.cwd,
    });
    match &read.host {
        AdoptionHostRead::Tmux {
            server,
            server_start,
            socket,
            window,
        } => {
            record["runtime"] = json!("tmux");
            record["server"] = json!(server.to_string());
            record["server_start"] = json!(server_start);
            record["server_socket"] = json!(socket);
            record["pane"] = json!(r.pane);
            record["window"] = json!(window);
            record["harness_pid"] = json!(read.identity.pid);
            record["harness_start"] = json!(read.identity.start);
        }
        AdoptionHostRead::Herdr(binding) => {
            record["runtime"] = json!("herdr");
            record[HERDR_BINDING] = json!(binding);
        }
    }
    for (key, value) in adopted_posture(path, r)? {
        record[key] = value;
    }
    if let Some(cause) = permission_unread {
        record[PERMISSION_UNREAD] = json!(cause);
    }
    if let Some(implicit) = home_mode {
        record["home_implicit"] = json!(implicit);
    }
    record::set(doc, MEMBER, record);
    Ok(ControllerAdopted {
        generation,
        healed: false,
        notices: Vec::new(),
    })
}

/// Whether the harness `name` names has its posture read from the mode its
/// rows state ([`crate::controller::views::Record::posture`]).
fn states_mode(name: &str) -> bool {
    match Harness::parse(name) {
        Some(Harness::Claude) => true,
        Some(Harness::Codex | Harness::Copilot | Harness::Pi) | None => false,
    }
}

/// The posture fields an adoption names, in the form a confirmed
/// succession records them, which `Caller::of` reads with no default.
fn adopted_posture(path: &Path, r: &AdoptController) -> Result<Vec<(&'static str, Value)>> {
    let mut fields = Vec::new();
    if let Some(permission) = r.permission {
        let value = serde_json::to_value(permission).map_err(|source| Error::Json {
            path: path.to_path_buf(),
            source,
        })?;
        fields.push(("permission", value));
    }
    if let Some(words) = &r.extra_args {
        fields.push(("extra_args", json!(words)));
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;
    use crate::process::Identity;

    const LOCK: Locking = Locking::FLOCK;

    fn object(path: &Path) -> Document {
        match serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap() {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    /// A healing adoption proves the account it names: the record's
    /// `unproved` mark on that account goes, in any spelling of its
    /// directory, and a mark on another account stays.
    #[test]
    fn a_healing_adoption_drops_the_unproved_mark_on_the_account_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(record::FLEET_FILE_NAME);
        let mut fleet: Value = serde_json::from_str(super::super::testing::FLEET).unwrap();
        let mark = |account: &str| {
            json!({"account": account, "note": "successor-not-ready", "cause": null,
                   "at": "2026-01-29T15:20:00Z"})
        };
        fleet[MEMBER]["unproved"] = json!([mark("/a/x/"), mark("/a/y")]);
        fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let request = AdoptController {
            pane: "%7".into(),
            terminal: None,
            socket: None,
            harness: "claude".into(),
            session_id: None,
            account: Some("/a/x".into()),
            home: None,
            model: None,
            effort: None,
            cwd: None,
            session_rows: None,
            permission: None,
            extra_args: None,
        };
        let read = Recorded::planted(AdoptionRead {
            home: None,
            identity: Identity {
                pid: 5151,
                start: "ticks:5151".into(),
            },
            host: AdoptionHostRead::Tmux {
                server: 41020,
                server_start: 1_769_590_000,
                socket: "/tmp/tmux-1000/default".into(),
                window: "@3".into(),
            },
            same: true,
        });
        let seats = Judged::of("account-state", Ok(dir.path().join("accounts")));
        assert!(
            apply_adoption(&path, &request, &read, None, None, &seats, LOCK)
                .unwrap()
                .healed
        );
        assert_eq!(object(&path)[MEMBER]["unproved"], json!([mark("/a/y")]));
    }

    /// The adoption transition on the identity the effects read: the same
    /// pane on the same server is healed in place (fields filled only where
    /// empty, the identity written, `exit` and `off` dropped); another
    /// session's record is replaced at the next generation with none of the
    /// ended session's fields; an open controller intent refuses.
    #[test]
    fn adopt_controller_heals_its_own_pane_and_replaces_another_sessions_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(record::FLEET_FILE_NAME);
        let request = AdoptController {
            pane: "%7".into(),
            terminal: None,
            socket: None,
            harness: "claude".into(),
            session_id: Some("fresh-session".into()),
            account: Some("/a/x".into()),
            home: None,
            model: Some("m".into()),
            effort: None,
            cwd: Some("/r".into()),
            session_rows: Some("/r/tmp/lane-mail/overseer/session-41020-7.jsonl".into()),
            permission: None,
            extra_args: None,
        };
        let read = |same: bool| {
            Recorded::planted(AdoptionRead {
                home: None,
                identity: Identity {
                    pid: 5151,
                    start: "ticks:5151".into(),
                },
                host: AdoptionHostRead::Tmux {
                    server: 41020,
                    server_start: 1_769_590_000,
                    socket: "/tmp/tmux-1000/default".into(),
                    window: "@3".into(),
                },
                same,
            })
        };
        // Heal: the record names %7 on 41020 and keeps its generation;
        // every field the request names replaces the recorded one, the
        // binding is the request's, the identity written, and the ended
        // session's `exit`, a standing `off` and a stale `pending` dropped.
        let healed_from = super::super::testing::FLEET.replacen(
            "\"session_id\": \"0f3d2c1b-9a8e-4d7c-b6a5-443322110000\",\n    \"harness_pid\": \"41388\"",
            "\"session_id\": \"before-resume\",\n    \"exit\": {\"status\": 0}, \"off\": {\"at\": \"x\"}, \"pending\": {\"harness\": \"claude\"},\n    \"harness_pid\": \"41388\"",
            1,
        );
        fs::write(&path, &healed_from).unwrap();
        let seats = Judged::of("account-state", Ok(dir.path().join("accounts")));
        let a = apply_adoption(&path, &request, &read(true), None, None, &seats, LOCK).unwrap();
        assert!(a.healed);
        assert_eq!(a.generation, 3);
        // The adopted controller's seat is on the account its record names,
        // its harness the identity read in the pane.
        let live = |id: &Identity| match id.pid {
            5151 => crate::reading::Reading::Live(id.clone()),
            _ => crate::reading::Reading::Gone,
        };
        assert_eq!(
            crate::group::seats(&dir.path().join("accounts"), Some(&path), &live)
                .unwrap()
                .own,
            Some(("/a/x".to_owned(), true))
        );
        let after = object(&path)[MEMBER].clone();
        assert_eq!(after["harness"], json!("claude"));
        assert_eq!(after["account"], json!("/a/x"), "the request's");
        assert_eq!(after["home"], json!("/a/x"), "the request's account");
        assert_eq!(after["model"], json!("m"), "the request's");
        assert_eq!(after["cwd"], json!("/r"), "the request's");
        assert_eq!(
            after["session_rows"],
            json!("/r/tmp/lane-mail/overseer/session-41020-7.jsonl")
        );
        assert_eq!(after["session_id"], json!("fresh-session"));
        assert_eq!(after["harness_pid"], json!(5151));
        assert_eq!(after["harness_start"], json!("ticks:5151"));
        for gone in ["exit", "off", "pending"] {
            assert!(after.get(gone).is_none(), "{gone} dropped: {after}");
        }
        // A heal naming no model, effort or binding keeps the recorded
        // model and effort and clears the binding.
        fs::write(&path, &healed_from).unwrap();
        let bare = AdoptController {
            session_id: None,
            model: None,
            ..request.clone()
        };
        apply_adoption(&path, &bare, &read(true), None, None, &seats, LOCK).unwrap();
        let after = object(&path)[MEMBER].clone();
        assert_eq!(after["model"], json!("claude-opus-5-5"), "kept");
        assert_eq!(after["session_id"], Value::Null, "cleared");
        // Replace: another session's record goes, the new one is written
        // at the next generation with the request's identity.
        fs::write(&path, super::super::testing::FLEET).unwrap();
        let a = apply_adoption(&path, &request, &read(false), None, None, &seats, LOCK).unwrap();
        assert!(!a.healed);
        assert_eq!(a.generation, 4);
        let after = object(&path)[MEMBER].clone();
        assert_eq!(
            after,
            json!({
                "runtime": "tmux",
                "generation": 4,
                "server": "41020",
                "server_start": 1_769_590_000,
                "server_socket": "/tmp/tmux-1000/default",
                "pane": "%7",
                "window": "@3",
                "session_rows": "/r/tmp/lane-mail/overseer/session-41020-7.jsonl",
                "session_id": "fresh-session",
                "harness_pid": 5151,
                "harness_start": "ticks:5151",
                "harness": "claude",
                "account": "/a/x",
                "home": "/a/x",
                "model": "m",
                "effort": null,
                "cwd": "/r",
            })
        );
        // An open controller intent refuses.
        let mut fleet: Value = serde_json::from_str(super::super::testing::FLEET).unwrap();
        fleet["intents"] = json!([{
            "id": "request-transfer:overseer:3:1-1", "op": "request-transfer",
            "target": "overseer:3", "created_at": "2026-01-29T15:20:00Z",
            "outcome": "not-started",
            "obligations": {"standing": [{"kind": "tmux-transfer", "role": "runner", "progress": {"stop": {"state": "unsent"}}}]}
        }]);
        fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let err =
            apply_adoption(&path, &request, &read(false), None, None, &seats, LOCK).unwrap_err();
        assert_eq!(err.key(), "intent-open");
    }

    /// An adoption records the permission it could not read as its cause,
    /// with no posture, and drops a standing cause where it reads a posture
    /// or adopts a harness whose posture no stated mode decides. Each row is the
    /// adopted harness, the posture it read, the cause it could not read
    /// by, whether the pane is the one recorded, and the record's
    /// `permission` and `permission_unread` after.
    #[test]
    fn an_adoption_records_the_unread_cause_and_drops_it_where_no_cause_stands() {
        use crate::launch::Permission;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(record::FLEET_FILE_NAME);
        let mut standing: Value = serde_json::from_str(super::super::testing::FLEET).unwrap();
        standing[MEMBER]["permission"] = json!("bypass");
        standing[MEMBER][PERMISSION_UNREAD] = json!("mode-unreported");
        let read = |same: bool| {
            Recorded::planted(AdoptionRead {
                home: None,
                identity: Identity {
                    pid: 5151,
                    start: "ticks:5151".into(),
                },
                host: AdoptionHostRead::Tmux {
                    server: 41020,
                    server_start: 1_769_590_000,
                    socket: "/tmp/tmux-1000/default".into(),
                    window: "@3".into(),
                },
                same,
            })
        };
        let native = Some((Permission::Native, vec!["--permission-mode", "plan"]));
        type Row<'a> = (
            &'a str,
            &'a str,
            Option<(Permission, Vec<&'a str>)>,
            Option<&'a str>,
            bool,
            Value,
            Value,
        );
        let rows: [Row; 7] = [
            (
                "unread heal",
                "claude",
                None,
                Some("rows-unrecorded"),
                true,
                Value::Null,
                json!("rows-unrecorded"),
            ),
            (
                "unread replace",
                "claude",
                None,
                Some("conversation-mismatch"),
                false,
                Value::Null,
                json!("conversation-mismatch"),
            ),
            (
                "read heal",
                "claude",
                native.clone(),
                None,
                true,
                json!("native"),
                Value::Null,
            ),
            (
                "read replace",
                "claude",
                native,
                None,
                false,
                json!("native"),
                Value::Null,
            ),
            (
                "into copilot",
                "copilot",
                None,
                None,
                true,
                json!("bypass"),
                Value::Null,
            ),
            (
                "into codex",
                "codex",
                None,
                None,
                true,
                json!("bypass"),
                Value::Null,
            ),
            (
                "record kept",
                "claude",
                None,
                None,
                true,
                json!("bypass"),
                json!("mode-unreported"),
            ),
        ];
        for (case, harness, posture, cause, same, permission, unread) in rows {
            fs::write(&path, serde_json::to_vec(&standing).unwrap()).unwrap();
            let (stated, words) = posture.map_or((None, None), |(permission, words)| {
                (
                    Some(permission),
                    Some(words.into_iter().map(str::to_owned).collect()),
                )
            });
            let request = AdoptController {
                pane: "%7".into(),
                terminal: None,
                socket: None,
                harness: harness.into(),
                session_id: Some("s1".into()),
                account: Some("/a/x".into()),
                home: None,
                model: None,
                effort: None,
                cwd: None,
                session_rows: None,
                permission: stated,
                extra_args: words,
            };
            let seats = Judged::of("account-state", Ok(dir.path().join("accounts")));
            apply_adoption(&path, &request, &read(same), cause, None, &seats, LOCK).unwrap();
            let after = object(&path)[MEMBER].clone();
            assert_eq!(
                after.get("permission").cloned().unwrap_or(Value::Null),
                permission,
                "{case}: {after}"
            );
            assert_eq!(
                after.get(PERMISSION_UNREAD).cloned().unwrap_or(Value::Null),
                unread,
                "{case}: {after}"
            );
        }
    }
}
