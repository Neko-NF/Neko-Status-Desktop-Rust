use super::*;
use std::cell::{Cell, RefCell};

#[path = "manual_tests.rs"]
mod manual;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Desktop,
    Focus,
    Open,
    Path,
    Length,
    Text,
    Prepare,
    Inspect,
    Copy,
    Protect,
}

use Step::*;

struct Fixture {
    events: RefCell<Vec<Step>>,
    window: Cell<super::Focus>,
    path: Cell<&'static str>,
    other_path: &'static str,
    title: Cell<&'static str>,
    change: fn(&Self, Step),
    layout: fn(&Self) -> Result<screen_guard::Layout, ScreenBlock>,
    locked: Cell<bool>,
    fail: Option<Step>,
    truncated: bool,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            events: RefCell::default(),
            window: Cell::new(super::Focus {
                hwnd: 1,
                pid: std::process::id().wrapping_add(1),
                tid: 3,
            }),
            path: Cell::new(r"C:\Samples\Editor.exe"),
            other_path: r"C:\Samples\Σ.exe",
            title: Cell::new("夜航📝"),
            change: |_, _| {},
            layout: |s| Ok(s.primary()),
            locked: Cell::new(false),
            fail: None,
            truncated: false,
        }
    }
}

impl Fixture {
    fn primary(&self) -> screen_guard::Layout {
        screen_guard::Layout {
            monitor: 5,
            device: [0; 32],
            size: [1920, 1080],
            windows: vec![(self.window.get(), [0, 0, 1920, 1080])],
        }
    }

    fn step(&self, step: Step) -> Option<()> {
        self.events.borrow_mut().push(step);
        (self.change)(self, step);
        (self.fail != Some(step)).then_some(())
    }

    fn seen(&self, step: Step) -> usize {
        self.events.borrow().iter().filter(|&&s| s == step).count()
    }

    fn run(&self, scope: Scope<'_>) -> Collection {
        collect_from(scope, self, || true, || true)
            .unwrap_or_else(|_| panic!("unexpected cancellation"))
    }
}

fn copy(value: &str, buffer: &mut [u16]) -> Option<usize> {
    let units = value.encode_utf16().count();
    if units >= buffer.len() {
        return None;
    }
    for (out, ch) in buffer.iter_mut().zip(value.encode_utf16().chain([0])) {
        *out = ch;
    }
    Some(units)
}

impl screen_guard::Inspect for Fixture {
    fn layout(
        &self,
        _: super::Focus,
        _: &dyn Fn() -> bool,
    ) -> Result<screen_guard::Layout, ScreenBlock> {
        self.step(Inspect).ok_or(ScreenBlock::Unknown)?;
        (self.layout)(self)
    }
}

impl Source for Fixture {
    type Process = u32;

    fn unlocked(&self) -> bool {
        self.step(Desktop).is_some() && !self.locked.get()
    }

    fn foreground(&self) -> Option<super::Focus> {
        self.step(Step::Focus)?;
        Some(self.window.get())
    }

    fn open(&self, pid: u32) -> Option<u32> {
        self.step(Open)?;
        Some(pid)
    }

    fn path(&self, process: &u32, buffer: &mut [u16]) -> Option<usize> {
        self.step(Path)?;
        if *process == self.window.get().pid {
            copy(self.path.get(), buffer)
        } else {
            copy(self.other_path, buffer)
        }
    }

    fn length(&self, _: super::Focus) -> Option<usize> {
        self.step(Length)?;
        Some(self.title.get().encode_utf16().count())
    }

    fn text(&self, _: super::Focus, buffer: &mut [u16]) -> Option<usize> {
        self.step(Step::Text)?;
        let n = copy(self.title.get(), buffer)?;
        assert_eq!(buffer.len(), n + 2);
        Some(n + usize::from(self.truncated))
    }

    fn image(&self, check: impl Fn() -> Attempt<()>) -> Attempt<Option<mosaic::Protected>> {
        self.step(Prepare).ok_or(UNAVAILABLE)?;
        check()?;
        let ok = self.step(Copy).is_some();
        check()?;
        if !ok {
            return Ok(None);
        }
        self.step(Protect).ok_or(UNAVAILABLE)?;
        let mut pixels = [255, 96, 0, 0].repeat(WIDTH * HEIGHT);
        let image = seal(&mut pixels);
        assert!(pixels.iter().all(|&v| v == 0));
        Ok(image)
    }
}

