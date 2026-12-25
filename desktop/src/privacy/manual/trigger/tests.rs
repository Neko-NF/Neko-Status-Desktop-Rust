use super::*;
use crate::privacy::manual::{encode, trigger::run};
use zeroize::Zeroizing;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn frame() -> Result<Frame, &'static str> {
    encode(
        [1, 1],
        Zeroizing::new(vec![10, 20, 30, 0]),
        crate::desktop_guard::generation(),
        &|| true,
    )
    .ok_or("fixture")
}

#[test]
fn no_live_trigger_in_tests_or_after_revocation() {
    let epoch = crate::desktop_guard::generation();
    for method in [Method::Delay, Method::Shortcut] {
        assert_eq!(
            run(method, 1, &[], epoch, || false, || true).err(),
            Some(CANCELLED)
        );
        assert_eq!(
            run(method, 1, &[], epoch.wrapping_add(1), || true, || true).err(),
            Some(CANCELLED)
        );
        assert_eq!(
            run(method, 1, &["*".into()], epoch, || true, || true).err(),
            Some("请检查应用排除名单")
        );
        assert_eq!(
            run(method, 1, &[], epoch, || true, || true).err(),
            Some("当前无法截图")
        );
    }
}

#[test]
fn delay_requires_three_seconds_after_the_last_minimize_transition() {
    let mut state = Wait::new(Method::Delay);
    assert_eq!(state.tick(ms(30), false, None, None), Ok(None));
    assert_eq!(state.tick(ms(60), true, None, None), Ok(None));
    assert_eq!(state.tick(ms(100), true, Some(1), None), Ok(None));
    for now in (200..3200).step_by(100) {
        assert_eq!(state.tick(ms(now), true, Some(2), None), Ok(None));
    }
    assert_eq!(state.tick(ms(3199), true, Some(2), None), Ok(None));
    assert_eq!(state.tick(ms(3200), true, Some(2), None), Ok(Some(2)));
}

#[test]
fn foreground_round_trip_display_change_or_restore_interrupts_the_countdown() {
    let original = Some((5, 10, 1));
    for next in [None, Some((6, 10, 1)), Some((5, 11, 1)), Some((5, 10, 3))] {
        let mut state = Wait::new(Method::Delay);
        for now in [10, 120, 250] {
            assert_eq!(state.tick(ms(now), true, original, None), Ok(None));
        }
        assert_eq!(state.tick(ms(300), true, next, None), Err(CHANGED));
    }
    for method in [Method::Delay, Method::Shortcut] {
        let mut state = Wait::new(method);
        assert_eq!(state.tick(ms(50), true, Some(1), None), Ok(None));
        assert_eq!(state.tick(ms(70), false, None, None), Err(CANCELLED));
    }
}

#[test]
fn shortcut_allows_choosing_a_window_but_rejects_old_or_early_messages() {
    for age in [0, 100, 101, 600] {
        let mut state = Wait::new(Method::Shortcut);
        for (now, target) in [(100, 1), (200, 1), (300, 1), (400, 2), (550, 2)] {
            assert_eq!(state.tick(ms(now), true, Some(target), None), Ok(None));
        }
        let ready = state.tick(ms(700), true, Some(2), Some(ms(age)));
        assert_eq!(ready.ok(), (age <= 100).then_some(Some(2)));
    }
    let mut state = Wait::new(Method::Shortcut);
    assert!(state.tick(ms(10), true, Some(1), Some(ms(0))).is_err());
    let mut state = Wait::new(Method::Shortcut);
    for now in (0..15000).step_by(100) {
        assert_eq!(state.tick(ms(now), true, Some(1), None), Ok(None));
    }
    assert!(state.tick(ms(15000), true, Some(1), Some(ms(1))).is_err());
}

#[test]
fn delayed_minimize_stalls_and_clock_jumps_cannot_trigger_a_late_image() {
    for method in [Method::Delay, Method::Shortcut] {
        let mut state = Wait::<u8>::new(method);
        for now in (100..1000).step_by(100) {
            assert_eq!(state.tick(ms(now), false, None, None), Ok(None));
        }
        assert!(state.tick(ms(1000), false, None, None).is_err());
        assert_eq!(
            Wait::new(method).tick(ms(500), true, Some(1), None),
            Err(LATE)
        );
    }
    assert_eq!(elapsed(ms(100), ms(99)), Ok(ms(100)));
    assert_eq!(elapsed(ms(2000), ms(100)), Err(LATE));
    assert_eq!(elapsed(ms(100), ms(2000)), Err(LATE));
}

#[test]
fn capture_requires_the_same_live_target_through_delivery() {
    let state = Cell::new(Ok((ms(10), Some(3))));
    let take_one = |f| take(3, ms(10), || state.get(), f);
    let accepted = take_one(|_: &dyn Fn() -> bool| frame()).unwrap();
    assert_eq!(
        accepted.preview_bgra().unwrap().as_slice(),
        &[10, 20, 30, 255]
    );
    assert!(accepted.confirm().is_some());

    for new in [
        Ok((ms(20), Some(4))),
        Ok((ms(20), None)),
        Err(CANCELLED),
        Ok((ms(230), Some(3))),
    ] {
        state.set(Ok((ms(10), Some(3))));
        let result = take(
            3,
            ms(10),
            || state.get(),
            |live| {
                assert!(live());
                state.set(new);
                assert!(!live());
                state.set(Ok((ms(25), Some(3))));
                assert!(!live());
                frame()
            },
        );
        assert!(result.is_err());
    }
    assert_eq!(
        take(
            3,
            ms(10),
            || state.get(),
            |_| {
                state.set(Err(CANCELLED));
                frame()
            }
        )
        .err(),
        Some(CANCELLED)
    );
    assert!(
        take(
            3,
            ms(10),
            || state.get(),
            |_| panic!("no capture after revocation")
        )
        .is_err()
    );
}

#[test]
fn independent_cancel_actual_png_encoder_midway_and_at_finish() {
    let epoch = crate::desktop_guard::generation();
    for stop in [1, 3, 6, 8, 9, 10, 11, 12] {
        let calls = Cell::new(0u64);
        let status = || {
            let call = calls.get() + 1;
            calls.set(call);
            if call == stop {
                Err(CANCELLED)
            } else {
                Ok((ms(call), Some(3)))
            }
        };
        let result = take(3, ms(0), status, |live| {
            encode(
                [16, 128],
                Zeroizing::new(vec![200; 16 * 128 * 4]),
                epoch,
                live,
            )
            .ok_or("encoding failed")
        });
        assert_eq!(result.err(), Some(CANCELLED));
        assert_eq!(calls.get(), stop);
    }
}
