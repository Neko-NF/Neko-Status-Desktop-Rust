use super::*;
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Desktop,
    Focus,
    Open,
    Path,
    Length,
    Text,
    Prepare,
    Copy,
    Protect,
}

use Step::*;

struct Fixture {
    events: RefCell<Vec<Step>>,
    window: Cell<super::Focus>,
    path: Cell<&'static str>,
    title: Cell<&'static str>,
    change: fn(&Self, Step),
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
            title: Cell::new("夜航📝"),
            change: |_, _| {},
            locked: Cell::new(false),
            fail: None,
            truncated: false,
        }
    }
}

impl Fixture {
    fn step(&self, step: Step) -> Option<()> {
        self.events.borrow_mut().push(step);
        (self.change)(self, step);
        (self.fail != Some(step)).then_some(())
    }

    fn seen(&self, step: Step) -> usize {
        self.events.borrow().iter().filter(|&&s| s == step).count()
    }

    fn run(&self, scope: Scope<'_>) -> Collection {
        collect_from(scope, self, || true).unwrap_or_else(|_| panic!("unexpected cancellation"))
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

impl Source for Fixture {
    type Process = ();

    fn unlocked(&self) -> bool {
        self.step(Desktop).is_some() && !self.locked.get()
    }

    fn foreground(&self) -> Option<super::Focus> {
        self.step(Step::Focus)?;
        Some(self.window.get())
    }

    fn open(&self, _pid: u32) -> Option<()> {
        self.step(Open)
    }

    fn path(&self, _: &(), buffer: &mut [u16]) -> Option<usize> {
        self.step(Path)?;
        copy(self.path.get(), buffer)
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

fn blocked(items: Collection, why: Omitted) {
    assert!(items.app.err() == Some(why));
    assert!(items.screen.err() == Some(why));
}

#[test]
fn no_foreground_without_authorization_or_reliable_desktop() {
    let fixture = Fixture::default();
    assert!(collect_from(both(), &fixture, || false).is_err());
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
    blocked(fixture.run(both()), Omitted::Unavailable);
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
        assert!(collect_from(both(), &s, || s.events.borrow().len() < cut).is_err());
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
            assert!(collect_from(scope(), &s, || s.events.borrow().len() < cut).is_err());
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
