#[test]
fn retention_archives_only_the_launch_cleaned_by_a_legacy_close() {
    for (observation, young_receipt, cleaned) in [
        (json!({"window": "gone"}), false, true),
        (json!({"reconcile": "close", "pane": "gone"}), true, true),
        (json!({"lane": "moved", "reconcile": "close"}), false, false),
    ] {
        let world = tempfile::tempdir().unwrap();
        let root = world.path().canonicalize().unwrap().join("project");
        std::fs::create_dir(&root).unwrap();
        for args in [
            &["init", "--quiet"][..],
            &["config", "--local", "gc.auto", "0"],
            &["config", "--local", "maintenance.auto", "false"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&root)
                    .env_remove("GIT_DIR")
                    .env_remove("GIT_COMMON_DIR")
                    .env_remove("GIT_WORK_TREE")
                    .env_remove("GIT_INDEX_FILE")
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let archive = world.path().join("archive");
        let fleet = root.join(record::FLEET_FILE_NAME);
        let item = "KEN-1";
        let old = clock::iso_utc(NOW - 10 * SECS_PER_DAY);
        // A failed launch and its retry can share the same journal second.
        let mut earlier = intent(
            "earlier-launch",
            EffectOp::LaunchSession,
            item,
            "failed",
            &old,
        );
        let outstanding = crate::effects::seat_view_path(&root.join("old-checkout"), item);
        plant(&outstanding.join("view-file"), "outstanding\n");
        earlier["seat_view"] = json!(outstanding);
        let mut launch = intent(
            "closed-launch",
            EffectOp::LaunchSession,
            item,
            "confirmed",
            &old,
        );
        launch["seat_view"] = json!(crate::effects::seat_view_path(&root, item));
        let mut close = intent(
            "legacy-close",
            EffectOp::CloseResources,
            item,
            "confirmed",
            &old,
        );
        close["lane_since"] = json!(old);
        close["observation"] = observation;
        let mut later = intent(
            "later-launch",
            EffectOp::LaunchSession,
            item,
            "failed",
            &old,
        );
        later["seat_view"] = json!(crate::effects::seat_view_path(
            &root.join("later-checkout"),
            item
        ));
        let mut lane = json!({
            "item": item, "status": "done", "session_since": old, "mail_root": root,
            "launch_attempt": "closed-launch",
        });
        if young_receipt {
            let old_lane = serde_json::from_value(lane.clone()).unwrap();
            close["close_attempt"] = json!(state::CloseAttempt::independent(&old_lane));
            lane["launch_attempt"] = json!("later-launch");
        }
        let mut intents = vec![&earlier, &launch, &close];
        if young_receipt {
            intents.push(&later);
        }
        plant(
            &fleet,
            &json!({
                "issue_id": "oversee", "intents": intents,
                "lanes": [{"item": "KEN-0", "status": "running"}, lane],
            })
            .to_string(),
        );
        let earlier_receipt = record::receipt_path(&root, "earlier-launch");
        let receipt = record::receipt_path(&root, "closed-launch");
        let stderr = record::job_stderr_path(&root, "closed-launch");
        plant(&earlier_receipt, "earlier\n");
        plant(&receipt, "closed\n");
        plant(&stderr, "close diagnostic\n");
        if young_receipt {
            aged_by(&receipt, 1);
        }
        let context = Context {
            paths: Paths::of(&fleet).unwrap(),
            fleet: fleet.clone(),
            settings: settings_with(
                &root,
                &[
                    ("ORCH_RECORD_RETENTION_DAYS", "7"),
                    ("ORCH_ARCHIVE_ROOT", archive.to_str().unwrap()),
                ],
            ),
            locking: Locking::FLOCK,
        };
        let baseline = Baseline::default();
        let pass = |wall| {
            prune(
                &context,
                &Tick {
                    duty: crate::schedule::Duty::Retention,
                    now: Instant::now(),
                    wall,
                    baseline: &baseline,
                    clock: &agent_runtime::clock::SystemClock,
                },
            )
            .unwrap()
        };
        let read = || state::load(&fleet).unwrap().unwrap().doc;
        let first = pass(NOW);
        let after_first = read();
        assert_eq!(after_first["lanes"].as_array().unwrap().len(), 1);
        assert!(
            array(&after_first, "intents")
                .iter()
                .all(|row| row["id"] != "legacy-close")
        );
        if young_receipt {
            assert_eq!(array(&after_first, "intents")[1]["seat_view_cleaned"], true);
            assert!(receipt.exists() && stderr.exists());
        }
        let result = if young_receipt {
            pass(NOW + 8 * SECS_PER_DAY)
        } else {
            first
        };
        let kept = if young_receipt {
            json!([earlier, later])
        } else if cleaned {
            json!([earlier])
        } else {
            json!([earlier, launch])
        };
        assert_eq!(read()["intents"], kept);
        assert!(earlier_receipt.exists());
        assert!(outstanding.join("view-file").exists());
        assert_eq!(receipt.exists(), !cleaned);
        assert_eq!(stderr.exists(), !cleaned);
        if cleaned {
            assert_eq!(result.paths, vec![receipt, stderr]);
            assert!(result.archive.unwrap().is_file());
        }
    }
}

struct LegacyRetention {
    ctx: Context,
    launch: Value,
    close: Value,
    lane: Value,
    receipt: PathBuf,
    stderr: PathBuf,
}

fn legacy_git(root: &Path, args: &[&str]) {
    assert!(
        std::process::Command::new("git")
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

impl LegacyRetention {
    fn new(world: &Path) -> Self {
        let root = world.join("project");
        std::fs::create_dir(&root).unwrap();
        legacy_git(&root, &["init", "--quiet"]);
        legacy_git(&root, &["config", "--local", "gc.auto", "0"]);
        legacy_git(&root, &["config", "--local", "maintenance.auto", "false"]);
        let fleet = root.join(record::FLEET_FILE_NAME);
        let old = clock::iso_utc(NOW - 10 * SECS_PER_DAY);
        let item = "KEN-1";
        let mut launch = intent(
            "old-launch",
            EffectOp::LaunchSession,
            item,
            "confirmed",
            &old,
        );
        launch["seat_view"] = json!(crate::effects::seat_view_path(&root, item));
        let mut close = intent(
            "old-close",
            EffectOp::CloseResources,
            item,
            "confirmed",
            &old,
        );
        close["lane_since"] = json!(old);
        close["observation"] = json!({"window": "gone"});
        let lane = json!({"item": item, "status": "done", "session_since": old,
            "mail_root": root, "launch_attempt": "old-launch"});
        let receipt = record::receipt_path(&root, "old-launch");
        let stderr = record::job_stderr_path(&root, "old-launch");
        plant(&receipt, "receipt\n");
        plant(&stderr, "stderr\n");
        Self {
            ctx: Context {
                paths: Paths::of(&fleet).unwrap(),
                fleet,
                locking: Locking::FLOCK,
                settings: settings_with(
                    &root,
                    &[
                        ("ORCH_RECORD_RETENTION_DAYS", "7"),
                        ("ORCH_ARCHIVE_ROOT", world.join("archive").to_str().unwrap()),
                    ],
                ),
            },
            launch,
            close,
            lane,
            receipt,
            stderr,
        }
    }

    fn write(&self, intents: &[&Value]) {
        plant(
            &self.ctx.fleet,
            &json!({
                "issue_id": "oversee", "intents": intents,
                "lanes": [{"item": "KEN-0", "status": "running"}, self.lane],
            })
            .to_string(),
        );
    }

    fn prune(&self) -> Result<Pruned> {
        prune(
            &self.ctx,
            &Tick {
                duty: crate::schedule::Duty::Retention,
                now: Instant::now(),
                wall: NOW,
                baseline: &Baseline::default(),
                clock: &agent_runtime::clock::SystemClock,
            },
        )
    }

    fn kept(&self) -> Value {
        state::load(&self.ctx.fleet).unwrap().unwrap().doc["intents"].clone()
    }
}

#[test]
fn retention_legacy_predecessor_close_proves_cleanup_after_relaunch() {
    let world = tempfile::tempdir().unwrap();
    let mut fixture = LegacyRetention::new(&world.path().canonicalize().unwrap());
    let identity = json!({"pid": 231, "start": "419"});
    fixture.launch["phase"] = json!({"phase": "window-opened", "pane": "%8",
        "server": 123, "server_start": 100, "socket": "/fake/tmux", "since_ms": 321,
        "identity": identity});
    fixture.close["close"] =
        json!({"ground": "no-landing", "reason": "restart-recovery", "source": "overseer"});
    fixture.close["obligations"] = json!({"discharged": [{
        "obligation": {"kind": "process", "pid": 231, "start": "419"},
        "role": "harness", "by": "gone",
    }]});
    let successor_at = clock::iso_utc(NOW - 9 * SECS_PER_DAY);
    let successor = intent(
        "new-launch",
        EffectOp::LaunchSession,
        "KEN-1",
        "confirmed",
        &successor_at,
    );
    let mut successor_close = intent(
        "new-close",
        EffectOp::CloseResources,
        "KEN-1",
        "confirmed",
        &successor_at,
    );
    successor_close["lane_since"] = json!(successor_at);
    fixture.lane["session_since"] = json!(successor_at);
    fixture.lane["launch_attempt"] = json!("new-launch");
    fixture.write(&[
        &fixture.launch,
        &fixture.close,
        &successor,
        &successor_close,
    ]);

    assert!(fixture.prune().unwrap().archive.unwrap().is_file());
    assert_eq!(fixture.kept(), json!([]));
    assert!(!fixture.receipt.exists() && !fixture.stderr.exists());
}

#[test]
fn retention_legacy_close_keeps_a_view_relocated_from_its_worktree() {
    for held in [false, true] {
        let world = tempfile::tempdir().unwrap();
        let world = world.path().canonicalize().unwrap();
        let mut fixture = LegacyRetention::new(&world);
        let root = fixture.ctx.settings.roots.project.clone();
        let checkout = world.join("linked");
        legacy_git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        );
        legacy_git(
            &root,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                checkout.to_str().unwrap(),
            ],
        );
        let source = crate::effects::seat_view_path(&checkout, "KEN-1");
        plant(&source.join("view-file"), "outstanding\n");
        fixture.launch["seat_view"] = json!(source);
        fixture.lane["mail_root"] = json!(checkout);
        fixture.lane["checkout_common"] = json!(root.join(".git"));
        let live = crate::marker::mailbox_path(&root, "KEN-1");
        let destination = if held {
            live.parent()
                .unwrap()
                .join(".remove-KEN-2.Ba1234")
                .join("KEN-1")
        } else {
            live
        };
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
        std::fs::rename(source.parent().unwrap(), &destination).unwrap();
        legacy_git(
            &root,
            &["worktree", "remove", "--force", checkout.to_str().unwrap()],
        );
        fixture.write(&[&fixture.launch, &fixture.close]);

        fixture.prune().unwrap();
        assert_eq!(fixture.kept(), json!([fixture.launch]), "held={held}");
        assert!(fixture.receipt.exists() && fixture.stderr.exists());
        assert!(destination.join("seat-views/view-file").exists());
    }
}

#[test]
fn retention_legacy_close_keeps_proof_on_an_unreadable_view() {
    let world = tempfile::tempdir().unwrap();
    let fixture = LegacyRetention::new(&world.path().canonicalize().unwrap());
    let view = Path::new(fixture.launch["seat_view"].as_str().unwrap());
    let mailbox = view.parent().unwrap();
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(mailbox, mailbox).unwrap();
    fixture.write(&[&fixture.launch, &fixture.close]);

    let error = fixture.prune().unwrap_err();
    assert!(
        error.to_string().contains(&view.display().to_string()),
        "{error}"
    );
    assert_eq!(fixture.kept(), json!([fixture.launch, fixture.close]));
    assert!(fixture.receipt.exists() && fixture.stderr.exists());

    std::fs::remove_file(mailbox).unwrap();
    fixture.prune().unwrap();
    assert_eq!(fixture.kept(), json!([]));
    assert!(!fixture.receipt.exists() && !fixture.stderr.exists());
}