fn both<'a>() -> Scope<'a> {
    Scope {
        app: AppMode::WithTitle,
        screen: true,
        retry: false,
        rules: &[],
    }
}

#[test]
fn revoked_permission_between_sensitive_reads_stops_before_the_next_one() {
    for (previous, prohibited) in [
        (Open, Path),
        (Length, Text),
        (Prepare, Copy),
        (Inspect, Copy),
    ] {
        let fixture = Fixture::default();
        let current = || !fixture.events.borrow().contains(&previous);
        assert!(collect_from(both(), &fixture, || true, current).is_err());
        let events = fixture.events.borrow();
        assert!(events.contains(&previous));
        assert!(!events.contains(&prohibited));
    }
}

#[test]
fn revocation_during_background_checks_or_refocus_stops_the_copy() {
    for change_focus in [true, false] {
        let fixture = Fixture {
            layout: |s| Ok(background(s, [0, 0, 20, 20])),
            ..Default::default()
        };
        let scope = Scope {
            rules: &["Other.exe".into()],
            ..both()
        };
        let result = collect_from(
            scope,
            &fixture,
            || true,
            || {
                if fixture.seen(Path) < 2 {
                    return true;
                }
                if change_focus {
                    fixture.locked.set(true);
                }
                change_focus
            },
        );
        if change_focus {
            blocked(
                result.unwrap_or_else(|_| panic!("lock should omit data")),
                Omitted::Locked,
            );
        } else {
            assert!(result.is_err());
        }
        assert_eq!((fixture.seen(Path), fixture.seen(Copy)), (2, 0));
    }
}

fn blocked(items: Collection, why: Omitted) {
    assert!(items.app.err() == Some(why));
    assert!(items.screen.err() == Some(why));
}

fn background(s: &Fixture, bounds: [i32; 4]) -> screen_guard::Layout {
    let mut layout = s.primary();
    let window = super::Focus {
        hwnd: 9,
        pid: s.window.get().pid.wrapping_add(1),
        tid: 10,
    };
    layout.windows.push((window, bounds));
    layout
}

#[test]
fn background_exclusion_checks_even_one_pixel_but_never_reads_background_titles() {
    let s = Fixture {
        layout: |s| Ok(background(s, [-800, 20, 1, 60])),
        ..Default::default()
    };
    let items = s.run(Scope {
        app: AppMode::Name,
        rules: &["ς.EXE".into()],
        ..both()
    });
    let (_, sent) = crate::privacy::attachment::from_observation(items);
    assert_eq!(sent.app, AppMode::Name);
    assert_eq!(sent.screen_reason, Some("主屏有已排除的应用"));
    assert_eq!(
        (s.seen(Copy), s.seen(Length), s.seen(Step::Text)),
        (0, 0, 0)
    );

    let outside = Fixture {
        layout: |s| Ok(background(s, [1920, 0, 2100, 20])),
        ..Default::default()
    };
    assert!(
        outside
            .run(Scope {
                rules: &["σ.exe".into()],
                ..both()
            })
            .screen
            .is_ok()
    );
    assert_eq!((outside.seen(Path), outside.seen(Inspect)), (2, 2));
    let plain = Fixture {
        layout: |s| Ok(background(s, [0, 20, 30, 60])),
        ..Default::default()
    };
    assert!(plain.run(both()).screen.is_ok());
    assert_eq!(plain.seen(Path), 2);
}

