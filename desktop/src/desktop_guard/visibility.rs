//! Bounds of a GPUI paint in the foreground window's physical client area.
//! Reject visible windows above the area. Z-order snapshots cannot prove that
//! a frame was presented, detect every overlay or replace mask and session checks.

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
fn disjoint([l, t, r, b]: [i32; 4], [x, y, u, v]: [i32; 4]) -> bool {
    // A zero-sized window paints nothing. Reversed coordinates are unknown.
    x <= u && y <= v && (x == u || y == v || u <= l || x >= r || v <= t || y >= b)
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

#[cfg(windows)]
mod native {
    use super::disjoint;
    #[cfg(not(test))]
    use super::{contains, pixels};
    #[cfg(not(test))]
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::{
            Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO,
                MonitorFromRect,
            },
        },
        UI::HiDpi::*,
    };
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        UI::WindowsAndMessaging::*,
    };

    #[cfg(not(test))]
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

    fn clear_above(target: HWND, area: [i32; 4]) -> bool {
        // Stop at our window. Bound a changing Z-order and reject incomplete walks.
        // SAFETY: borrowed desktop HWNDs, synchronous queries into local outputs.
        // No window text, process identity, hooks or messages to other apps.
        unsafe {
            let mut other = GetTopWindow(std::ptr::null_mut());
            for _ in 0..256 {
                if other == target {
                    return true;
                }
                let mut info = WINDOWINFO {
                    cbSize: size_of::<WINDOWINFO>() as u32,
                    ..Default::default()
                };
                if other.is_null() || GetWindowInfo(other, &mut info) == 0 {
                    return false;
                }
                if info.dwStyle & (WS_VISIBLE | WS_MINIMIZE) == WS_VISIBLE
                    && !disjoint(area, edges(info.rcWindow))
                    && !invisible(other, info.dwExStyle)
                {
                    return false;
                }
                other = GetWindow(other, GW_HWNDNEXT);
            }
        }
        false
    }

    fn invisible(hwnd: HWND, style: u32) -> bool {
        // Tool, disabled, click-through and nonactivating windows can all draw.
        // SAFETY: borrowed HWND and sized local outputs. Unknown means blocking.
        unsafe {
            let mut cloaked = 0u32;
            let mut alpha = 255;
            let mut flags = 0;
            (DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0)
                || (style & WS_EX_LAYERED != 0
                    && GetLayeredWindowAttributes(
                        hwnd,
                        std::ptr::null_mut(),
                        &mut alpha,
                        &mut flags,
                    ) != 0
                    && flags & LWA_ALPHA != 0
                    && alpha == 0)
        }
    }

    #[cfg(not(test))]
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
                || !clear_above(hwnd, area)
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

    #[test]
    #[ignore = "requires permission to create a private Win32 desktop"]
    fn topmost_on_private_desktop() {
        use std::ptr::{null, null_mut};
        use windows_sys::{
            Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
            w,
        };

        // SAFETY: Only the dedicated worker attaches to this new desktop. Never
        // switch the input desktop, activate a window or inspect the foreground.
        std::thread::spawn(|| unsafe {
            let original = GetThreadDesktop(GetCurrentThreadId());
            assert!(!original.is_null());
            let name: Vec<_> = format!("NekoTest-{}\0", uuid::Uuid::new_v4())
                .encode_utf16()
                .collect();
            let access = DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS;
            let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, access, null());
            assert!(
                !desktop.is_null(),
                "CreateDesktopW: {}",
                std::io::Error::last_os_error()
            );
            assert_ne!(SetThreadDesktop(desktop), 0);

            let show = |style, order, x| {
                let hwnd = CreateWindowExW(
                    style,
                    w!("STATIC"),
                    null(),
                    WS_POPUP,
                    x,
                    30,
                    100,
                    100,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                assert!(!hwnd.is_null());
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                assert_ne!(SetWindowPos(hwnd, order, x, 30, 100, 100, flags), 0);
                hwnd
            };
            let target = show(0, HWND_TOP, 30);
            let overlay = show(WS_EX_NOACTIVATE | WS_EX_TOPMOST, HWND_TOPMOST, 300);
            let info = |hwnd| {
                let mut info = WINDOWINFO {
                    cbSize: size_of::<WINDOWINFO>() as u32,
                    ..Default::default()
                };
                assert_ne!(GetWindowInfo(hwnd, &mut info), 0);
                assert_ne!(info.dwStyle & WS_VISIBLE, 0);
                info
            };
            let window = info(target);
            let area = edges(window.rcClient);
            assert_eq!(window.dwExStyle & WS_EX_TOPMOST, 0);
            assert_ne!(info(overlay).dwExStyle & WS_EX_TOPMOST, 0);
            assert_eq!(GetTopWindow(null_mut()), overlay);
            let disjoint = clear_above(target, area);
            assert_ne!(
                SetWindowPos(overlay, HWND_TOPMOST, 30, 30, 100, 100, SWP_NOACTIVATE),
                0
            );
            let visible = !invisible(overlay, info(overlay).dwExStyle);
            let overlapping = clear_above(target, area);
            assert_ne!(DestroyWindow(overlay), 0);
            let removed = clear_above(target, area);
            assert_ne!(DestroyWindow(target), 0);
            assert_ne!(
                SetThreadDesktop(original),
                0,
                "detach: {}",
                std::io::Error::last_os_error()
            );
            assert_ne!(
                CloseDesktop(desktop),
                0,
                "close: {}",
                std::io::Error::last_os_error()
            );
            assert!(visible, "test overlay is cloaked");
            assert_eq!([disjoint, overlapping, removed], [true, false, true]);
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_any_overlap_but_allow_contacts_and_empty_windows() {
        let panel = [-300, 100, 50, 400];
        for bounds in [
            [-301, 50, -300, 101],
            [50, 200, 60, 201],
            [-100, 0, 0, 100],
            [-200, 400, 0, 410],
            [0, 200, 0, 210],
            [0, 200, 1, 200],
        ] {
            assert!(disjoint(panel, bounds));
        }
        for bounds in [
            panel,
            [-500, 0, 900, 900],
            [-301, 50, -299, 101],
            [49, 399, 50, 400],
            [1, 100, 0, 110],
            [0, 110, 1, 100],
        ] {
            assert!(!disjoint(panel, bounds));
        }
    }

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
