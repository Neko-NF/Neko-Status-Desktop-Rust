use super::{
    CANCELLED, Frame, Method, desktop_guard,
    wait::{self, LATE, Wait},
};
use std::{
    cell::Cell,
    ptr::null_mut,
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, GetLastError, HWND},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::*,
    },
    System::{
        StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_IO},
        SystemInformation::GetTickCount,
        Threading::GetCurrentThreadId,
    },
    UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const ID: i32 = 0x4e53;
const CHORD: u32 = MOD_CONTROL | MOD_SHIFT;
const KEY: u32 = VK_F8 as u32;

thread_local! {
    static CHANGES: Cell<u64> = const { Cell::new(0) };
    static WAITING_FOR_OTHER: Cell<Option<isize>> = const { Cell::new(None) };
}

unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // No borrowed context or desktop data survives this callback. Out-of-
    // context callbacks run on the registering thread when it pumps messages.
    let _ = CHANGES.try_with(|count| count.set(count.get().wrapping_add(1)));
    // Latch a return to Neko even if it is already minimized again by
    // the next poll. No external window handle is retained.
    let _ = WAITING_FOR_OTHER.try_with(|owner| {
        if owner.get() == Some(hwnd as isize) {
            owner.set(None);
        }
    });
}

struct Watch(HWINEVENTHOOK);
impl Watch {
    fn install(owner: isize) -> Result<Self, &'static str> {
        // SAFETY: the callback is static and does not dereference arguments.
        // Only foreground transitions during this one operation are observed.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Err("无法确认窗口切换，请重试");
        }
        WAITING_FOR_OTHER.set(Some(owner));
        Ok(Self(hook))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: owned by the installing worker until this scope ends.
        unsafe { UnhookWinEvent(self.0) };
        WAITING_FOR_OTHER.set(None);
    }
}

struct Shortcut(bool);
impl Shortcut {
    fn register(method: Method) -> Result<Self, &'static str> {
        if method == Method::Delay {
            return Ok(Self(false));
        }
        // SAFETY: null targets this worker's queue. Never unregister another
        // registration or silently change the user's chosen method.
        if unsafe { RegisterHotKey(null_mut(), ID, CHORD | MOD_NOREPEAT, KEY) } == 0 {
            return Err(
                if unsafe { GetLastError() } == ERROR_HOTKEY_ALREADY_REGISTERED {
                    "Ctrl+Shift+F8 已被占用，可改用倒计时"
                } else {
                    "无法启用 Ctrl+Shift+F8，可改用倒计时"
                },
            );
        }
        Ok(Self(true))
    }

    fn release(&mut self) -> Result<(), &'static str> {
        // SAFETY: only our successful registration on this same worker.
        if self.0 && unsafe { UnregisterHotKey(null_mut(), ID) } == 0 {
            return Err(CANCELLED);
        }
        self.0 = false;
        Ok(())
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn pump(shortcut: bool) -> Result<Option<Duration>, &'static str> {
    let mut age = None;
    for _ in 0..8 {
        let mut msg = MSG::default();
        // SAFETY: this single-use worker owns no UI windows. Never block
        // awaiting a key. Pumping delivers pending foreground transitions.
        if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 {
            return WAITING_FOR_OTHER.get().map(|_| age).ok_or(CANCELLED);
        }
        if msg.message == WM_QUIT {
            return Err(CANCELLED);
        }
        if msg.message == WM_HOTKEY {
            if !shortcut
                || age.is_some()
                || !msg.hwnd.is_null()
                || msg.wParam != ID as usize
                || msg.lParam != ((KEY << 16) | CHORD) as isize
            {
                return Err(CANCELLED);
            }
            // A posted message alone is insufficient. Check only this chord,
            // only upon a matching notification; never poll arbitrary keys.
            // SAFETY: these calls read scalar state and retain no pointers.
            if [VK_CONTROL, VK_SHIFT, VK_F8]
                .iter()
                .any(|&key| unsafe { GetAsyncKeyState(i32::from(key)) >= 0 })
            {
                return Err("未能确认快捷键，请重试");
            }
            let ms = unsafe { GetTickCount() }.wrapping_sub(msg.time);
            age = Some(Duration::from_millis(u64::from(ms)));
        }
    }
    Err(CANCELLED)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Window {
    hwnd: HWND,
    pid: u32,
    tid: u32,
}

fn receives_input(tid: u32) -> bool {
    let mut active = 0i32;
    // SAFETY: borrowed thread desktop. UOI_IO only reports whether this
    // is the input desktop. No names are read and no desktop is switched.
    unsafe {
        let desktop = GetThreadDesktop(tid);
        !desktop.is_null()
            && GetUserObjectInformationW(
                desktop,
                UOI_IO,
                (&raw mut active).cast(),
                size_of::<i32>() as u32,
                null_mut(),
            ) != 0
            && active != 0
    }
}