#[test]
fn only_an_own_window_before_copy_can_leave_the_interval_available() {
    use crate::privacy::attachment::from_observation;
    let own = Fixture::default();
    own.window.set(super::Focus {
        pid: std::process::id(),
        ..own.window.get()
    });
    assert!(from_observation(own.run(both())).1.waiting_for_hide);
    assert_eq!(own.seen(Copy), 0);

    let fixture = |after: bool| Fixture {
        layout: if after {
            |s| {
                if s.seen(Copy) == 0 {
                    Ok(s.primary())
                } else {
                    Ok(own_background(s))
                }
            }
        } else {
            |s| Ok(own_background(s))
        },
        ..Fixture::default()
    };
    fn own_background(s: &Fixture) -> screen_guard::Layout {
        let mut layout = background(s, [0, 0, 120, 120]);
        layout.windows[1].0.pid = std::process::id();
        layout
    }
    for after in [false, true] {
        let source = fixture(after);
        let (_, sent) = from_observation(source.run(both()));
        assert!(!sent.screen);
        assert_eq!(source.seen(Copy), usize::from(after));
        assert_eq!(sent.waiting_for_hide, !after);
    }
}

#[test]
fn own_background_secondary_and_unavailable_layout_skip_only_the_picture() {
    let own = |s: &Fixture| {
        let mut layout = background(s, [1, 1, 2, 2]);
        layout.windows[1].0.pid = std::process::id();
        Ok(layout)
    };
    for s in [
        Fixture {
            layout: own,
            ..Default::default()
        },
        Fixture {
            layout: |_| Err(ScreenBlock::Secondary),
            ..Default::default()
        },
        Fixture {
            fail: Some(Inspect),
            ..Default::default()
        },
    ] {
        assert!(
            s.run(Scope {
                screen: false,
                ..both()
            })
            .app
            .is_ok()
        );
        assert_eq!(s.seen(Inspect), 0);
        let items = s.run(both());
        assert!(items.app.is_ok() && matches!(items.screen, Err(Omitted::Screen(_))));
        assert_eq!(s.seen(Copy), 0);
    }
}

#[test]
fn unidentifiable_host_or_lost_foreground_is_not_a_clear_screen() {
    let host = Fixture::default();
    host.path
        .set(r"C:\Windows\System32\ApplicationFrameHOST.exe");
    for app in [AppMode::Name, AppMode::WithTitle, AppMode::Off] {
        for screen in [false, true] {
            let items = host.run(Scope {
                app,
                screen,
                rules: &["Mail.exe".into()],
                ..both()
            });
            assert!(
                items.app.err()
                    == Some(if app == AppMode::Off {
                        Omitted::Off
                    } else {
                        Omitted::UnknownOwner
                    })
            );
            assert!(
                items.screen.err()
                    == Some(if screen {
                        Omitted::UnknownOwner
                    } else {
                        Omitted::Off
                    })
            );
        }
    }
    for step in [Length, Step::Text, Inspect, Prepare, Copy] {
        assert_eq!(host.seen(step), 0);
    }

    let lost = Fixture {
        layout: |s| {
            let mut layout = s.primary();
            layout.windows[0].0.tid += 1;
            Ok(layout)
        },
        ..Default::default()
    };
    blocked(lost.run(both()), Omitted::Unavailable);
    assert_eq!(lost.seen(Copy), 0);
}

#[test]
fn switch_during_rule_check_or_copy_never_releases_a_frame() {
    let moved = Fixture {
        layout: |s| Ok(background(s, [s.seen(Inspect) as i32, 0, 40, 40])),
        ..Default::default()
    };
    let items = moved.run(Scope {
        rules: &["Other.exe".into()],
        ..both()
    });
    assert!(items.screen.err() == Some(Omitted::Screen(ScreenBlock::Changed)));
    assert_eq!(moved.seen(Copy), 0);

    let swapped = Fixture {
        layout: |s| {
            let mut layout = s.primary();
            layout.monitor += s.seen(Copy) as isize;
            Ok(layout)
        },
        ..Default::default()
    };
    let items = swapped.run(both());
    assert!(items.app.is_ok() && items.screen.err() == Some(Omitted::Screen(ScreenBlock::Changed)));
    assert_eq!((swapped.seen(Copy), swapped.seen(Protect)), (1, 0));

    let locked = Fixture {
        change: |s, step| {
            if step == Inspect {
                s.locked.set(true)
            }
        },
        ..Default::default()
    };
    blocked(locked.run(both()), Omitted::Locked);
    assert_eq!(locked.seen(Copy), 0);
}

