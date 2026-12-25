use super::{Focus, PickerError, RunningApps, names};
use crate::desktop_guard::{self, Foreground};
use std::{
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_CANCELLED, ERROR_MORE_DATA, ERROR_SUCCESS, GetLastError, HWND, SetLastError,
    },
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow},
    },
    System::StationsAndDesktops::EnumDesktopWindows,
    UI::WindowsAndMessaging::*,
};

const MAX_VISITED: usize = 2048;
const MAX_VISIBLE: usize = 256;

struct Windows<'a> {
    stop: &'a AtomicBool,
    epoch: u64,
    handles: Vec<isize>,
    visited: usize,
    limited: bool,
}

impl Windows<'_> {
    fn current(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && !desktop_guard::closing()
            && desktop_guard::generation() == self.epoch
    }
}

unsafe extern "system" fn visit(hwnd: HWND, context: isize) -> i32 {
    // SAFETY: EnumDesktopWindows is synchronous. The exclusive stack borrow
    // lives through the call and no other code accesses it during callbacks.
    let state = unsafe { &mut *(context as *mut Windows<'_>) };
    if !state.current() {
        unsafe { SetLastError(ERROR_CANCELLED) };
        return 0;
    }
    if state.visited == MAX_VISITED || state.handles.len() == MAX_VISIBLE {
        state.limited = true;
        unsafe { SetLastError(ERROR_MORE_DATA) };
        return 0;
    }
    state.visited += 1;
    // SAFETY: borrowed window handle only. The bounded vector was preallocated.
    if unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
        state.handles.push(hwnd as isize);
    }
    1
}

pub(super) fn owner(raw: isize, extra_exclusions: u32) -> Option<Focus> {
    let hwnd = raw as HWND;
    let mut pid = 0;
    let mut cloaked = 0u32;
    // SAFETY: query only. The DWM attribute and PID buffers are local
    // DWORDs. None of these calls sends a pointer into a foreign process.
    unsafe {
        if matches!(raw, 0 | -1)
            || hwnd == GetShellWindow()
            || hwnd == GetDesktopWindow()
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetAncestor(hwnd, GA_ROOTOWNER) != hwnd
            || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_null()
        {
            return None;
        }
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (style == 0 && GetLastError() != ERROR_SUCCESS)
            || style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | extra_exclusions) != 0
            || DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            ) != 0
            || cloaked != 0
        {
            return None;
        }
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        Some(Focus {
            hwnd: raw,
            pid,
            tid,
        })
    }
}

pub(in crate::privacy) fn list(
    window: Foreground,
    epoch: u64,
    stop: &AtomicBool,
) -> Result<RunningApps, PickerError> {
    let mut state = Windows {
        stop,
        epoch,
        handles: Vec::with_capacity(MAX_VISIBLE),
        visited: 0,
        limited: false,
    };
    if !state.current() || !window.valid() || !state.current() {
        return Err(PickerError::Cancelled);
    }
    // SAFETY: NULL restricts enumeration to this thread's desktop. The editor
    // must still own the foreground on the unlocked default input desktop.
    let ok = unsafe { EnumDesktopWindows(null_mut(), Some(visit), (&raw mut state) as isize) };
    let current = || state.current() && window.valid() && state.current();
    if !current() {
        return Err(PickerError::Cancelled);
    }
    if ok == 0 && !state.limited {
        return Err(PickerError::Unavailable);
    }
    names(
        &super::super::windows::Desktop,
        &state.handles,
        state.limited,
        |hwnd| owner(hwnd, 0),
        current,
    )
}
