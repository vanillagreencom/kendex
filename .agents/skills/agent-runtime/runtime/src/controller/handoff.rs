//! The handoff's snapshot under its generation header: the one writer of
//! the `Start here: <UTC> generation=<N>` line a live transfer is admitted
//! on. The opener names what its body may not hold and amends the text
//! before the header is put on it.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::journal::Env;
use crate::record;

use super::MEMBER;

/// What the opener adds to the snapshot: a body line it refuses as a record
/// that belongs elsewhere, with the record's kind and its home, and its own
/// amendment of the composed text, read once the body passed every check.
pub struct Opener<'a> {
    pub misplaced: &'a dyn Fn(&str) -> Option<(&'static str, &'static str)>,
    pub amend: &'a dyn Fn(&str) -> Result<String>,
}

/// The installed snapshot and the size of the file it replaced, if any.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Written {
    pub path: String,
    pub generation: u64,
    pub written_at: String,
    pub bytes: usize,
    pub replaced_bytes: Option<u64>,
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    Error::refused(key, fields)
}

/// The handoff at `handoff` replaced by the `Start here: <UTC>
/// generation=<N>` header, the record's controller generation, over the
/// prepared body at `body`, amended by the opener. `keep_prior` keeps
/// the installed snapshot's content, its old header dropped, ahead of the
/// body, as a recovery that writes no fresh State does. The body is the
/// caller's session scratch: a link, an empty or irregular file, the
/// installed handoff itself, a `Start here:` line, and a line under
/// `## Progress log` the opener names as a record that belongs elsewhere are
/// refused. The write is a private staged file renamed over the
/// handoff, so a failure leaves the installed snapshot as it stood.
pub fn write(
    path: &Path,
    body: &Path,
    handoff: &Path,
    keep_prior: bool,
    opener: &Opener,
    env: &Env,
    locking: record::Locking,
) -> Result<Written> {
    let generation = fleet_generation(path)?.ok_or_else(|| stale(handoff, "unknown", None))?;
    let prior = if keep_prior {
        Prior::Keep
    } else {
        Prior::Replace
    };
    let prepared = prepare(body, handoff, generation, prior, opener, env)?;
    record::locked(path, locking, || {
        let found = fleet_generation(path)?;
        if found != Some(generation) {
            return Err(stale(handoff, &generation.to_string(), found));
        }
        prepared.install()
    })
}

fn fleet_generation(path: &Path) -> Result<Option<u64>> {
    Ok(record::read_document(path)?.and_then(|doc| doc.get(MEMBER)?.get("generation")?.as_u64()))
}

fn stale(path: &Path, expected: &str, found: Option<u64>) -> Error {
    refused(
        "handoff-stale",
        &[
            ("path", &path.display().to_string()),
            ("expected", expected),
            (
                "found",
                &found.map_or_else(|| "none".to_owned(), |n| n.to_string()),
            ),
        ],
    )
}

/// The snapshot a fresh model recovery installs at the fleet commit's
/// successful compare, before its authorization is reserved.
pub fn prepare_recovery(
    body: &Path,
    handoff: &Path,
    generation: u64,
    identity: &serde_json::Value,
    opener: &Opener,
    env: &Env,
) -> Result<Prepared> {
    let digest = Sha256::digest(identity.to_string().as_bytes());
    let marker = format!(
        "<!-- kendex-model-recovery:v1 {} -->",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    prepare(
        body,
        handoff,
        generation,
        Prior::Recovery(marker),
        opener,
        env,
    )
}

enum Prior {
    Replace,
    Keep,
    Recovery(String),
}

pub struct Prepared {
    stage: Option<PathBuf>,
    destination: PathBuf,
    expected: Option<Destination>,
    written: Written,
}

impl Prepared {
    #[allow(
        clippy::disallowed_methods,
        reason = "the handoff writer installs its own exclusive, synced file over the destination it prepared"
    )]
    pub(crate) fn install(mut self) -> Result<Written> {
        if destination_stamp(&self.destination)? != self.expected {
            return Err(write_failed(&self.destination, "destination-changed"));
        }
        if let Some(stage) = &self.stage {
            #[cfg(test)]
            tests::before_rename();
            std::fs::rename(stage, &self.destination)
                .map_err(|_| write_failed(&self.destination, "rename"))?;
            self.stage = None;
        }
        Ok(self.written.clone())
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(stage) = &self.stage {
            let _ = std::fs::remove_file(stage);
        }
    }
}

