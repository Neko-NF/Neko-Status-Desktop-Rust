//! The release event is the only selection. Never sample the cursor while moving.
use super::{Focus, selected, windows::owner};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    System::SystemInformation::GetTickCount,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, IsWindowEnabled, ReleaseCapture},
        WindowsAndMessaging::*,
    },
};
use zeroize::Zeroizing;

pub(crate) fn captured(hwnd: isize) -> bool {
    // SAFETY: GPUI captured this thread's mouse before dispatching MouseDown.
    hwnd != 0 && unsafe { GetCapture() as isize == hwnd }
}

pub(crate) fn cancel(hwnd: isize) {
    if captured(hwnd) {
        // SAFETY: only release this thread's capture for the original window.
        unsafe { ReleaseCapture() };
    }
}

pub(crate) struct Target {
    point: POINT,
    expected: Focus,
}

impl Target {
    pub(crate) fn at_release(hwnd: isize, [x, y]: [i32; 2]) -> Option<Self> {
        let mut point = POINT { x, y };
        // SAFETY: mouse-up is dispatched synchronously after GPUI releases
        // capture. Use signed Windows coordinates, not a later cursor position.
        unsafe {
            if hwnd == 0
                || !GetCapture().is_null()
                || GetTickCount().wrapping_sub(GetMessageTime() as u32) > 500
                || ClientToScreen(hwnd as HWND, &mut point) == 0
            {
                return None;
            }
            let msg = GetMessagePos();
            if point.x != msg as i16 as i32 || point.y != (msg >> 16) as i16 as i32 {
                return None;
            }
        }
        let expected = hit(point, None)?;
        Some(Self { point, expected })
    }

    pub(crate) fn name(self, current: impl Fn() -> bool) -> Option<Zeroizing<String>> {
        static LOOKUP: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = LOOKUP.try_lock().ok()?;
        selected(
            &super::super::windows::Desktop,
            self.expected,
            |hwnd| {
                if hit(self.point, Some(hwnd))? != self.expected {
                    return None;
                }
                owner(hwnd, WS_EX_TRANSPARENT)
            },
            current,
        )
    }
}

fn hit(point: POINT, expected: Option<isize>) -> Option<Focus> {
    let mut pid = 0;
    let mut child_pid = 0;
    let mut client = point;
    // SAFETY: all handles are borrowed. Each query is restricted to the one
    // drop point. Reject disabled overlays that WindowFromPoint skips, as
    // well as children hosted by a different executable.
    unsafe {
        let child = WindowFromPoint(point);
        let hwnd = GetAncestor(child, GA_ROOT);
        let desktop = GetDesktopWindow();
        if child.is_null()
            || hwnd.is_null()
            || desktop.is_null()
            || expected.is_some_and(|target| target != hwnd as isize)
            || hwnd == desktop
            || hwnd == GetShellWindow()
            || ScreenToClient(desktop, &mut client) == 0
            || ChildWindowFromPointEx(desktop, client, CWP_SKIPINVISIBLE) != hwnd
            || IsWindowEnabled(hwnd) == 0
            || GetWindowThreadProcessId(child, &mut child_pid) == 0
        {
            return None;
        }
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        (pid != 0 && tid != 0 && pid == child_pid && pid != std::process::id()).then_some(Focus {
            hwnd: hwnd as isize,
            pid,
            tid,
        })
    }
}