impl Window {
    fn read(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let mut cloaked = 0u32;
        // SAFETY: borrowed window and local output. Never send a synchronous
        // message to the window or read its caption.
        unsafe {
            if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || GetAncestor(hwnd, GA_ROOT) != hwnd {
                return None;
            }
            // Windows can leave WS_VISIBLE set on another virtual desktop.
            // Require a positive DWM check even when our window is minimized.
            if DwmGetWindowAttribute(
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
            if pid == 0 || tid == 0 || (pid == std::process::id() && !receives_input(tid)) {
                return None;
            }
            Some(Self { hwnd, pid, tid })
        }
    }

    fn minimized(self) -> Result<bool, &'static str> {
        if Self::read(self.hwnd) != Some(self) {
            return Err(CANCELLED);
        }
        // SAFETY: query only. Closing, hiding, or changing owners cancels.
        Ok(unsafe { IsIconic(self.hwnd) != 0 })
    }

    fn active(self) -> bool {
        // SAFETY: query only. Reject the UI thread before touching its queue.
        self.pid == std::process::id()
            && self.minimized() == Ok(false)
            && unsafe { GetCurrentThreadId() != self.tid && GetForegroundWindow() == self.hwnd }
    }
}

pub(super) fn on_preview_desktop(hwnd: isize) -> bool {
    Window::read(hwnd as HWND).is_some_and(|w| w.pid == std::process::id())
}

pub(super) fn restore(hwnd: isize, epoch: u64) -> bool {
    let current = || desktop_guard::generation() == epoch && !desktop_guard::closing();
    if !current() || !desktop_guard::available() {
        return false;
    }
    let Some(window) = Window::read(hwnd as HWND) else {
        return false;
    };
    // The live GPUI view must provide its own HWND on its owning thread.
    // SAFETY: GetCurrentThreadId returns a scalar and takes no arguments.
    if window.pid != std::process::id() || window.tid != unsafe { GetCurrentThreadId() } {
        return false;
    }
    let Ok(minimized) = window.minimized() else {
        return false;
    };
    if !desktop_guard::available() || !current() {
        return false;
    }
    // SAFETY: this is the original, rechecked window owned by this thread.
    // Never activate the window or override the user's chosen foreground.
    !minimized || unsafe { ShowWindowAsync(window.hwnd, SW_SHOWNOACTIVATE) != 0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    window: Window,
    changes: u64,
    monitor: HMONITOR,
    device: [u16; 32],
    size: [i32; 2],
}

fn target() -> Option<Target> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: borrowed handles, one sized local output. The native image
    // guard additionally checks physical mode, all edges and visible owners.
    unsafe {
        let window = Window::read(GetForegroundWindow())?;
        if window.pid == std::process::id() || IsIconic(window.hwnd) != 0 {
            return None;
        }
        let monitor = MonitorFromWindow(window.hwnd, MONITOR_DEFAULTTONULL);
        if monitor.is_null()
            || GetMonitorInfoW(monitor, (&raw mut info).cast()) == 0
            || info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY == 0
            || info.szDevice[0] == 0
            || !info.szDevice.contains(&0)
            || GetForegroundWindow() != window.hwnd
        {
            return None;
        }
        let rect = info.monitorInfo.rcMonitor;
        if rect.left != 0 || rect.top != 0 || rect.right <= 0 || rect.bottom <= 0 {
            return None;
        }
        Some(Target {
            window,
            changes: CHANGES.get(),
            monitor,
            device: info.szDevice,
            size: [rect.right, rect.bottom],
        })
    }
}

pub(super) fn run(
    method: Method,
    hwnd: isize,
    rules: &[String],
    epoch: u64,
    current: impl Fn() -> bool,
    rules_current: impl Fn() -> bool,
) -> Result<Frame, &'static str> {
    let start = Instant::now();
    let wall = SystemTime::now();
    let elapsed = || wait::elapsed(start.elapsed(), wall.elapsed().map_err(|_| LATE)?);
    if !current() || !desktop_guard::available() {
        return Err(CANCELLED);
    }
    let original = Window::read(hwnd as HWND)
        .filter(|w| w.active())
        .ok_or(CANCELLED)?;
    let _watch = Watch::install(hwnd)?;
    let mut key = Shortcut::register(method)?;
    if !current() || !desktop_guard::available() || !original.active() || !current() {
        return Err(CANCELLED);
    }
    if elapsed()? > wait::MAX_GAP {
        return Err(LATE);
    }
    // SAFETY: post to our own rechecked window. A successful post is not
    // evidence of minimization; wait for IsIconic and an external foreground.
    if unsafe { ShowWindowAsync(original.hwnd, SW_MINIMIZE) } == 0 {
        return Err("未能最小化 Neko，请重试");
    }

    let mut wait = Wait::new(method);
    let (selected, fired) = loop {
        if !current() || !desktop_guard::available() {
            return Err(CANCELLED);
        }
        let press = pump(method == Method::Shortcut)?;
        let minimized = original.minimized()?;
        let external = if minimized { target() } else { None };
        let now = elapsed()?;
        if let Some(ready) = wait.tick(now, minimized, external, press)? {
            break (ready, now);
        }
        std::thread::sleep(Duration::from_millis(16));
    };
    key.release()?;
    let status = || {
        if !current() || !original.minimized()? || pump(false)?.is_some() {
            return Err(CANCELLED);
        }
        let observed = target();
        Ok((elapsed()?, observed))
    };
    wait::take(selected, fired, status, |live| {
        if !rules_current() || !live() {
            return Err("设置已变化，未能截图");
        }
        let frame = super::super::capture(rules, epoch, live)?;
        if !rules_current() || !live() {
            return Err("设置已变化，已丢弃截图");
        }
        Ok(frame)
    })
}
