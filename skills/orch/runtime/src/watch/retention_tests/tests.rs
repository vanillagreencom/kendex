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
