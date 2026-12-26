use super::*;
use crate::privacy::AppMode;

fn synthetic() -> Grant {
    Grant {
        id: uuid::Uuid::new_v4(),
        scope: Scope::default(),
        screen_timer: None,
        single: None,
        startup: None,
        dispatched: AtomicBool::new(false),
        origin: "http://127.0.0.1".into(),
        key: Zeroizing::new("fixture-key".into()),
        vault: Arc::new(Mutex::new(Vault::fixture())),
        epoch: guard::generation(),
        stop: Arc::new(AtomicBool::new(false)),
        scheduler: OnceLock::new(),
        start: Instant::now(),
        wall: SystemTime::now(),
        interval: 10,
        rules: Vec::new(),
        read_profile: Arc::new(|| Some(Profile::default())),
        desktop: || Ok(()),
        limit: Some(Duration::from_secs(900)),
    }
}

pub(super) fn automatic() -> Arc<Grant> {
    let mut grant = synthetic();
    grant.scope = Scope {
        app: AppMode::WithTitle,
        screen: true,
    };
    grant.screen_timer = Some(ScreenTimer::new(45));
    let mut vault = grant.vault.lock().unwrap();
    vault
        .save("https://fixture.example", "fixture-key", || true)
        .unwrap();
    let plan = crate::vault::startup::Plan {
        scope: grant.scope,
        minutes: 15,
        device_id: 81,
    };
    grant.startup = Some(Resume::new(
        vault.fixture_startup(plan),
        81,
        guard::Foreground::fixture(),
        guard::PaintedArea::default(),
    ));
    drop(vault);
    Arc::new(grant)
}

#[test]
fn legacy_diagnostics_are_scoped_to_the_blocked_attempt() {
    let mut ledger = Ledger::default();
    assert_eq!(ledger.snapshot().legacy_block, None);
    for reason in [Conflict::Running, Conflict::Configured, Conflict::Unknown] {
        assert!(ledger.begin(Arc::new(synthetic())));
        assert_eq!(ledger.snapshot().legacy_block, None);
        ledger.halt(Stage::Legacy(reason));
        let stopped = ledger.snapshot();
        assert!(!stopped.active);
        assert_eq!(stopped.legacy_block, Some(reason));
        assert!(stopped.detail.contains("旧版"));
        assert!(stopped.history.is_empty());
    }
    ledger.clear();
    assert_eq!(ledger.snapshot().legacy_block, None);
}

#[test]
fn startup_is_cancellable_until_first_dispatch_and_never_collects_on_that_round() {
    for dispatch in [false, true] {
        let mut ledger = Ledger::default();
        let g = automatic();
        assert!(ledger.begin(g.clone()));
        let (attachment, included) = g.collect(false, || true).unwrap();
        assert_eq!(attachment.app_fields(), ("隐身模式", ""));
        assert!(attachment.screen.is_none());
        assert_eq!(included.app_reason, Some("启动首轮仅发状态"));
        assert_eq!(included.screen_reason, included.app_reason);
        if dispatch {
            ledger.dispatch(included);
        }
        ledger.cancel_unstarted();
        assert_eq!(ledger.active(), dispatch);
        assert_eq!(ledger.snapshot().history.len(), usize::from(dispatch));
        if dispatch {
            ledger.finish(Err(Error::Unconfirmed));
            assert!(!ledger.active());
            assert!(ledger.snapshot().receipt.contains("结果未知"));
        }
    }
    let mut regular = Ledger::default();
    assert!(regular.begin(Arc::new(synthetic())));
    regular.cancel_unstarted();
    assert!(regular.active());
}

#[test]
fn revocation_during_the_profile_read_prevents_another_dispatch() {
    let mut grant = automatic();
    grant.dispatched.store(true, Ordering::Release);
    let vault = grant.vault.clone();
    Arc::get_mut(&mut grant).unwrap().read_profile = Arc::new(move || {
        drop(vault.lock().unwrap().invalidate_startup().unwrap());
        Some(Profile::default())
    });
    let state = Mutex::new(Ledger::default());
    assert!(lock(&state).begin(grant.clone()));
    assert!(!allowed(
        &state,
        &grant,
        Some((Inclusion::default(), Instant::now()))
    ));
    assert!(grant.stop.load(Ordering::Acquire));
    let snapshot = lock(&state).snapshot();
    assert!(!snapshot.active);
    assert!(snapshot.history.is_empty());
}

#[test]
fn quitting_before_first_dispatch_never_sends_a_lifecycle_event() {
    for grant in [Arc::new(synthetic()), automatic()] {
        for tray in [false, true] {
            let stop = Arc::new(AtomicBool::new(false));
            assert!(ExitWait::begin(grant.clone(), tray, stop, Instant::now()).is_none());
        }
    }
}

