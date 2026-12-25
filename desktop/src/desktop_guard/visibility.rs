//! Bounds of a GPUI paint in the foreground window's physical client area.
//! This does not certify presentation, occlusion, content masks or session state.

/// Pass the logical edges, scale and logical viewport from the same paint.
/// Recheck at the point of use. Moving a window need not repaint it.
pub(crate) fn fits(hwnd: isize, rect: [f32; 4], scale: f32, viewport: [f32; 2]) -> bool {
    #[cfg(all(windows, not(test)))]
    {
        stable(|| native::read(hwnd, rect, scale, viewport))
    }
    #[cfg(not(all(windows, not(test))))]
    {
        let _ = (hwnd, rect, scale, viewport);
        false
    }
}

#[cfg(any(windows, test))]
fn stable<T: PartialEq>(mut read: impl FnMut() -> Option<T>) -> bool {
    read().is_some_and(|first| read() == Some(first))
}

#[cfg(any(windows, test))]
fn contains([l, t, r, b]: [i32; 4], [x, y, u, v]: [i32; 4]) -> bool {
    l <= x && x < u && u <= r && t <= y && y < v && v <= b
}

#[cfg(any(windows, test))]
fn pixels(
    [l, t, r, b]: [i32; 4],
    dpi: u32,
    [x, y, u, v]: [f32; 4],
    scale: f32,
    [w, h]: [f32; 2],
) -> Option<[i32; 4]> {
    // GPUI Windows derives both viewport dimensions by dividing WM_SIZE
    // device pixels by GetDpiForWindow / 96. Reject stale resize/DPI frames.
    if dpi == 0 || scale != dpi as f32 / 96. {
        return None;
    }
    let axis = |start: i32, end: i32, a: f32, z: f32, viewport: f32| {
        let span = u16::try_from(end.checked_sub(start)?).ok()?;
        if viewport != f32::from(span) / scale
            || !(0. <= a && a < z && z <= viewport && (z - a) * scale >= 1.)
        {
            return None;
        }
        // Cover fractional edges outwards. A full viewport can round a
        // fraction past its physical extent when converted back from f32.
        let device = |x: f32| f64::from(x) * f64::from(scale);
        let left = start.checked_add(device(a).floor() as i32)?;
        let right = start.checked_add((device(z).ceil() as i32).min(i32::from(span)))?;
        (left < right).then_some((left, right))
    };
    let (left, right) = axis(l, r, x, u, w)?;
    let (top, bottom) = axis(t, b, y, v, h)?;
    Some([left, top, right, bottom])
}

