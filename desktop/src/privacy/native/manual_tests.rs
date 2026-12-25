use super::*;
use crate::privacy::manual::encode;

fn capture(s: &Fixture, rules: &[String]) -> Result<Frame, &'static str> {
    manual_from(
        s,
        rules,
        || true,
        |check| {
            let size = check()?;
            s.step(Prepare).ok_or(UNAVAILABLE)?;
            assert_eq!(check()?, size);
            s.step(Copy).ok_or(UNAVAILABLE)?;
            check()?;
            let result = encode(
                [1, 1],
                Zeroizing::new(vec![1, 2, 3, 4]),
                crate::desktop_guard::generation(),
                &|| true,
            );
            s.step(Protect).ok_or(UNAVAILABLE)?;
            check()?;
            Ok(result)
        },
    )
}

#[test]
fn clear_checks_only_intersecting_owners_even_with_an_empty_list_and_never_reads_text() {
    for (right, paths) in [(0, 2), (1, 3)] {
        let s = Fixture {
            layout: if right == 0 {
                |s| Ok(background(s, [-10, 0, 0, 10]))
            } else {
                |s| Ok(background(s, [-10, 0, 1, 10]))
            },
            ..Default::default()
        };
        let frame = capture(&s, &[]).unwrap();
        assert_eq!(s.seen(Path), paths);
        assert_eq!(
            (s.seen(Copy), s.seen(Length), s.seen(Step::Text)),
            (1, 0, 0)
        );
        assert_eq!(frame.preview_bgra().unwrap().as_slice(), &[1, 2, 3, 255]);
        assert!(frame.confirm().is_some());
    }
}

#[test]
fn saved_v1_prefix_prevents_manual_capture_even_for_background_owners() {
    for s in [
        Fixture {
            path: Cell::new(r"C:\Samples\Notes.EXE.helper.exe"),
            ..Default::default()
        },
        Fixture {
            other_path: r"C:\Samples\Notes.exe-工具.exe",
            layout: |s| Ok(background(s, [0, 0, 1, 1])),
            ..Default::default()
        },
    ] {
        assert_eq!(
            capture(&s, &["notes.exe".into()]).err(),
            Some("主屏有已排除的应用")
        );
        assert_eq!(s.seen(Copy), 0);
    }
}

#[test]
fn denied_ambiguous_own_or_straddling_windows_prevent_copy() {
    let edge = |s: &Fixture| Ok(background(s, [1919, 0, 2000, 1]));
    for (s, rules, why) in [
        (
            Fixture::default(),
            vec!["EDITOR.exe".into()],
            "主屏有已排除的应用",
        ),
        (
            Fixture {
                layout: edge,
                ..Default::default()
            },
            vec!["ς.EXE".into()],
            "主屏有已排除的应用",
        ),
        (
            Fixture {
                path: Cell::new(r"C:\Windows\ApplicationFrameHost.exe"),
                ..Default::default()
            },
            vec![],
            "无法识别窗口所属应用",
        ),
        (
            Fixture {
                fail: Some(Open),
                ..Default::default()
            },
            vec![],
            "无法识别窗口所属应用",
        ),
        (
            Fixture {
                layout: |s| {
                    let mut layout = background(s, [0, 0, 1, 1]);
                    layout.windows[1].0.pid = std::process::id();
                    Ok(layout)
                },
                ..Default::default()
            },
            vec![],
            "请先最小化 Neko",
        ),
        (
            Fixture {
                layout: |s| {
                    let mut layout = s.primary();
                    layout.windows[0].1[0] = -1;
                    Ok(layout)
                },
                ..Default::default()
            },
            vec![],
            "请将当前窗口移到主屏",
        ),
        (
            Fixture {
                fail: Some(Inspect),
                ..Default::default()
            },
            vec![],
            "无法确认主屏窗口",
        ),
    ] {
        assert_eq!(capture(&s, &rules).err(), Some(why));
        assert_eq!(
            (s.seen(Copy), s.seen(Length), s.seen(Step::Text)),
            (0, 0, 0)
        );
    }
}

#[test]
fn clear_detects_owner_changes_or_session_loss_even_after_copy() {
    for step in [Prepare, Copy, Protect] {
        let s = Fixture {
            change: match step {
                Prepare => |s, at| {
                    if at == Prepare {
                        s.locked.set(true)
                    }
                },
                Copy => |s, at| {
                    if at == Copy {
                        s.locked.set(true)
                    }
                },
                _ => |s, at| {
                    if at == Protect {
                        s.locked.set(true)
                    }
                },
            },
            ..Default::default()
        };
        assert_eq!(capture(&s, &[]).err(), Some("请解锁桌面后重试"));
        assert_eq!(s.seen(Copy), usize::from(step != Prepare));
    }
    let changed = Fixture {
        layout: |s| {
            let mut layout = background(s, [0, 0, 1, 1]);
            layout.windows[1].0.tid += s.seen(Protect) as u32;
            Ok(layout)
        },
        ..Default::default()
    };
    assert_eq!(capture(&changed, &[]).err(), Some("主屏或窗口已变化"));
    assert_eq!(changed.seen(Copy), 1);
    assert_eq!(changed.seen(Path), 2); // No further owner query once blocked.
}

#[test]
fn invalid_or_revoked_operations_do_not_start_or_continue() {
    let s = Fixture::default();
    assert_eq!(capture(&s, &["*".into()]).err(), Some("请检查应用排除名单"));
    assert!(s.events.borrow().is_empty());
    for stop in [None, Some(Inspect), Some(Copy)] {
        let s = Fixture::default();
        let result = manual_from(
            &s,
            &[],
            || stop.is_some_and(|at| s.seen(at) == 0),
            |check| {
                check()?;
                s.step(Copy).ok_or(UNAVAILABLE)?;
                check()?;
                panic!("must stop before encoding");
            },
        );
        assert_eq!(result.err(), Some("已取消截图"));
        assert_eq!(s.seen(Copy), usize::from(stop == Some(Copy)));
    }
}

#[test]
fn independent_primary_all_edges_unicode_sensitive_application() {
    fn run(bounds: fn(&Fixture) -> Result<screen_guard::Layout, ScreenBlock>, blocked: bool) {
        let s = Fixture {
            layout: bounds,
            ..Default::default()
        };
        let f = capture(&s, &["ς.EXE".into()]);
        assert_eq!(f.is_err(), blocked);
        if blocked {
            assert_eq!(f.err(), Some("主屏有已排除的应用"));
        }
        assert_eq!(s.seen(Copy), usize::from(!blocked));
        assert_eq!((s.seen(Length), s.seen(Step::Text)), (0, 0));
    }
    for (layout, blocked) in [
        (
            (|s| Ok(background(s, [-12, 0, 0, 12]))) as fn(&Fixture) -> _,
            false,
        ),
        (|s| Ok(background(s, [-12, 0, 1, 12])), true),
        (|s| Ok(background(s, [1920, 0, 2120, 1])), false),
        (|s| Ok(background(s, [1919, 0, 2120, 1])), true),
        (|s| Ok(background(s, [0, -12, 12, 0])), false),
        (|s| Ok(background(s, [0, -12, 12, 1])), true),
        (|s| Ok(background(s, [1919, 1080, 1920, 1110])), false),
        (|s| Ok(background(s, [1919, 1079, 1920, 1110])), true),
        (|s| Ok(background(s, [1919, 1079, 2010, 1110])), true),
        (|s| Ok(background(s, [-100, -100, 1, 1])), true),
    ] {
        run(layout, blocked);
    }
}