#[test]
fn changed_settings_before_dispatch_or_during_upload_stop_the_grant() {
    use crate::preferences::Mode;
    for after_dispatch in [false, true] {
        let edited = Arc::new(AtomicBool::new(false));
        let changed = edited.clone();
        let grant = Arc::new(Grant {
            rules: vec!["Notes.exe".into()],
            read_profile: Arc::new(move || {
                // The appearance may change at any point, including while
                // delivery is pending. Only the consent-relevant edits stop it.
                let mut profile = Profile::default();
                profile.prefs.mode = Mode::Dark;
                profile.rules.push("Notes.exe".into());
                if changed.load(Ordering::Acquire) {
                    if after_dispatch {
                        profile.rules.clear();
                    } else {
                        profile.interval = 60;
                    }
                }
                Some(profile)
            }),
            ..synthetic()
        });
        let sharing = Sharing::default();
        assert!(lock(&sharing.state).begin(grant.clone()));
        assert!(allowed(&sharing.state, &grant, None));
        if after_dispatch {
            assert!(allowed(
                &sharing.state,
                &grant,
                Some((Inclusion::default(), Instant::now()))
            ));
            assert_eq!(sharing.snapshot().status, "等待确认");
        }
        edited.store(true, Ordering::Release);
        assert!(!allowed(
            &sharing.state,
            &grant,
            (!after_dispatch).then_some((Inclusion::default(), Instant::now()))
        ));
        let snapshot = sharing.snapshot();
        assert!(!snapshot.active);
        assert_eq!(snapshot.status, "配置已变化");
        assert!(grant.stop.load(Ordering::Acquire));
        if after_dispatch {
            assert!(snapshot.receipt.contains("结果未知"));
        } else {
            assert_eq!(snapshot.receipt, "尚无发送记录");
        }
    }
}

#[test]
fn pending_rule_edits_only_block_additional_sharing() {
    for (scope, base_only) in [
        (Scope::default(), true),
        (
            Scope {
                app: AppMode::Name,
                screen: false,
            },
            false,
        ),
        (
            Scope {
                screen: true,
                ..Default::default()
            },
            false,
        ),
    ] {
        let grant = Grant {
            scope,
            read_profile: Arc::new(|| {
                let mut profile = Profile::default();
                assert!(
                    profile
                        .save_rules(vec!["Private.exe".into()], || false)
                        .is_err()
                );
                assert!(profile.rules_pending());
                Some(profile)
            }),
            ..synthetic()
        };
        assert_eq!(grant.check(&grant.stop).is_ok(), base_only);
    }
}