#[cfg(all(windows, not(test)))]
mod native {
    use super::{contains, pixels};
    use windows_sys::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO,
                MonitorFromRect,
            },
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    };

    #[derive(PartialEq)]
    pub(super) struct Sample {
        thread: u32,
        client: [i32; 4],
        frame: [i32; 4],
        monitor: isize,
        bounds: [i32; 4],
        work: [i32; 4],
    }

    fn edges(r: RECT) -> [i32; 4] {
        [r.left, r.top, r.right, r.bottom]
    }

    pub(super) fn read(
        handle: isize,
        rect: [f32; 4],
        scale: f32,
        viewport: [f32; 2],
    ) -> Option<Sample> {
        let hwnd = handle as HWND;
        let mut pid = 0;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut window = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        let mut display = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut origin = POINT::default();
        let mut frame = RECT::default();
        let mut cloaked = 0_u32;
        // SAFETY: borrowed HWND, synchronous queries with sized local outputs.
        // Query only our GUI thread, never thread zero (global foreground).
        unsafe {
            if matches!(handle, 0 | -1) || GetForegroundWindow() != hwnd {
                return None;
            }
            let thread = GetWindowThreadProcessId(hwnd, &mut pid);
            if thread == 0
                || pid != std::process::id()
                || GetGUIThreadInfo(thread, &mut gui) == 0
                || gui.hwndActive != hwnd
                || gui.flags
                    & (GUI_INMOVESIZE | GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    != 0
                || GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                    != DPI_AWARENESS_PER_MONITOR_AWARE
                || GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd))
                    != DPI_AWARENESS_PER_MONITOR_AWARE
                || GetWindowInfo(hwnd, &mut window) == 0
                || window.dwStyle & (WS_VISIBLE | WS_MINIMIZE | WS_DISABLED | WS_CHILD)
                    != WS_VISIBLE
                || window.dwExStyle
                    & (WS_EX_LAYOUTRTL | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE)
                    != 0
                || ClientToScreen(hwnd, &mut origin) == 0
                || (origin.x, origin.y) != (window.rcClient.left, window.rcClient.top)
                || DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    (&raw mut cloaked).cast(),
                    size_of::<u32>() as u32,
                ) != 0
                || cloaked != 0
                || DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut frame).cast(),
                    size_of::<RECT>() as u32,
                ) != 0
            {
                return None;
            }
            let client = edges(window.rcClient);
            let frame = edges(frame);
            let area = pixels(client, GetDpiForWindow(hwnd), rect, scale, viewport)?;
            if !contains(frame, area) {
                return None;
            }
            let [left, top, right, bottom] = area;
            let monitor = MonitorFromRect(
                &RECT {
                    left,
                    top,
                    right,
                    bottom,
                },
                MONITOR_DEFAULTTONULL,
            );
            if monitor.is_null()
                || GetMonitorInfoW(monitor, &mut display) == 0
                || GetForegroundWindow() != hwnd
            {
                return None;
            }
            let bounds = edges(display.rcMonitor);
            let work = edges(display.rcWork);
            (contains(bounds, work) && contains(work, area)).then_some(Sample {
                thread,
                client,
                frame,
                monitor: monitor as isize,
                bounds,
                work,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_negative_origins_preserve_fractional_outer_edges() {
        let client = [-1920, -120, -670, 780];
        assert_eq!(
            pixels(client, 120, [0.5, 1.5, 99., 100.], 1.25, [1000., 720.]),
            Some([-1920, -119, -1796, 5])
        );
        for dpi in [96, 110, 120, 144, 168, 192, 240, 288, 384, 480] {
            let scale = dpi as f32 / 96.;
            let [w, h] = [1250. / scale, 900. / scale];
            assert_eq!(
                pixels(client, dpi, [0., 0., w, h], scale, [w, h]),
                Some(client)
            );
        }
    }

    #[test]
    fn stale_invalid_and_subpixel_frames_never_qualify() {
        let viewport = [800., 600.];
        let valid = [1., 1., 799., 599.];
        let client = [0, 0, 800, 600];
        for n in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1., 0.] {
            assert_eq!(pixels(client, 96, valid, n, viewport), None);
            assert_eq!(pixels(client, 96, valid, 1., [n, 600.]), None);
        }
        for r in [
            [-0.01, 1., 4., 5.],
            [1., 1., 801., 5.],
            [1., 1., 2., 601.],
            [2., 1., 1., 2.],
            [1., 1., 1.5, 2.],
            [0., 0., f32::NAN, 2.],
        ] {
            assert_eq!(pixels(client, 96, r, 1., viewport), None);
        }
        for c in [
            [0, 0, 801, 600],
            [0, 0, 800, 599],
            [0, 0, 0, 600],
            [i32::MIN, 0, i32::MAX, 600],
        ] {
            assert_eq!(pixels(c, 96, valid, 1., viewport), None);
        }
        assert_eq!(pixels(client, 120, valid, 1., viewport), None);
        assert_eq!(pixels(client, 0, valid, 1., viewport), None);
        assert!(!fits(1, valid, 1., viewport));
    }

    #[test]
    fn require_one_work_area_and_two_matching_observations() {
        let left = [-1920, 0, 0, 1040];
        let right = [0, 0, 1920, 1040];
        let crossing = [-1, 10, 2, 20];
        assert!(!contains(left, crossing) && !contains(right, crossing));
        assert!(contains(left, [-100, 0, 0, 1040]));
        assert!(!contains(right, [20, 0, 300, 1041]));
        assert!(!contains(right, [0, 0, 0, 0]));
        assert!(!contains([1, 1, 1919, 1039], [0, 1, 100, 100]));
        for (before, after, expected) in [
            (Some(left), Some(left), true),
            (Some(left), Some(right), false),
            (None, None, false),
            (Some(right), None, false),
        ] {
            let mut samples = [before, after].into_iter();
            assert_eq!(stable(|| samples.next().unwrap()), expected);
        }
    }
}
