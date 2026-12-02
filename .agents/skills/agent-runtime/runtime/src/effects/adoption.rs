//! The adoption's one store write: the controller record a hand-opened
//! controller's adoption writes or heals, on the pane read only this
//! module's reader mints.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::Recorded;
use crate::accounts::wall::canon;
use crate::controller::{
    AdoptController, AdoptionRead, ControllerAdopted, MEMBER, Overseer, PERMISSION_UNREAD,
    record_home_mode, record_permission_unread,
};
use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::journal::{self, intents};
use crate::record::{self, Document, Locking};
use crate::settings::Judged;

pub(super) enum PermissionUpdate {
    Keep,
    Known,
    Unread(&'static str),
}

impl PermissionUpdate {
    fn apply(self, record: &mut Document) {
        match self {
            Self::Keep if record.contains_key(PERMISSION_UNREAD) => {
                record::set(record, "permission", Value::Null);
            }
            Self::Keep => {}
            Self::Known => {
                record::delete(record, PERMISSION_UNREAD);
            }
            Self::Unread(cause) => record_permission_unread(record, cause),
        }
    }
}

/// Apply an adoption: the one transition of the read-then-record
/// `adopt-controller`, on the identity the effects read in the pane. The
/// read travels as the token only the operation module mints from its own
/// pane read, so no caller supplies
/// adoption evidence. The adopted controller's seat on the account its
/// record names is recorded under `account_state` before the record is
/// written, so a seat that cannot be recorded refuses the adoption.
pub(super) fn apply_adoption(
    path: &Path,
    r: &AdoptController,
    read: &Recorded<AdoptionRead>,
    permission: PermissionUpdate,
    account_state: &Judged<PathBuf>,
    locking: Locking,
) -> Result<ControllerAdopted> {
    journal::journal_kind(path, "adopt-controller")?;
    let read_doc = record::read_document(path)?.ok_or_else(|| Error::RecordMissing {
        path: path.to_path_buf(),
    })?;
    let mut doc = read_doc.clone();
    let adopted = adopt_controller(path, &mut doc, r, read.evidence(), permission)?;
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
/// read for.
fn adopt_controller(
    path: &Path,
    doc: &mut Document,
    r: &AdoptController,
    read: &AdoptionRead,
    permission: PermissionUpdate,
) -> Result<ControllerAdopted> {
    let intents = intents(path, doc)?;
    if let Some(intent) = intents.iter().find(|i| i.open() && i.op.on_controller()) {
        return Err(Error::IntentOpen {
            intent: intent.id.clone(),
            op: intent.op.word(),
            target: intent.target.clone(),
        });
    }
    let current: Option<Overseer> = record::field(path, doc, MEMBER)?;
    // A pane is reused. Its prior missing report belongs to the Claude
    // process the record identified before this adoption changes it.
    let same_session = read.same
        && r.harness == Harness::Claude.name()
        && current.as_ref().is_some_and(|prior| {
            prior.extra.get("harness").and_then(Value::as_str) == Some(Harness::Claude.name())
                && super::predecessor_identity(prior)
                    .is_some_and(|identity| identity == read.identity)
                && r.session_id
                    .as_ref()
                    .zip(prior.session_id.as_ref())
                    .is_none_or(|(new, old)| new == old)
        });
    let permission = match permission {
        PermissionUpdate::Keep if !same_session => PermissionUpdate::Known,
        update @ (PermissionUpdate::Keep
        | PermissionUpdate::Known
        | PermissionUpdate::Unread(_)) => update,
    };
    let prior_generation = current.as_ref().and_then(|o| o.generation).unwrap_or(0);
    let home = match &read.home {
        Some(kept) => Some(kept.home.display().to_string()),
        None => r.home.clone().or_else(|| r.account.clone()),
    };
    let home_mode = read.home.as_ref().map(|kept| !kept.named);
    let rows = r.session_rows.as_ref().map(|p| p.display().to_string());
    if read.same {
        let record = record::object_mut(path, doc, MEMBER)?;
        let generation = prior_generation.max(1);
        record::set(record, "generation", generation);
        record::set(record, "server_start", read.server_start);
        record::set(record, "server_socket", read.socket.as_str());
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
        record::set(record, "harness_pid", read.identity.pid);
        record::set(record, "harness_start", read.identity.start.as_str());
        for (key, value) in adopted_posture(path, r)? {
            record::set(record, key, value);
        }
        permission.apply(record);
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
        "runtime": "tmux",
        "generation": generation,
        "server": read.server.to_string(),
        "server_start": read.server_start,
        "server_socket": read.socket,
        "pane": r.pane,
        "window": read.window,
        "session_rows": rows,
        "session_id": r.session_id,
        "harness_pid": read.identity.pid,
        "harness_start": read.identity.start,
        "harness": r.harness,
        "account": r.account,
        "home": home,
        "model": r.model,
        "effort": r.effort,
        "cwd": r.cwd,
    });
    for (key, value) in adopted_posture(path, r)? {
        record[key] = value;
    }
    if let Some(implicit) = home_mode {
        record["home_implicit"] = json!(implicit);
    }
    permission.apply(
        record
            .as_object_mut()
            .expect("the adopted controller object"),
    );
    record::set(doc, MEMBER, record);
    Ok(ControllerAdopted {
        generation,
        healed: false,
        notices: Vec::new(),
    })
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

    #[test]
    fn unread_permission_belongs_to_the_adopted_claude_process() {
        let mut fleet: Document = serde_json::from_str(super::super::testing::FLEET).unwrap();
        let previous = fleet.get_mut(MEMBER).unwrap().as_object_mut().unwrap();
        previous.insert("harness".into(), json!("claude"));
        previous.insert("harness_pid".into(), json!(5151));
        previous.insert("harness_start".into(), json!("ticks:5151"));
        record_permission_unread(previous, "permission-observation-absent");

        let prior_session = fleet[MEMBER]["session_id"].as_str().unwrap();
        for (harness, start, session, keep) in [
            ("claude", "ticks:5151", prior_session, true),
            ("claude", "ticks:5152", prior_session, false),
            ("claude", "ticks:5151", "another-conversation", false),
            ("codex", "ticks:5151", prior_session, false),
        ] {
            let mut doc = fleet.clone();
            let request = AdoptController {
                pane: "%7".into(),
                socket: None,
                harness: harness.into(),
                session_id: Some(session.into()),
                account: None,
                home: None,
                model: None,
                effort: None,
                cwd: None,
                session_rows: None,
                permission: Some(crate::launch::Permission::Native),
                extra_args: None,
            };
            let read = AdoptionRead {
                home: None,
                identity: Identity {
                    pid: 5151,
                    start: start.into(),
                },
                server: 41020,
                server_start: 1_769_590_000,
                socket: "/tmp/tmux-1000/default".into(),
                window: "@3".into(),
                same: true,
            };
            let adopted = adopt_controller(
                Path::new(record::FLEET_FILE_NAME),
                &mut doc,
                &request,
                &read,
                PermissionUpdate::Keep,
            )
            .unwrap();
            assert!(adopted.healed);
            let after = &doc[MEMBER];
            assert_eq!(after["harness"], harness);
            if keep {
                assert_eq!(after["permission"], Value::Null);
                assert_eq!(after[PERMISSION_UNREAD], "permission-observation-absent");
            } else {
                assert_eq!(after["permission"], "native");
                assert!(after.get(PERMISSION_UNREAD).is_none());
            }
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
            server: 41020,
            server_start: 1_769_590_000,
            socket: "/tmp/tmux-1000/default".into(),
            window: "@3".into(),
            same: true,
        });
        let seats = Judged::of("account-state", Ok(dir.path().join("accounts")));
        assert!(
            apply_adoption(&path, &request, &read, PermissionUpdate::Keep, &seats, LOCK)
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
                server: 41020,
                server_start: 1_769_590_000,
                socket: "/tmp/tmux-1000/default".into(),
                window: "@3".into(),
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
        let a = apply_adoption(
            &path,
            &request,
            &read(true),
            PermissionUpdate::Keep,
            &seats,
            LOCK,
        )
        .unwrap();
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
        apply_adoption(
            &path,
            &bare,
            &read(true),
            PermissionUpdate::Keep,
            &seats,
            LOCK,
        )
        .unwrap();
        let after = object(&path)[MEMBER].clone();
        assert_eq!(after["model"], json!("claude-opus-5-5"), "kept");
        assert_eq!(after["session_id"], Value::Null, "cleared");
        // Replace: another session's record goes, the new one is written
        // at the next generation with the request's identity.
        fs::write(&path, super::super::testing::FLEET).unwrap();
        let a = apply_adoption(
            &path,
            &request,
            &read(false),
            PermissionUpdate::Keep,
            &seats,
            LOCK,
        )
        .unwrap();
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
            "outcome": "not-started"
        }]);
        fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let err = apply_adoption(
            &path,
            &request,
            &read(false),
            PermissionUpdate::Keep,
            &seats,
            LOCK,
        )
        .unwrap_err();
        assert_eq!(err.key(), "intent-open");
    }
}