#[test]
fn unavailable_settings_block_exit_even_when_the_grant_used_defaults() {
    use std::net::{Ipv4Addr, TcpListener};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let observed = Arc::new(AtomicBool::new(false));
    let checked = observed.clone();
    let grant = Arc::new(Grant {
        origin: format!("http://{}", listener.local_addr().unwrap()),
        read_profile: Arc::new(move || {
            checked.store(true, Ordering::Release);
            None
        }),
        ..synthetic()
    });
    let mut sharing = Sharing::default();
    assert!(lock(&sharing.state).begin(grant));
    lock(&sharing.state).dispatch(Inclusion::default());
    sharing.exit(false);
    assert!(observed.load(Ordering::Acquire));
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

#[test]
fn withdrawal_after_dispatch_cannot_confirm_or_mutate_the_next_grant() {
    let mut sharing = Sharing::default();
    let old = Arc::new(synthetic());
    assert!(lock(&sharing.state).begin(old.clone()));
    lock(&sharing.state).dispatch(Inclusion::default());
    assert_eq!(sharing.snapshot().status, "等待确认");
    sharing.pause();
    assert!(old.stop.load(Ordering::Acquire));
    assert!(sharing.snapshot().receipt.contains("结果未知"));
    let fresh = Arc::new(synthetic());
    assert!(lock(&sharing.state).begin(fresh.clone()));
    assert!(!lock(&sharing.state).current(&old));
    // The OS can revoke a new grant directly without waiting for a UI tick.
    fresh.stop.store(true, Ordering::Release);
    assert!(!sharing.active());
    assert!(sharing.snapshot().receipt.contains("结果未知"));
    sharing.clear();
    assert_eq!(sharing.snapshot().receipt, "尚无发送记录");
}

#[test]
fn either_clock_expiring_or_a_backwards_jump_prevents_dispatch() {
    for mode in 0..3 {
        let mut grant = synthetic();
        match mode {
            0 => grant.wall -= Duration::from_secs(901),
            1 => grant.start -= Duration::from_secs(901),
            _ => grant.wall += Duration::from_secs(901),
        }
        let mut state = Ledger::default();
        assert!(!state.begin(Arc::new(grant)));
        assert_eq!(state.snapshot().status, "授权已到期");
        assert_eq!(state.snapshot().receipt, "尚无发送记录");
    }
}

#[test]
fn clear_image_grant_is_one_shot_and_obeys_the_same_service_limits() {
    let one = || {
        Arc::new(Grant {
            single: Some(guard::Foreground::fixture()),
            limit: Some(Duration::from_secs(22)),
            scope: Scope {
                screen: true,
                ..Scope::default()
            },
            ..synthetic()
        })
    };
    let mut state = Ledger::default();
    let grant = one();
    let id = grant.id;
    assert!(state.begin(grant.clone()));
    assert!(!state.begin(Arc::new(synthetic())));
    assert!(state.snapshot().detail.contains("清晰截图"));
    assert!(state.narrow(id, Withdrawal::Screen).is_none());
    assert!(!state.retry(id));
    assert!(
        ExitWait::begin(
            grant.clone(),
            true,
            Arc::new(AtomicBool::new(false)),
            Instant::now()
        )
        .is_none()
    );
    state.dispatch(Inclusion {
        screen: true,
        clear: true,
        ..Default::default()
    });
    assert!(state.snapshot().detail.contains("仅发送这一次"));
    state.finish(Ok(ImageStatus::Stored));
    state.halt(Stage::Single("已结束"));
    assert!(!state.active());
    assert!(grant.stop.load(Ordering::Acquire));
    assert!(state.snapshot().delivery.contains("清晰截图（仅一次）"));
    assert_eq!(state.snapshot().history.len(), 1);

    assert!(state.begin(one()));
    state.finish(Err(Error::Limited(90)));
    state.halt(Stage::Single("已结束"));
    assert!(!state.begin(one()));
    state.clear();
    assert!(!state.begin(one()));
    assert!(state.begin(Arc::new(synthetic())));
    assert_eq!(state.snapshot().status, "服务限流");
}

#[test]
fn validation_has_no_receipt_and_origin_limits_survive_removal() {
    let mut state = Ledger::default();
    assert!(state.begin(Arc::new(synthetic())));
    state.finish(Err(Error::Limited(86_400)));
    assert_eq!(state.snapshot().receipt, "尚无发送记录");
    state.clear();
    assert!(state.begin(Arc::new(synthetic())));
    assert_eq!(state.snapshot().status, "服务限流");
    assert!(state.wait() > Duration::from_secs(86_390));
    assert!(state.snapshot().detail.contains("先到期"));
    state.clear();
    let mut other = synthetic();
    other.origin = "http://[::1]".into();
    assert!(state.begin(Arc::new(other)));
    assert!(state.wait().is_zero());
    state.dispatch(Inclusion::default());
    state.finish(Err(Error::Unavailable(120)));
    assert!(state.snapshot().receipt.contains("结果未知"));
    assert!(state.wait() > Duration::from_secs(110));
}

#[test]
fn confirmation_is_scoped_and_takeover_does_not_replace_it() {
    let mut state = Ledger::default();
    assert!(state.begin(Arc::new(synthetic())));
    state.dispatch(Inclusion::default());
    state.finish(Ok(ImageStatus::None));
    assert!(state.snapshot().receipt.contains("最近确认"));
    state.pause();
    assert!(state.begin(Arc::new(synthetic())));
    assert!(state.snapshot().receipt.contains("上轮确认"));
    state.dispatch(Inclusion::default());
    state.finish(Err(Error::Conflict));
    let snapshot = state.snapshot();
    assert!(!snapshot.active);
    assert!(snapshot.receipt.contains("结果未知"));
    assert!(snapshot.receipt.contains("上轮确认"));
    assert!(!state.begin(Arc::new(synthetic())));
}

#[test]
fn loopback_validation_then_conflict_or_withdrawal_never_confirms() {
    use crate::protocol::tests::{FP, Fixture, answer};
    use std::io::Write;
    static LEGACY: AtomicBool = AtomicBool::new(false);
    for conflict in [false, true] {
        let fixture = Fixture::new();
        let mut sharing = Sharing::default();
        let grant = Arc::new(Grant {
            origin: fixture.target(),
            desktop: || {
                if LEGACY.load(Ordering::Acquire) {
                    Err(Stage::Blocked("先退出旧版或活动代理"))
                } else {
                    Ok(())
                }
            },
            ..synthetic()
        });
        let state = sharing.state.clone();
        assert!(lock(&state).begin(grant.clone()));
        let worker = thread::spawn(move || schedule(state, grant));
        let (validation, _) = fixture.receive(
            &format!("GET /api/device/validate?fingerprint={FP}"),
            Some("Bearer fixture-key"),
        );
        assert_eq!(sharing.snapshot().receipt, "尚无发送记录");
        LEGACY.store(conflict, Ordering::Release);
        answer(
            validation,
            200,
            "",
            r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":true}"#,
        );
        if !conflict {
            let (mut report, data) =
                fixture.receive("POST /api/v2/status/report", Some("Bearer fixture-key"));
            assert_eq!(data["deviceFingerprint"], "");
            assert_eq!(data["batteryLevel"], 73);
            assert_eq!(sharing.snapshot().status, "等待确认");
            sharing.pause();
            // The socket might already have been cancelled. Either way, a late
            // acknowledgement cannot change this record.
            let _ = write!(
                report,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{\"success\":true,\"deviceId\":27}}"
            );
        }
        let timeout = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() {
            assert!(Instant::now() < timeout, "scheduler did not stop");
            thread::sleep(Duration::from_millis(5));
        }
        worker.join().unwrap();
        assert!(!sharing.active());
        if conflict {
            assert_eq!(sharing.snapshot().receipt, "尚无发送记录");
            assert!(sharing.snapshot().detail.contains("旧版"));
        } else {
            assert!(sharing.snapshot().receipt.contains("结果未知"));
        }
    }
}

#[test]
fn device_follows_the_same_grant_across_retry_and_narrowing_but_not_replacement() {
    let mut state = Ledger::default();
    let mut grant = synthetic();
    grant.scope.app = AppMode::WithTitle;
    let old = Arc::new(grant);
    assert!(state.begin(old.clone()));
    assert!(state.accept_device(&old, 27));
    state.finish(Err(Error::Network));
    let reduced = state.narrow(old.id, Withdrawal::App).unwrap();
    assert!(state.retry(old.id));
    assert!(!state.accept_device(&old, 35));
    assert!(state.active());
    assert!(!state.accept_device(&reduced, 35));
    let stopped = state.snapshot();
    assert!(!stopped.active && !stopped.can_retry && stopped.start_issue.is_none());
    assert!(stopped.detail.contains("设备已变化"));
    assert!(stopped.history.is_empty());

    let next = Arc::new(synthetic());
    assert!(state.begin(next.clone()));
    assert!(!state.accept_device(&reduced, 27));
    assert!(state.accept_device(&next, 35));
    assert!(state.accept_device(&next, 35));
}

#[test]
fn a_different_device_at_startup_requires_review_before_collecting() {
    use crate::protocol::tests::{FP, Fixture, answer};
    let server = Fixture::new();
    let mut grant = automatic();
    Arc::get_mut(&mut grant).unwrap().origin = server.target();
    let ledger = Mutex::new(Ledger::default());
    assert!(lock(&ledger).begin(grant.clone()));
    let outcome = thread::scope(|scope| {
        let worker = scope.spawn(|| grant.validate_device(&ledger, || true));
        let route = format!("GET /api/device/validate?fingerprint={FP}");
        let (stream, _) = server.receive(&route, Some("Bearer fixture-key"));
        answer(
            stream,
            200,
            "",
            r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":true,"boundFingerprint":"c0aaa526...e2fd"}"#,
        );
        worker.join().unwrap()
    });
    assert_eq!(outcome, Err(Error::Unconfirmed));
    let summary = lock(&ledger).snapshot();
    assert!(!summary.active && !summary.can_retry && summary.start_issue.is_none());
    assert!(summary.detail.contains("请核对设备"));
    assert!(summary.history.is_empty());
    assert!(server.idle());
}

#[test]
fn incomplete_device_checks_and_unrelated_receipts_stop_without_losing_pairing() {
    use crate::protocol::tests::{FP, Fixture, answer};
    let checked = r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":false,"boundFingerprint":null}"#;
    let incomplete = r#"{"success":true,"valid":true,"fingerprintMatch":true}"#;
    for (status, check, report) in [
        (200, incomplete, None),
        (202, checked, None),
        (200, checked, Some(r#"{"success":true}"#)),
        (200, checked, Some(r#"{"success":true,"deviceId":28}"#)),
    ] {
        let server = Fixture::new();
        let mut sharing = Sharing::default();
        let grant = Arc::new(Grant {
            origin: server.target(),
            ..synthetic()
        });
        let id = grant.id;
        assert!(lock(&sharing.state).begin(grant.clone()));
        let auth = Some("Bearer fixture-key");
        let outcome = thread::scope(|scope| {
            let worker = scope.spawn(|| attempt(&sharing.state, &grant));
            let route = format!("GET /api/device/validate?fingerprint={FP}");
            let (stream, _) = server.receive(&route, auth);
            answer(stream, status, "", check);
            if let Some(body) = report {
                let (stream, data) = server.receive("POST /api/v2/status/report", auth);
                assert_eq!(data["deviceFingerprint"], "");
                answer(stream, 200, "", body);
            }
            worker.join().unwrap()
        });
        assert_eq!(outcome, Err(Error::Unconfirmed));
        lock(&sharing.state).finish(outcome);
        let s = sharing.snapshot();
        assert!(!s.active && !s.can_retry && s.start_issue.is_none());
        assert!(!sharing.retry(id));
        assert_eq!(s.history.len(), usize::from(report.is_some()));
        if report.is_some() {
            assert!(s.receipt.contains("结果未知"));
        }
        assert!(grant.stop.load(Ordering::Acquire));
        assert!(server.idle());
    }
}

#[test]
fn confirmed_session_exits_once_under_the_same_runtime_identity() {
    use crate::protocol::tests::{FP, Fixture, answer};
    let mut sharing = Sharing::default();
    let fixture = Fixture::new();
    let grant = Arc::new(Grant {
        origin: fixture.target(),
        interval: 120,
        read_profile: Arc::new(|| {
            let mut profile = Profile::default();
            profile.interval = 120;
            Some(profile)
        }),
        ..synthetic()
    });
    let state = sharing.state.clone();
    assert!(lock(&state).begin(grant.clone()));
    let worker = thread::spawn(move || schedule(state, grant));
    let (validation, _) = fixture.receive(
        &format!("GET /api/device/validate?fingerprint={FP}"),
        Some("Bearer fixture-key"),
    );
    answer(
        validation,
        200,
        "",
        r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":true}"#,
    );
    let (report, data) = fixture.receive("POST /api/v2/status/report", Some("Bearer fixture-key"));
    answer(report, 200, "", r#"{"success":true,"deviceId":27}"#);
    let deadline = Instant::now() + Duration::from_secs(5);
    while sharing.snapshot().status != "状态已确认" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(lock(&sharing.state).wait() > Duration::from_secs(110));
    let exit = thread::spawn(move || {
        sharing.exit(true);
        assert!(!sharing.active());
    });
    let (stream, event) =
        fixture.receive("POST /api/v2/status/lifecycle", Some("Bearer fixture-key"));
    assert_eq!(event["runtimeSessionId"], data["runtimeSessionId"]);
    assert_eq!(event["source"], "tray");
    answer(
        stream,
        200,
        "",
        &serde_json::json!({"success":true, "eventId":event["eventId"]}).to_string(),
    );
    exit.join().unwrap();
    worker.join().unwrap();
}

#[test]
fn tray_exit_cancels_before_the_ui_and_only_notifies_for_a_live_grant() {
    use crate::protocol::tests::{Fixture, answer};
    use std::process::Command;

    // Shutdown is irreversible. Keep its process-wide gate isolated from the
    // other tests, rather than add a reset switch to the application.
    const CHILD: &str = "NEKO_TEST_TRAY_EXIT";
    let Ok(case) = std::env::var(CHILD) else {
        for case in ["active", "interrupted", "unrelated", "paused", "locked"] {
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sharing::tests::tray_exit_cancels_before_the_ui_and_only_notifies_for_a_live_grant"])
                .env(CHILD, case)
                .status().unwrap();
            assert!(status.success(), "{case}");
        }
        return;
    };

    let fixture = Fixture::new();
    let mut grant = synthetic();
    grant.origin = fixture.target();
    let blocked = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    blocked.set_nonblocking(true).unwrap();
    if case != "active" {
        grant.origin = format!("http://{}", blocked.local_addr().unwrap());
    }
    let (started, syncing) = mpsc::sync_channel(1);
    let release = Arc::new(std::sync::Barrier::new(2));
    if case == "interrupted" {
        let worker = release.clone();
        grant.read_profile = Arc::new(move || {
            started.send(()).unwrap();
            worker.wait();
            Some(Profile::default())
        });
    }
    let grant = Arc::new(grant);
    let mut state = Ledger::default();
    assert!(state.begin(grant.clone()));
    state.dispatch(Inclusion::default());
    *TRAY.lock().unwrap() = Arc::downgrade(&grant);
    assert!(guard::watch(&grant.stop, grant.epoch));
    let other = Arc::new(AtomicBool::new(false));
    let account_stop = Arc::new(AtomicBool::new(false));
    let probe_stop = Arc::new(AtomicBool::new(false));
    assert!(guard::watch_account(&account_stop, grant.epoch));
    assert!(!guard::watch_account(&other, grant.epoch));
    assert!(guard::watch_probe(&probe_stop, grant.epoch));
    assert!(!guard::watch_probe(&other, grant.epoch));
    if case == "locked" {
        guard::interrupt();
        assert!(grant.stop.load(Ordering::Acquire));
        assert!(account_stop.load(Ordering::Acquire));
        assert!(probe_stop.load(Ordering::Acquire));
        assert!(!guard::watch_probe(&other, grant.epoch));
        assert!(!guard::watch_account(&other, grant.epoch));
        return;
    }
    if case == "paused" {
        state.pause();
    } else if case == "unrelated" {
        assert!(guard::watch(&other, grant.epoch));
    }

    // No UI receiver has run yet.
    let wait = begin_tray_exit();
    assert!(guard::closing());
    assert!(account_stop.load(Ordering::Acquire));
    assert!(probe_stop.load(Ordering::Acquire));
    assert!(!guard::watch_probe(&other, grant.epoch));
    assert!(!guard::watch_account(&other, grant.epoch));
    assert!(grant.stop.load(Ordering::Acquire));
    assert!(!state.active());
    assert!(state.snapshot().receipt.contains("结果未知"));
    assert!(!guard::watch(&other, grant.epoch));
    assert!(begin_tray_exit().is_none());
    match case.as_str() {
        "active" => {
            let (stream, event) =
                fixture.receive("POST /api/v2/status/lifecycle", Some("Bearer fixture-key"));
            assert_eq!(event["source"], "tray");
            answer(
                stream,
                200,
                "",
                &serde_json::json!({"success":true, "eventId":event["eventId"]}).to_string(),
            );
            wait.unwrap().finish();
        }
        "interrupted" => {
            syncing.recv_timeout(EXIT_WAIT).unwrap();
            guard::interrupt();
            let wait = wait.unwrap();
            assert!(wait.stop.load(Ordering::Acquire));
            release.wait();
            wait.finish();
        }
        "unrelated" | "paused" => {
            assert!(wait.is_none());
            assert_eq!(other.load(Ordering::Acquire), case == "unrelated");
        }
        _ => unreachable!(),
    }
    assert!(
        blocked
            .accept()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn short_retry_after_cannot_shorten_the_effective_wait_on_reauthorization() {
    let mut state = Ledger::default();
    assert!(state.begin(Arc::new(synthetic())));
    state.finish(Err(Error::Limited(1)));
    state.clear();
    assert!(state.begin(Arc::new(synthetic())));
    assert!(state.wait() > Duration::from_secs(4));
}

#[test]
fn successive_withdrawals_cancel_old_attempts_without_renewing_or_widening() {
    let mut state = Ledger::default();
    let both = Scope {
        app: AppMode::WithTitle,
        screen: true,
    };
    let original = Arc::new(Grant {
        scope: both,
        ..synthetic()
    });
    let id = original.id;
    assert!(state.begin(original.clone()));
    state.dispatch(Inclusion {
        app: AppMode::WithTitle,
        screen: true,
        ..Default::default()
    });
    assert!(
        state
            .narrow(uuid::Uuid::new_v4(), Withdrawal::App)
            .is_none()
    );
    let title_off = state.narrow(id, Withdrawal::Title).unwrap();
    assert_eq!(title_off.scope.app, AppMode::Name);
    assert!(title_off.scope.screen);
    assert_eq!(title_off.start, original.start);
    assert!(original.stop.load(Ordering::Acquire));
    assert!(state.narrow(id, Withdrawal::Title).is_none());
    let first = state.narrow(id, Withdrawal::App).unwrap();
    assert!(!state.current(&title_off));
    assert!(state.narrow(id, Withdrawal::Title).is_none());
    assert!(!state.current(&original));
    assert!(original.stop.load(Ordering::Acquire));
    assert_eq!(
        state.snapshot().scope,
        Scope {
            app: AppMode::Off,
            screen: true
        }
    );
    assert!(state.snapshot().receipt.contains("结果未知"));
    assert!(state.snapshot().delivery.contains("图像结果未知"));
    assert!(state.narrow(id, Withdrawal::App).is_none());
    let second = state.narrow(id, Withdrawal::Screen).unwrap();
    assert!(!state.current(&first));
    assert_eq!(second.start, original.start);
    assert_eq!(second.wall, original.wall);
    assert_eq!(second.limit, original.limit);
    assert_eq!(state.snapshot().scope, Scope::default());
    assert!(state.snapshot().active);
    assert!(!state.wait().is_zero());
    state.pause();
    assert!(state.begin(Arc::new(Grant {
        scope: both,
        ..synthetic()
    })));
    assert!(state.narrow(id, Withdrawal::App).is_none());
    assert_eq!(state.snapshot().scope, both);
}

#[test]
fn retry_survives_pause_and_image_failure_does_not_retry_a_confirmed_status() {
    let mut state = Ledger::default();
    let both = Scope {
        app: AppMode::WithTitle,
        screen: true,
    };
    assert!(state.begin(Arc::new(Grant {
        scope: both,
        ..synthetic()
    })));
    state.finish(Err(Error::Network));
    state.pause();
    assert!(state.begin(Arc::new(Grant {
        scope: both,
        ..synthetic()
    })));
    assert!(state.retrying());
    let (_, sent) = privacy::collect(both, state.retrying(), &[], || true, || true).unwrap();
    assert!(sent.app == AppMode::Off && !sent.screen);
    state.dispatch(sent);
    state.finish(Ok(ImageStatus::None));
    assert!(!state.retrying());
    assert!(state.snapshot().delivery.contains("重连首轮"));
    state.dispatch(Inclusion {
        app: AppMode::WithTitle,
        screen: true,
        ..Default::default()
    });
    state.finish(Ok(ImageStatus::Failed));
    assert!(state.snapshot().receipt.contains("状态已确认 · 图失败"));
    assert!(state.snapshot().delivery.contains("图像处理失败"));
    assert!(!state.retrying());
    state.clear();
    assert!(state.snapshot().delivery.is_empty());
}

#[test]
fn stale_snapshot_cannot_be_dispatched_even_with_a_live_grant() {
    let grant = Arc::new(synthetic());
    let sharing = Sharing::default();
    assert!(lock(&sharing.state).begin(grant.clone()));
    let sample = Instant::now() - Duration::from_secs(10);
    assert!(!allowed(
        &sharing.state,
        &grant,
        Some((Inclusion::default(), sample))
    ));
    let snapshot = sharing.snapshot();
    assert!(!snapshot.active);
    assert_eq!(snapshot.receipt, "尚无发送记录");
    assert!(grant.stop.load(Ordering::Acquire));
}

#[test]
fn withdrawal_preserves_short_retry_and_long_origin_limit() {
    for seconds in [0, 600] {
        let mut state = Ledger::default();
        let both = Scope {
            app: AppMode::WithTitle,
            screen: true,
        };
        let grant = Arc::new(Grant {
            scope: both,
            interval: 300,
            ..synthetic()
        });
        assert!(state.begin(grant.clone()));
        state.dispatch(Inclusion::default());
        state.finish(Err(if seconds == 0 {
            Error::Network
        } else {
            Error::Limited(seconds)
        }));
        let before = state.wait();
        state.narrow(grant.id, Withdrawal::App).unwrap();
        let after = state.wait();
        assert!(after <= before && !after.is_zero());
        if seconds != 0 {
            assert!(after > Duration::from_secs(590));
            assert!(!state.retry(grant.id));
        } else {
            assert!(state.snapshot().detail.contains("结果未知"));
            assert!(state.retry(grant.id));
            assert!(state.retrying());
            assert!(!state.retry(grant.id));
        }
    }
}

#[test]
fn a_missing_caption_cannot_hide_a_failed_screen_observation() {
    let mut state = Ledger::default();
    assert!(state.begin(Arc::new(synthetic())));
    state.dispatch(Inclusion {
        app_reason: Some("没有可用标题"),
        screen_reason: Some("采集条件不足"),
        ..Default::default()
    });
    let detail = state.snapshot().delivery;
    assert!(detail.contains("没有可用标题") && detail.contains("采集条件不足"));
}

#[test]
fn manual_retry_revalidates_then_sends_base_only_and_respects_a_new_limit() {
    use crate::protocol::tests::{FP, Fixture, answer};
    let fixture = Fixture::new();
    let mut sharing = Sharing::default();
    let grant = Arc::new(Grant {
        origin: fixture.target(),
        scope: Scope {
            app: AppMode::WithTitle,
            screen: true,
        },
        ..synthetic()
    });
    let id = grant.id;
    let state = sharing.state.clone();
    assert!(lock(&state).begin(grant.clone()));
    let worker = thread::spawn(move || schedule(state, grant));
    let auth = Some("Bearer fixture-key");
    let validation = format!("GET /api/device/validate?fingerprint={FP}");
    let state_copy_for_wait = sharing.state.clone();
    let wait_for = |predicate: fn(&Snapshot) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let snapshot = lock(&state_copy_for_wait).snapshot();
            if predicate(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    };
    let (stream, _) = fixture.receive(&validation, auth);
    answer(stream, 503, "", "");
    let failed = wait_for(|s| s.can_retry);
    assert!(failed.history.is_empty());
    assert!(!sharing.retry(uuid::Uuid::new_v4()));
    assert!(sharing.retry(id));
    assert!(!sharing.retry(id));
    let (stream, _) = fixture.receive(&validation, auth);
    answer(
        stream,
        200,
        "",
        r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":true}"#,
    );
    let (stream, data) = fixture.receive("POST /api/v2/status/report", auth);
    assert_eq!(data["appName"], "隐身模式");
    assert_eq!(data["packageName"], "");
    assert!(sharing.snapshot().delivery.contains("重连首轮"));
    answer(stream, 429, "Retry-After: 90\r\n", "");
    let limited = wait_for(|s| s.status == "服务限流");
    assert!(!limited.can_retry);
    assert_eq!(limited.history.len(), 1);
    assert!(limited.history[0].heading.contains("已拒绝"));
    assert!(!sharing.retry(id));
    assert!(lock(&sharing.state).wait() > Duration::from_secs(80));
    sharing.pause();
    worker.join().unwrap();
}

#[test]
fn manual_retry_cannot_reactivate_a_stopped_grant_or_cross_into_a_new_one() {
    let mut sharing = Sharing::default();
    for explicit_pause in [false, true] {
        let old = Arc::new(synthetic());
        let id = old.id;
        assert!(lock(&sharing.state).begin(old.clone()));
        lock(&sharing.state).finish(Err(Error::Network));
        assert!(sharing.snapshot().can_retry);
        if explicit_pause {
            sharing.pause();
        } else {
            old.stop.store(true, Ordering::Release);
        }
        assert!(!sharing.retry(id));
        assert!(!sharing.snapshot().active);
        assert!(lock(&sharing.state).begin(Arc::new(synthetic())));
        lock(&sharing.state).finish(Err(Error::Network));
        assert!(!sharing.retry(id));
        sharing.pause();
        assert!(!sharing.snapshot().can_retry);
    }
}

#[test]
fn history_is_newest_first_bounded_and_cleared_with_the_device() {
    let mut ledger = Ledger::default();
    assert!(ledger.begin(Arc::new(synthetic())));
    for _ in 0..12 {
        ledger.dispatch(Inclusion {
            app: AppMode::WithTitle,
            screen: true,
            ..Default::default()
        });
        ledger.finish(Ok(ImageStatus::Stored));
    }
    ledger.dispatch(Inclusion::default());
    let pending = ledger.snapshot();
    assert_eq!(pending.history.len(), 12);
    assert!(pending.history[0].heading.starts_with("#13 · "));
    assert!(pending.history[0].heading.contains("待确认"));
    assert_eq!(
        pending.delivery,
        format!("最近一次上报内容 · {}", pending.history[0].detail)
    );
    assert!(pending.history[11].heading.starts_with("#2 · "));
    assert!(
        pending.history[11].timing.contains("发出") && pending.history[11].timing.contains("确认")
    );
    assert!(pending.history[11].heading.contains("状态已确认"));
    assert!(pending.history[11].detail.contains("图像已确认存储"));
    ledger.pause();
    let paused = ledger.snapshot();
    assert!(paused.history[0].heading.contains("结果未知"));
    assert!(!paused.history[0].heading.contains("已确认"));
    ledger.clear();
    assert!(ledger.snapshot().history.is_empty());
}

#[test]
fn name_only_survives_image_withdrawal_and_history_does_not_change_with_grants() {
    let mut state = Ledger::default();
    let original = Arc::new(Grant {
        scope: Scope {
            app: AppMode::Name,
            screen: true,
        },
        ..synthetic()
    });
    let id = original.id;
    assert!(state.begin(original.clone()));
    let name_only = state.narrow(id, Withdrawal::Screen).unwrap();
    assert_eq!(name_only.scope.label(), "状态与应用名");
    assert_eq!(name_only.scope.app, AppMode::Name);
    assert!(!state.current(&original));
    state.dispatch(Inclusion {
        app: AppMode::Name,
        ..Default::default()
    });
    state.finish(Ok(ImageStatus::None));
    assert_eq!(state.snapshot().history[0].detail, "状态、程序名");
    let base = state.narrow(id, Withdrawal::App).unwrap();
    assert!(!state.current(&name_only));
    assert_eq!(base.scope, Scope::default());
    assert_eq!(state.snapshot().history[0].detail, "状态、程序名");
    state.pause();
    assert!(!state.current(&base));
    assert!(!state.snapshot().active);
}

#[test]
fn a_timed_image_never_holds_back_app_or_base_reports() {
    let grant = Arc::new(Grant {
        scope: Scope {
            app: AppMode::Name,
            screen: true,
        },
        screen_timer: Some(ScreenTimer::new(45)),
        ..synthetic()
    });
    let mut state = Ledger::default();
    assert!(state.begin(grant.clone()));
    assert_eq!(state.snapshot().screen_interval, Some(45));

    // A cancelled or reconnecting round does not touch the reader or
    // postpone the first ordinary attempt, even on a slow connection.
    assert!(grant.collect(false, || false).is_none());
    let (_, reconnect) = grant.collect(true, || true).unwrap();
    assert_eq!(reconnect.screen_reason, Some("重连首轮仅发状态"));
    let (_, first) = grant.collect(false, || true).unwrap();
    assert_eq!(first.screen_reason, Some("当前环境不采集"));

    // Even an unavailable capture consumes the interval. Permission for
    // optional application data must be evaluated independently.
    let (_, second) = grant.collect(false, || true).unwrap();
    assert_eq!(second.screen_reason, Some("未到截图时间"));
    assert_eq!(second.app_reason, Some("当前环境不采集"));
    state.dispatch(second);
    state.finish(Ok(ImageStatus::Stored));
    let snapshot = state.snapshot();
    assert!(snapshot.delivery.contains("未到截图时间"));
    assert!(!snapshot.delivery.contains("已确认存储"));
    assert!(snapshot.status.contains("已确认"));

    let without_app = state.narrow(grant.id, Withdrawal::App).unwrap();
    assert!(!state.current(&grant));
    let (extra, later) = without_app.collect(false, || true).unwrap();
    assert!(extra.screen.is_none());
    assert_eq!(later.screen_reason, Some("未到截图时间"));
    assert_eq!(later.app_reason, None);
    assert_eq!(state.snapshot().screen_interval, Some(45));
    let without_image = state.narrow(grant.id, Withdrawal::Screen).unwrap();
    assert_eq!(state.snapshot().screen_interval, None);
    assert_eq!(
        without_image.collect(false, || true).unwrap().1,
        Inclusion::default()
    );
}

#[test]
fn changed_image_interval_invalidates_only_grants_that_can_capture() {
    for (screen, granted, current, expected) in [
        (true, None, Some(45), false),
        (true, Some(45), None, false),
        (true, Some(45), Some(30), false),
        (true, Some(45), Some(45), true),
        (false, None, Some(45), true),
    ] {
        let grant = Arc::new(Grant {
            scope: Scope {
                screen,
                ..Scope::default()
            },
            screen_timer: granted.map(ScreenTimer::new),
            read_profile: Arc::new(move || {
                let mut p = Profile::default();
                p.prefs.screenshot.timed = current.is_some();
                if let Some(seconds) = current {
                    p.prefs.screenshot.seconds = seconds;
                }
                Some(p)
            }),
            ..synthetic()
        });
        let sharing = Sharing::default();
        assert!(lock(&sharing.state).begin(grant.clone()));
        assert_eq!(allowed(&sharing.state, &grant, None), expected);
        if !expected {
            assert_eq!(sharing.snapshot().status, "配置已变化");
            assert!(sharing.snapshot().history.is_empty());
        }
    }
}

fn settled(sharing: &Sharing) {
    let started = Instant::now();
    while sharing.narrowing() {
        assert!(started.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn consecutive_withdrawals_stop_immediately_and_do_not_undo_a_pause() {
    let mut sharing = Sharing::default();
    let grant = automatic();
    let vault = grant.vault.lock().unwrap();
    let prior = vault.startup().unwrap().unwrap();
    assert!(lock(&sharing.state).begin(grant.clone()));
    assert!(sharing.revoke(grant.id, Withdrawal::Title, None));
    assert!(grant.stop.load(Ordering::Acquire));
    assert!(sharing.narrowing());
    assert_eq!(sharing.snapshot().scope.app, AppMode::Name);
    assert!(sharing.revoke(grant.id, Withdrawal::Screen, None));
    assert!(sharing.revoke(grant.id, Withdrawal::App, None));
    assert_eq!(sharing.snapshot().scope, Scope::default());
    sharing.pause();
    assert!(!sharing.active());
    assert!(vault.startup_current(&prior));
    drop(vault);
    settled(&sharing);
    assert!(!sharing.scope_unconfirmed());
    assert!(!sharing.active());
    let mut vault = grant.vault.lock().unwrap();
    let current = vault.startup().unwrap().unwrap();
    assert!(current != prior);
    for remove in [Withdrawal::App, Withdrawal::Screen] {
        assert!(vault.narrow_startup(&current, remove).unwrap() == current);
    }
}

#[test]
fn a_manual_withdrawal_cannot_adopt_a_replacement_startup_choice() {
    for observed in [false, true] {
        let mut sharing = Sharing::default();
        let mut manual = Arc::try_unwrap(automatic()).ok().unwrap();
        manual.startup = None;
        let grant = Arc::new(manual);
        let mut vault = grant.vault.lock().unwrap();
        let first = vault.startup().unwrap().unwrap();
        assert!(lock(&sharing.state).begin(grant.clone()));
        assert!(sharing.revoke(
            grant.id,
            Withdrawal::Title,
            observed.then_some(first.clone())
        ));
        vault.forget_startup(&first).unwrap();
        let second = vault.fixture_startup(crate::vault::startup::Plan {
            device_id: 81,
            scope: grant.scope,
            minutes: 15,
        });
        drop(vault);
        settled(&sharing);
        assert!(sharing.scope_unconfirmed());
        assert!(!sharing.active());
        assert!(grant.vault.lock().unwrap().startup_current(&second));
        assert!(sharing.snapshot().detail.contains("未能确认"));
    }
}

#[test]
fn a_second_manual_withdrawal_uses_the_confirmed_version_before_the_panel_refreshes() {
    let mut sharing = Sharing::default();
    let mut manual = Arc::try_unwrap(automatic()).ok().unwrap();
    manual.startup = None;
    manual.screen_timer = None;
    let grant = Arc::new(manual);
    let first = grant.vault.lock().unwrap().startup().unwrap().unwrap();
    assert!(lock(&sharing.state).begin(grant.clone()));
    assert!(sharing.revoke(grant.id, Withdrawal::Title, Some(first.clone())));
    settled(&sharing);
    assert!(sharing.active());
    let held = grant.vault.lock().unwrap();
    let second = held.startup().unwrap().unwrap();
    assert!(second != first);
    assert!(sharing.revoke(grant.id, Withdrawal::Screen, None));
    sharing.pause();
    drop(held);
    settled(&sharing);
    assert!(!sharing.scope_unconfirmed());
    assert!(!sharing.active());
    let mut vault = grant.vault.lock().unwrap();
    let third = vault.startup().unwrap().unwrap();
    assert!(third != second);
    assert!(vault.narrow_startup(&third, Withdrawal::Screen).unwrap() == third);
    assert!(vault.narrow_startup(&third, Withdrawal::Title).unwrap() == third);
}