#[test]
fn background_access_is_bounded_to_once_per_pid_and_stops_on_revocation() {
    let setup = || Fixture {
        layout: |s| {
            let mut layout = background(s, [0, 0, 20, 20]);
            let mut second = layout.windows[1];
            second.0.hwnd += 1;
            layout.windows.push(second);
            Ok(layout)
        },
        ..Default::default()
    };
    let rules = ["Other.exe".into()];
    let scope = || Scope {
        rules: &rules,
        ..both()
    };
    let full = setup();
    assert!(full.run(scope()).screen.is_ok());
    assert_eq!((full.seen(Path), full.seen(Inspect)), (3, 3));
    for cut in 0..=full.events.borrow().len() {
        let s = setup();
        assert!(collect_from(scope(), &s, || s.events.borrow().len() < cut, || true).is_err());
        assert_eq!(s.events.borrow().len(), cut);
    }
}

#[test]
fn no_foreground_without_authorization_or_reliable_desktop() {
    let fixture = Fixture::default();
    assert!(collect_from(both(), &fixture, || false, || true).is_err());
    blocked(
        fixture.run(Scope {
            app: AppMode::Off,
            screen: false,
            ..both()
        }),
        Omitted::Off,
    );
    blocked(
        fixture.run(Scope {
            retry: true,
            ..both()
        }),
        Omitted::Retry,
    );
    blocked(
        fixture.run(Scope {
            rules: &["*.exe".into()],
            ..both()
        }),
        Omitted::Unavailable,
    );
    assert!(fixture.events.borrow().is_empty());
    fixture.locked.set(true);
    blocked(fixture.run(both()), Omitted::Locked);
    assert_eq!(fixture.seen(Step::Focus), 0);
}

#[test]
fn excluded_or_untrusted_identity_never_reads_caption_or_screen() {
    let fixture = Fixture::default();
    fixture.path.set(r"\\test\share\Σ.exe");
    blocked(
        fixture.run(Scope {
            rules: &["ς.EXE".into()],
            ..both()
        }),
        Omitted::Excluded,
    );
    let blocked_screen = fixture.run(Scope {
        app: AppMode::Off,
        rules: &["σ.exe".into()],
        ..both()
    });
    assert!(blocked_screen.app.err() == Some(Omitted::Off));
    assert!(blocked_screen.screen.err() == Some(Omitted::Excluded));
    for path in [
        "Editor.exe",
        r"C:Editor.exe",
        r"\Editor.exe",
        r"\\host\Editor.exe",
        r"C:\..\Editor.exe",
        r"C:\Samples\a:Editor.exe",
        r"C:\x.txt",
        "C:\\a\0b.exe",
        "C:\\a\u{200d}.exe",
        r"C:\foo*\Editor.exe",
    ] {
        fixture.path.set(path);
        blocked(fixture.run(both()), Omitted::Unavailable);
    }
    fixture.window.set(super::Focus {
        pid: std::process::id(),
        ..fixture.window.get()
    });
    let opens = fixture.seen(Open);
    let own = fixture.run(both());
    assert!(own.app.err() == Some(Omitted::Unavailable));
    assert!(own.screen.err() == Some(Omitted::Screen(ScreenBlock::OwnWindow)));
    assert_eq!(fixture.seen(Open), opens);
    assert_eq!(
        (
            fixture.seen(Length),
            fixture.seen(Step::Text),
            fixture.seen(Prepare)
        ),
        (0, 0, 0)
    );
}

#[test]
fn each_scope_only_observes_its_authorized_content() {
    let picture = Fixture::default();
    let items = picture.run(Scope {
        app: AppMode::Off,
        ..both()
    });
    assert!(items.app.err() == Some(Omitted::Off));
    assert_eq!(
        (
            picture.seen(Length),
            picture.seen(Step::Text),
            picture.seen(Path)
        ),
        (0, 0, 2)
    );
    let png = items
        .screen
        .unwrap_or_else(|_| panic!("missing protected image"));
    let mut reader = png::Decoder::new(std::io::Cursor::new(png.as_ref()))
        .read_info()
        .unwrap();
    let mut cells = [0; 480];
    let frame = reader.next_frame(&mut cells).unwrap();
    assert_eq!((frame.width, frame.height), (16, 10));
    assert_eq!(cells.as_chunks::<3>().0, &[[16, 112, 240]; 160]);

    let text = Fixture::default();
    let items = text.run(Scope {
        screen: false,
        ..both()
    });
    assert!(items.screen.err() == Some(Omitted::Off));
    let caption = items.app.unwrap_or_else(|_| panic!("missing caption"));
    assert!(caption.name.as_str() == "Editor.exe" && caption.title.unwrap().as_str() == "夜航📝");
    assert_eq!(text.seen(Prepare), 0);
}