#[derive(PartialEq, Eq)]
struct Destination {
    dev: u64,
    ino: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

fn destination_stamp(path: &Path) -> Result<Option<Destination>> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(Destination {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })),
        Ok(_) => Err(write_failed(path, "destination-type")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(write_failed(path, "destination-type")),
    }
}

fn write_failed(path: &Path, step: &str) -> Error {
    refused(
        "handoff-write-failed",
        &[("path", &path.display().to_string()), ("step", step)],
    )
}

fn prepare(
    body: &Path,
    handoff: &Path,
    generation: u64,
    prior: Prior,
    opener: &Opener,
    env: &Env,
) -> Result<Prepared> {
    let invalid = |reason: &str| {
        refused(
            "handoff-body-invalid",
            &[("path", &body.display().to_string()), ("reason", reason)],
        )
    };
    let failed = |step| write_failed(handoff, step);
    let meta = std::fs::symlink_metadata(body).map_err(|_| invalid("not-nonempty-regular"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(invalid("not-nonempty-regular"));
    }
    let body_parent = body
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::canonicalize(body_parent).map_err(|_| invalid("parent"))?;
    let parent = handoff
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|_| failed("mkdir"))?;
    let parent = std::fs::canonicalize(parent).map_err(|_| failed("parent"))?;
    let leaf = handoff.file_name().ok_or_else(|| failed("leaf"))?;
    let destination = parent.join(leaf);
    let expected = destination_stamp(&destination)?;
    if expected.is_some() && same_file(body, &destination) {
        return Err(invalid("installed-handoff"));
    }
    let payload = std::fs::read_to_string(body).map_err(|_| failed("body-read"))?;
    if payload.lines().any(|l| l.starts_with("Start here:")) {
        return Err(invalid("header"));
    }
    let mut in_log = false;
    for (n, line) in payload.lines().enumerate() {
        if line == "## Progress log" {
            in_log = true;
            continue;
        }
        if line.starts_with("## ") {
            in_log = false;
        }
        if in_log && let Some((kind, home)) = (opener.misplaced)(line) {
            return Err(refused(
                "handoff-body-invalid",
                &[
                    ("path", &body.display().to_string()),
                    ("reason", &format!("progress-log-{kind}")),
                    ("line", &(n + 1).to_string()),
                    ("home", home),
                ],
            ));
        }
    }
    let mut text = String::new();
    let at = env.iso();
    let written = |bytes, replaced_bytes| Written {
        path: destination.display().to_string(),
        generation,
        written_at: at.clone(),
        bytes,
        replaced_bytes,
    };
    if !matches!(prior, Prior::Replace) && expected.is_some() {
        let standing = std::fs::read_to_string(&destination).map_err(|_| failed("prior-read"))?;
        let mut rows = standing.lines();
        let first = rows.next().unwrap_or("");
        // A fleet write can fail after the snapshot is installed. A retry
        // of this exact launch and model check keeps the installed bytes.
        if let Prior::Recovery(marker) = &prior
            && first.starts_with("Start here:")
            && first.ends_with(&format!(" generation={generation}"))
            && standing.lines().any(|line| line == marker)
        {
            return Ok(Prepared {
                stage: None,
                written: written(standing.len(), None),
                destination,
                expected,
            });
        } else if !first.starts_with("Start here:") {
            text.push_str(first);
            text.push('\n');
        }
        for row in rows {
            text.push_str(row);
            text.push('\n');
        }
        text.push('\n');
    }
    if let Prior::Recovery(marker) = prior {
        text.push_str(&marker);
        text.push('\n');
    }
    text.push_str(&payload);
    let amended = (opener.amend)(&text)?;
    let complete = format!("Start here: {at} generation={generation}\n\n{amended}");
    static STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // Each fetch reserves a distinct filename within this process. No
    // memory is published through the counter, so no ordering is needed.
    let stage = parent.join(format!(
        ".handoff.{}-{}",
        std::process::id(),
        STAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)
        .map_err(|_| failed("mktemp"))?;
    let prepared = Prepared {
        stage: Some(stage),
        written: written(complete.len(), expected.as_ref().map(|stamp| stamp.len)),
        expected,
        destination,
    };
    file.write_all(complete.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| failed("body-write"))?;
    Ok(prepared)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn before_rename() {
        if let Some(check) = BEFORE_RENAME.with(|slot| slot.borrow_mut().take()) {
            check();
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture enters the journal commit path with a competing prepared snapshot"
    )]
    fn explicit_snapshot_holds_the_fleet_lock_at_rename() {
        use crate::record::Locking;

        let dir = tempfile::tempdir().unwrap();
        let fleet = dir.path().join(record::FLEET_FILE_NAME);
        let snapshot = dir.path().join("handoff.md");
        let explicit = dir.path().join("explicit.md");
        let recovery = dir.path().join("recovery.md");
        std::fs::write(&fleet, r#"{"controller":{"generation":1}}"#).unwrap();
        std::fs::write(&snapshot, "Start here: prior generation=1\n").unwrap();
        std::fs::write(&explicit, "The explicit body.\n").unwrap();
        std::fs::write(&recovery, "The competing body.\n").unwrap();
        let at = Env::system().unwrap();
        let opener = Opener {
            misplaced: &|_| None,
            amend: &|text| Ok(text.to_owned()),
        };
        let competing = std::cell::RefCell::new(Some(
            prepare_recovery(
                &recovery,
                &snapshot,
                1,
                &serde_json::Value::Null,
                &opener,
                &at,
            )
            .unwrap(),
        ));
        let lock_path = record::lock_path(&fleet);
        BEFORE_RENAME.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let file = std::fs::OpenOptions::new().create(true).truncate(false)
                    .read(true).write(true).open(lock_path).unwrap();
                // This descriptor would let a competing writer acquire the
                // lock if the explicit writer released it before rename.
                let mut lock = fd_lock::RwLock::new(file);
                assert!(matches!(lock.try_write(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock));
            }));
        });
        write(
            &fleet,
            &explicit,
            &snapshot,
            false,
            &opener,
            &at,
            Locking::FLOCK,
        )
        .unwrap();
        assert!(BEFORE_RENAME.with(|slot| slot.borrow().is_none()));
        let winner = std::fs::read_to_string(&snapshot).unwrap();
        assert!(winner.contains("The explicit body."));
        let refused = crate::journal::commit_with_handoff(&fleet, Locking::FLOCK, &|| {}, |doc| {
            doc[MEMBER]["pending"] = serde_json::Value::Bool(true);
            Ok::<_, Error>((
                (),
                Some(competing.borrow_mut().take().expect("one snapshot compare")),
            ))
        })
        .unwrap_err();
        assert_eq!(refused.key(), "handoff-write-failed");
        assert_eq!(std::fs::read_to_string(&snapshot).unwrap(), winner);
        assert_eq!(
            record::read_document(&fleet).unwrap().unwrap()[MEMBER]["pending"],
            serde_json::Value::Null
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture enters the two real journal commit paths before the explicit writer acquires the fleet lock"
    )]
    fn an_explicit_snapshot_rechecks_the_generation_and_a_competing_recovery() {
        use crate::journal::{commit, commit_with_handoff};
        use crate::record::Locking;

        for recover in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let fleet = dir.path().join(record::FLEET_FILE_NAME);
            let snapshot = dir.path().join("handoff.md");
            let explicit = dir.path().join("explicit.md");
            let recovery = dir.path().join("recovery.md");
            let at = Env::system().unwrap();
            let old = "Start here: prior generation=1\n\nPrevious state.\n";
            std::fs::write(&fleet, r#"{"controller":{"generation":1}}"#).unwrap();
            std::fs::write(&snapshot, old).unwrap();
            std::fs::write(&explicit, "The explicit body.\n").unwrap();
            std::fs::write(&recovery, "The recovery body.\n").unwrap();
            let winner = std::cell::RefCell::new(Vec::new());
            let prepare = Opener {
                misplaced: &|_| None,
                amend: &|body| {
                    if recover {
                        let opener = Opener {
                            misplaced: &|_| None,
                            amend: &|text| Ok(text.to_owned()),
                        };
                        commit_with_handoff(&fleet, Locking::FLOCK, &|| {}, |doc| {
                            doc[MEMBER]["pending"] = serde_json::Value::Bool(true);
                            Ok::<_, Error>((
                                (),
                                Some(prepare_recovery(
                                    &recovery,
                                    &snapshot,
                                    1,
                                    &serde_json::Value::Null,
                                    &opener,
                                    &at,
                                )?),
                            ))
                        })
                        .unwrap();
                    } else {
                        commit::<_, Error>(&fleet, Locking::FLOCK, &|| {}, |doc| {
                            doc[MEMBER]["generation"] = serde_json::Value::from(2);
                            Ok(())
                        })
                        .unwrap();
                    }
                    *winner.borrow_mut() = std::fs::read(&snapshot).unwrap();
                    Ok(body.to_owned())
                },
            };
            let refused = write(
                &fleet,
                &explicit,
                &snapshot,
                false,
                &prepare,
                &at,
                Locking::FLOCK,
            )
            .unwrap_err();
            let actual = std::fs::read(&snapshot).unwrap();
            assert_eq!(actual, *winner.borrow());
            if recover {
                assert_eq!(refused.key(), "handoff-write-failed");
                assert!(
                    String::from_utf8(actual)
                        .unwrap()
                        .contains("The recovery body.")
                );
            } else {
                assert_eq!(refused.key(), "handoff-stale");
                assert_eq!(actual, old.as_bytes());
            }
        }
    }

    #[test]
    fn an_installed_recovery_body_is_reused_after_a_fleet_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let body = dir.path().join("body.md");
        let snapshot = dir.path().join("handoff.md");
        std::fs::write(&body, "Recovery body.\n").unwrap();
        std::fs::write(
            &snapshot,
            "Start here: prior generation=1\n\nPrevious state.\n",
        )
        .unwrap();
        let opener = Opener {
            misplaced: &|_| None,
            amend: &|text| Ok(text.to_owned()),
        };
        let at = Env::system().unwrap();
        let identity = serde_json::json!({"launch":{"generation":2},"check":"switch"});
        let prepare = || prepare_recovery(&body, &snapshot, 2, &identity, &opener, &at).unwrap();
        // This is the snapshot left by an installation whose fleet write did
        // not land. Retrying at the same generation keeps a single copy.
        prepare().install().unwrap();
        let installed = std::fs::read_to_string(&snapshot).unwrap();
        std::fs::write(&body, "Retry with a changed roster.\n").unwrap();
        prepare().install().unwrap();
        assert_eq!(std::fs::read_to_string(&snapshot).unwrap(), installed);
        assert_eq!(installed.matches("Recovery body.").count(), 1);
        assert_eq!(installed.matches("Previous state.").count(), 1);
        let newer = serde_json::json!({"launch":{"generation":2},"check":"new-switch"});
        prepare_recovery(&body, &snapshot, 2, &newer, &opener, &at)
            .unwrap()
            .install()
            .unwrap();
        let installed = std::fs::read_to_string(&snapshot).unwrap();
        assert_eq!(installed.matches("Retry with a changed roster.").count(), 1);
        assert_eq!(installed.matches("Recovery body.").count(), 1);
    }
}
