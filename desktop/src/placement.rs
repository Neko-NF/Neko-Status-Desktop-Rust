//! GPUI supplies logical pixels. On Windows the maximized bounds hold the restore rectangle.
//! Never persist a display identifier, user data or the geometry of a demo window.
use gpui_kit::{
    App, Bounds, Context, Pixels, PlatformDisplay, Window, WindowBounds, WindowOptions, point, px,
    size,
};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    rc::Rc,
};

pub(crate) const WINDOW_FILE: &str = "window-v1";
const MIN: (f32, f32) = (320., 360.);
type Rect = Bounds<Pixels>;
type Origin = (i32, i32);

fn origin(display: &dyn PlatformDisplay) -> Origin {
    let p = display.bounds().origin;
    (p.x.to_i32(), p.y.to_i32())
}

fn work_area(display: &dyn PlatformDisplay) -> Rect {
    // GPUI 0.3's Windows backend round-trips WINDOWPLACEMENT.rcNormalPosition
    // in workspace coordinates. Do not apply the left/top taskbar inset twice.
    #[cfg(windows)]
    {
        Bounds::new(display.bounds().origin, display.visible_bounds().size)
    }
    #[cfg(not(windows))]
    {
        display.visible_bounds()
    }
}

#[derive(Clone, Copy)]
struct Placement {
    display: Origin,
    restore: Rect,
    maximized: bool,
}

impl Placement {
    fn parse(input: &str) -> Option<Self> {
        let mut values = input.split_whitespace().map(str::parse::<i32>);
        let mut value = || values.next()?.ok();
        let display = (value()?, value()?);
        let (x, y, w, h, zoom) = (value()?, value()?, value()?, value()?, value()?);
        if w <= 0 || h <= 0 || !matches!(zoom, 0 | 1) || values.next().is_some() {
            return None;
        }
        Some(Self {
            display,
            restore: Bounds::new(
                point(px(x as f32), px(y as f32)),
                size(px(w as f32), px(h as f32)),
            ),
            maximized: zoom == 1,
        })
    }

    fn read() -> Option<Self> {
        let mut line = String::new();
        File::open(path()?)
            .ok()?
            .take(128)
            .read_to_string(&mut line)
            .ok()?;
        (line.len() < 128).then(|| Self::parse(&line))?
    }

    fn save(self, path: PathBuf) -> std::io::Result<()> {
        let r = self.restore;
        let (dx, dy) = self.display;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create_new(&tmp)?;
        let result = writeln!(
            out,
            "{dx} {dy} {} {} {} {} {}",
            r.origin.x.to_i32(),
            r.origin.y.to_i32(),
            r.size.width.to_i32(),
            r.size.height.to_i32(),
            u8::from(self.maximized)
        );
        drop(out);
        if let Err(err) = result.and_then(|_| fs::rename(&tmp, &path)) {
            let _ = fs::remove_file(tmp);
            return Err(err);
        }
        Ok(())
    }
}

fn path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    base.is_absolute()
        .then(|| base.join("NekoStatusDesktopRust").join(WINDOW_FILE))
}

// Leave room for the native title bar and resize frame, even at high DPI.
fn limits(work: Rect) -> (f32, f32) {
    (
        (work.size.width.as_f32() - 32.).max(1.),
        (work.size.height.as_f32() - 56.).max(1.),
    )
}

fn fit(work: Rect, screen: Origin, saved: Option<Placement>) -> WindowBounds {
    let (max_w, max_h) = limits(work);
    let preferred = saved.map_or_else(
        || size(px(1120f32.min(max_h * 1.62)), px(720f32.min(max_w / 1.52))),
        |p| p.restore.size,
    );
    let width = preferred.width.as_f32().max(MIN.0).min(max_w);
    let height = preferred.height.as_f32().max(MIN.1).min(max_h);
    let size = size(px(width), px(height));
    let center = work.center() - size.center();
    let pos = saved
        .filter(|p| p.display == screen)
        .map_or(center, |p| p.restore.origin);
    let start = work.origin + point(px(16.), px(28.));
    let x = pos.x.clamp(start.x, start.x + px(max_w - width));
    let y = pos.y.clamp(start.y, start.y + px(max_h - height));
    let rect = Bounds::new(point(x, y), size);
    if saved.is_some_and(|p| p.maximized) {
        WindowBounds::Maximized(rect)
    } else {
        WindowBounds::Windowed(rect)
    }
}

pub fn options(cx: &App, remember: bool) -> WindowOptions {
    let saved = remember.then(Placement::read).flatten();
    let display = saved
        .and_then(|p| {
            cx.displays()
                .into_iter()
                .find(|d| origin(d.as_ref()) == p.display)
        })
        .or_else(|| cx.primary_display());
    let mut options = WindowOptions::default();
    if let Some(d) = display {
        let work = work_area(d.as_ref());
        options.display_id = Some(d.id());
        options.window_bounds = Some(fit(work, origin(d.as_ref()), saved));
        let (max_w, max_h) = limits(work);
        options.window_min_size = Some(size(px(MIN.0.min(max_w)), px(MIN.1.min(max_h))));
    }
    options
}

pub fn track<T: 'static>(window: &mut Window, cx: &mut Context<T>, remember: bool) {
    if !remember {
        return;
    }
    let Some(path) = path() else { return };
    let Some(display) = window.display(cx) else {
        return;
    };
    let state = window.window_bounds();
    let last = Rc::new(Cell::new(Placement {
        display: origin(display.as_ref()),
        restore: state.get_bounds(),
        maximized: matches!(state, WindowBounds::Maximized(_)),
    }));
    let bounds = last.clone();
    cx.observe_window_bounds(window, move |_, window, _| {
        let state = window.window_bounds();
        // GPUI X11 reports the full screen-sized bounds while maximized.
        let r = match state {
            WindowBounds::Maximized(_) if cfg!(target_os = "linux") => bounds.get().restore,
            _ => state.get_bounds(),
        };
        if window.is_visible() && r.size.width > px(0.) && r.size.height > px(0.) {
            bounds.set(Placement {
                restore: r,
                maximized: matches!(state, WindowBounds::Maximized(_)),
                ..bounds.get()
            });
        }
    })
    .detach();
    let moved = last.clone();
    cx.observe_window_display(window, move |_, window, cx| {
        if let Some(d) = window.display(cx) {
            moved.set(Placement {
                display: origin(d.as_ref()),
                ..moved.get()
            });
        }
    })
    .detach();
    // The content entity lives exactly as long as this window. A read-only profile
    // may lose a preference, but must never keep the window from closing.
    cx.on_release(move |_, _| {
        let _ = last.get().save(path);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_screen_recenters_zoomed_restore_bounds() {
        let saved = Placement::parse("-1920 0 -1810 90 1120 720 1");
        let work = Bounds::new(point(px(0.), px(0.)), size(px(1366.), px(728.)));
        let WindowBounds::Maximized(rect) = fit(work, (0, 0), saved) else {
            panic!()
        };
        assert_eq!(rect.center(), work.center());
        assert_eq!(rect.size, size(px(1120.), px(672.)));
    }

    #[test]
    fn negative_origin_and_bad_settings() {
        assert!(Placement::parse("0 0 0 0 -5 600 1").is_none());
        assert!(Placement::parse("0 0 0 0 500 600 2").is_none());
        let work = Bounds::new(point(px(-1280.), px(0.)), size(px(1280.), px(760.)));
        let saved = Placement::parse("-1280 0 -1000 30 900 540 0");
        assert_eq!(
            fit(work, (-1280, 0), saved).get_bounds(),
            saved.unwrap().restore
        );
    }
}