#[test]
fn unreadable_is_distinct_from_an_empty_or_unshareable_caption() {
    for fail in [Step::Focus, Open, Path, Length, Step::Text] {
        let fixture = Fixture {
            fail: Some(fail),
            ..Default::default()
        };
        blocked(fixture.run(both()), Omitted::Unavailable);
        assert_eq!(fixture.seen(Prepare), 0);
    }
    for title in ["", "隐身模式", "__neko_meta__"] {
        let fixture = Fixture::default();
        fixture.title.set(title);
        let items = fixture.run(both());
        assert!(items.app.err() == Some(Omitted::NoCaption) && items.screen.is_ok());
    }
    let fixture = Fixture {
        truncated: true,
        ..Default::default()
    };
    blocked(fixture.run(both()), Omitted::Unavailable);
    assert_eq!(fixture.seen(Prepare), 0);
    assert!(exact(&[0xd800, 0], 1).is_none());
    assert!(exact(&[65, 66], 1).is_none());
    assert!(exact(&[65, 0, 66, 0], 3).is_none());
    assert!(exact(&[65, 0], usize::MAX).is_none());
}

#[test]
fn utf16_limit_counts_surrogates_and_does_not_read_an_oversized_caption() {
    static OVERSIZE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| "📝".repeat(96));
    let fixture = Fixture::default();
    fixture.title.set(&OVERSIZE);
    let items = fixture.run(both());
    assert!(items.app.err() == Some(Omitted::NoCaption) && items.screen.is_ok());
    assert_eq!((fixture.seen(Length), fixture.seen(Step::Text)), (2, 0));
}

#[test]
fn ownership_is_checked_between_length_copy_and_image() {
    let before = Fixture {
        change: |s, step| {
            if step == Length {
                s.window.set(super::Focus {
                    tid: 7,
                    ..s.window.get()
                });
            }
        },
        ..Default::default()
    };
    blocked(before.run(both()), Omitted::Unavailable);
    assert_eq!((before.seen(Step::Text), before.seen(Prepare)), (0, 0));
    let during = Fixture {
        change: |s, step| {
            if step == Prepare {
                s.window.set(super::Focus {
                    hwnd: 8,
                    ..s.window.get()
                });
            }
        },
        ..Default::default()
    };
    blocked(during.run(both()), Omitted::Unavailable);
    assert_eq!(during.seen(Copy), 0);
}

#[test]
fn image_failure_preserves_caption_only_after_rechecking_stable_context() {
    let stable = Fixture {
        fail: Some(Copy),
        ..Default::default()
    };
    let items = stable.run(both());
    assert!(items.app.is_ok() && items.screen.err() == Some(Omitted::Unavailable));
    assert_eq!((stable.seen(Path), stable.seen(Step::Text)), (2, 2));

    let renamed = Fixture {
        change: |s, step| {
            if step == Copy {
                s.path.set(r"C:\Samples\Other.exe");
            }
        },
        ..Default::default()
    };
    blocked(renamed.run(both()), Omitted::Unavailable);
    assert_eq!(renamed.seen(Length), 1);
    let switched = Fixture {
        change: |s, step| {
            if step == Copy {
                s.title.set("另一页");
            }
        },
        ..Default::default()
    };
    blocked(switched.run(both()), Omitted::Unavailable);
    let locked = Fixture {
        change: |s, step| {
            if step == Copy {
                s.locked.set(true);
            }
        },
        ..Default::default()
    };
    blocked(locked.run(both()), Omitted::Locked);
    assert_eq!(locked.seen(Protect), 0);
}

#[test]
fn revocation_after_any_single_observation_prevents_the_next() {
    let full = Fixture::default();
    let items = full.run(both());
    assert!(items.app.is_ok() && items.screen.is_ok());
    let count = full.events.borrow().len();
    for cut in 0..=count {
        let s = Fixture::default();
        assert!(collect_from(both(), &s, || s.events.borrow().len() < cut, || true).is_err());
        assert_eq!(s.events.borrow().len(), cut);
    }
}

#[test]
fn a_lock_during_title_only_read_discards_the_caption() {
    let fixture = Fixture {
        change: |s, step| {
            if step == Step::Text {
                s.locked.set(true);
            }
        },
        ..Default::default()
    };
    let items = fixture.run(Scope {
        screen: false,
        ..both()
    });
    assert!(items.app.err() == Some(Omitted::Locked));
    assert!(items.screen.err() == Some(Omitted::Off));
    assert_eq!(fixture.seen(Prepare), 0);
}

#[test]
fn name_only_rechecks_process_and_never_queries_caption_length_or_text() {
    for screen in [false, true] {
        let fixture = Fixture::default();
        let scope = || Scope {
            app: AppMode::Name,
            screen,
            ..both()
        };
        let items = fixture.run(scope());
        let (attached, included) = crate::privacy::attachment::from_observation(items);
        assert_eq!(included.app, AppMode::Name);
        assert_eq!(included.screen, screen);
        assert_eq!(attached.app_fields(), ("Editor.exe", "Editor.exe"));
        assert_eq!(attached.screen.is_some(), screen);
        assert_eq!(
            (fixture.seen(Path), fixture.seen(Copy)),
            (2, usize::from(screen))
        );
        assert_eq!((fixture.seen(Length), fixture.seen(Step::Text)), (0, 0));

        let renamed = Fixture {
            change: |s, step| {
                if step == Path && s.seen(Path) == 2 {
                    s.path.set(r"C:\Samples\Other.exe");
                }
            },
            ..Default::default()
        };
        let items = renamed.run(scope());
        let (extra, sent) = crate::privacy::attachment::from_observation(items);
        assert_eq!(sent.app, AppMode::Off);
        assert_eq!(sent.app_reason, Some("采集条件不足"));
        assert_eq!(extra.app_fields(), ("隐身模式", ""));
        assert!(extra.screen.is_none());
        assert_eq!((renamed.seen(Length), renamed.seen(Step::Text)), (0, 0));

        let count = fixture.events.borrow().len();
        for cut in 0..=count {
            let s = Fixture::default();
            assert!(collect_from(scope(), &s, || s.events.borrow().len() < cut, || true).is_err());
            assert_eq!(s.events.borrow().len(), cut);
        }
    }
}

#[test]
fn excluded_name_only_short_circuits_before_any_caption_or_image() {
    let fixture = Fixture::default();
    let items = fixture.run(Scope {
        app: AppMode::Name,
        rules: &["editor.EXE".into()],
        ..both()
    });
    blocked(items, Omitted::Excluded);
    assert_eq!(fixture.seen(Path), 1);
    assert_eq!(
        (
            fixture.seen(Length),
            fixture.seen(Step::Text),
            fixture.seen(Prepare)
        ),
        (0, 0, 0)
    );
}

#[test]
fn saved_v1_prefix_protects_the_foreground_and_other_windows() {
    let rules = &["nOtEs.exe".to_owned()];
    let foreground = Fixture {
        path: Cell::new(r"C:\Samples\Notes.ExE.helper.exe"),
        ..Default::default()
    };
    blocked(foreground.run(Scope { rules, ..both() }), Omitted::Excluded);
    for step in [Length, Step::Text, Prepare, Copy] {
        assert_eq!(foreground.seen(step), 0);
    }

    let background = Fixture {
        other_path: r"C:\Other\Notes.EXE-副本.exe",
        layout: |s| Ok(background(s, [10, 10, 100, 100])),
        ..Default::default()
    };
    let items = background.run(Scope { rules, ..both() });
    assert!(items.app.is_ok());
    assert!(matches!(
        items.screen,
        Err(Omitted::Screen(ScreenBlock::Excluded))
    ));
    assert_eq!(background.seen(Copy), 0);
}

#[test]
fn picked_and_imported_names_block_other_locations_before_title_or_capture() {
    use crate::privacy::program::{legacy_rule, selected};
    let path = r"C:\Program Files\日记\editor.EXE";
    for name in [
        selected(path, |drive| drive == b'C').unwrap().to_owned(),
        legacy_rule(path).unwrap(),
    ] {
        let fixture = Fixture::default();
        assert_eq!(name, "editor.EXE");
        blocked(
            fixture.run(Scope {
                rules: &[name],
                ..both()
            }),
            Omitted::Excluded,
        );
        assert_eq!(fixture.seen(Path), 1);
        for step in [Length, Step::Text, Prepare, Copy] {
            assert_eq!(fixture.seen(step), 0);
        }
    }
}

#[test]
fn picker_only_returns_distinct_valid_basename_rules() {
    let source = Fixture::default();
    let applications = picker::names(
        &source,
        &[1, 2, 3, 4, 5, 6],
        true,
        |hwnd| {
            let mut window = source.window.get();
            window.hwnd = hwnd;
            match hwnd {
                1 => return None, // hidden or inaccessible
                2 => window.pid = std::process::id(),
                3 => source.path.set(r"C:\Apps\Σ.exe"),
                4 => source.path.set(r"\\test\share\ς.EXE"),
                5 => source.path.set(r"C:\Apps\invalid.exe:alternate"),
                6 => source.path.set(r"C:\Apps\Editor.exe"),
                _ => unreachable!(),
            }
            Some(window)
        },
        || true,
    )
    .unwrap_or_else(|_| panic!("valid desktop"));
    assert_eq!(applications.names, ["Editor.exe", "Σ.exe"]);
    assert!(applications.limited);
    assert_eq!(source.seen(Open), 4);
    assert_eq!(source.seen(Path), 4);
    assert_eq!(source.events.borrow().len(), 8);
}

#[test]
fn a_pointed_window_only_queries_its_original_executable() {
    let source = Fixture::default();
    let expected = source.window.get();
    let owner = |hwnd| {
        assert_eq!(hwnd, expected.hwnd);
        Some(source.window.get())
    };
    assert!(picker::selected(&source, expected, owner, || false).is_none());
    source.window.set(super::Focus { tid: 4, ..expected });
    assert!(picker::selected(&source, expected, owner, || true).is_none());
    assert!(source.events.borrow().is_empty());

    source.window.set(expected);
    let name = picker::selected(&source, expected, owner, || true).unwrap();
    assert_eq!(&*name, "Editor.exe");
    assert_eq!(&*source.events.borrow(), &[Open, Path]);

    source.events.borrow_mut().clear();
    source
        .path
        .set(r"C:\Windows\System32\ApplicationFrameHost.exe");
    assert!(picker::selected(&source, expected, owner, || true).is_none());
    source.events.borrow_mut().clear();
    let revoked = || source.seen(Open) == 0;
    assert!(picker::selected(&source, expected, owner, revoked).is_none());
    assert_eq!(&*source.events.borrow(), &[Open]);
}

#[test]
fn picker_rechecks_the_owner_and_never_releases_a_cancelled_partial_list() {
    for step in [Open, Path] {
        let source = Fixture::default();
        let window = || {
            let mut observed = source.window.get();
            if source.seen(step) > 0 {
                observed.tid += 1;
            }
            observed
        };
        let apps = picker::names(&source, &[1], false, |_| Some(window()), || true)
            .unwrap_or_else(|_| panic!("valid desktop"));
        assert!(apps.names.is_empty());
        assert_eq!(source.seen(Path), usize::from(step == Path));

        let source = Fixture::default();
        let result = picker::names(
            &source,
            &[1, 2, 3],
            false,
            |hwnd| {
                Some(super::Focus {
                    hwnd,
                    ..source.window.get()
                })
            },
            || source.seen(step) < 2,
        );
        assert!(matches!(
            result,
            Err(crate::privacy::PickerError::Cancelled)
        ));
        assert_eq!(source.seen(Open), 2);
        assert_eq!(source.seen(Path), 1 + usize::from(step == Path));
    }
}
