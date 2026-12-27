//! The thread's outer message loop owns the host. Callbacks never borrow it,
//! even when USER32 dispatches messages synchronously during destruction.
mod sensors;
mod tray;
mod view;
use crate::monitor::{History, INTERVAL};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};
const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
const CLOSE: u32 = WM_APP + 3;
const QUIT: u32 = WM_APP + 4;
const THEME: u32 = WM_APP + 5;
const RESTORE: u32 = WM_APP + 6;
const TICK: u32 = WM_APP + 7;
const HOST: *const u16 = w!("NekoStatusRust.Resident.v1");
const DEMO_HOST: *const u16 = w!("NekoStatusRust.Demo.v1");
const WINDOW: *const u16 = w!("NekoStatusRust.Overview.v1");

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Host {
    instance: HINSTANCE,
    window: HWND,
    tray: tray::Tray,
    state: view::Snapshot,
    size: (i32, i32),
}
impl Host {
    fn refresh(&mut self) {
        self.state.tray = self.tray.active;
        if !self.window.is_null() {
            view::refresh(self.window, &self.state);
        }
    }
    fn open(&mut self) -> bool {
        if self.window.is_null() {
            self.state.tray = self.tray.active;
            self.window = view::create(self.instance, self.size, &self.state);
            if self.window.is_null() {
                return false;
            }
        }
        self.refresh();
        // SAFETY: window is a live top-level window on this thread.
        unsafe {
            if IsIconic(self.window) != 0 {
                ShowWindow(self.window, SW_RESTORE);
            } else {
                ShowWindow(self.window, SW_SHOW);
            }
            SetForegroundWindow(self.window);
        }
        true
    }
    fn release(&mut self) {
        if !self.window.is_null() {
            // SAFETY: the outer loop is the sole owner. Destruction also releases children.
            unsafe {
                if IsZoomed(self.window) == 0 && IsIconic(self.window) == 0 {
                    self.size = view::size(self.window);
                }
                DestroyWindow(self.window);
            }
            self.window = null_mut();
            view::clear();
        }
    }
    fn action(&mut self, mut msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        if msg == tray::NOTIFY {
            msg = self.tray.event(wp, lp).unwrap_or(WM_NULL);
        }
        match msg {
            SHOW => return self.open(),
            THEME => {
                self.state.dark = !self.state.dark;
                self.refresh();
            }
            HIDE | CLOSE => {
                if self.tray.check() {
                    self.release();
                } else if msg == CLOSE {
                    return false;
                } else if !self.window.is_null() {
                    self.refresh();
                    // SAFETY: no shell icon, retain a reachable taskbar window.
                    unsafe {
                        ShowWindow(self.window, SW_MINIMIZE);
                    }
                }
            }
            QUIT => return false,
            RESTORE | TICK => {
                let was_active = self.tray.active;
                if msg == RESTORE {
                    self.tray.add();
                } else {
                    if !self.state.demo {
                        LIVE.with_borrow(|h| self.state.history = h.clone());
                    }
                    if self.window.is_null() {
                        self.tray.check();
                    }
                }
                if !self.tray.active && self.window.is_null() {
                    return self.open();
                }
                if !self.state.demo || was_active != self.tray.active {
                    self.refresh();
                }
            }
            _ => {}
        }
        true
    }
    fn dispatch(&mut self) {
        let mut msg = MSG::default();
        // SAFETY: valid thread-local MSG. Never pass pointers to Host into USER32.
        unsafe {
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.message == WM_KEYDOWN
                    && !self.window.is_null()
                    && let Some(event) = view::key(self.window, &msg)
                {
                    enqueue(event, 0, 0);
                } else {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                // Pop before calling USER32: a popup may enter another message loop.
                while let Some((event, w, l)) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
                    if !self.action(event, w, l) {
                        return;
                    }
                }
            }
        }
    }
}

thread_local! {
    static SHELL_RESTART: Cell<u32> = const { Cell::new(0) };
    static SINK:Cell<HWND>=const{Cell::new(null_mut())};
    static EVENTS:RefCell<VecDeque<(u32,usize,isize)>>=const{RefCell::new(VecDeque::new())};
    static LIVE:RefCell<History>=RefCell::new(History::default());
    static DEMO:Cell<bool>=const{Cell::new(false)};
}

fn enqueue(event: u32, wp: usize, lp: isize) {
    EVENTS.with_borrow_mut(|q| {
        if event != TICK || q.back().is_none_or(|v| v.0 != TICK) {
            q.push_back((event, wp, lp));
        }
    });
}

// A modal menu/resize loop still dispatches WM_TIMER. Observe here and coalesce
// notifications; the outer loop owns rendering and never replays missed ticks.
fn observe(sink: HWND, message: u32) {
    if DEMO.get() || LIVE.with_borrow_mut(|history| sensors::sample(history, sink, message)) {
        enqueue(TICK, 0, 0);
    }
}

unsafe extern "system" fn resident(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER if wp == 1 => observe(hwnd, msg),
        sensors::CPU_READY if !DEMO.get() => observe(hwnd, msg),
        WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC as usize => {
            observe(hwnd, msg);
            return 1;
        }
        WM_CLOSE | WM_ENDSESSION if msg == WM_CLOSE || wp != 0 => enqueue(QUIT, 0, 0),
        _ if msg != 0 && msg == SHELL_RESTART.get() => enqueue(RESTORE, 0, 0),
        SHOW | CLOSE | THEME | QUIT | HIDE => enqueue(msg, wp, lp),
        tray::NOTIFY if tray::is_action(lp) => enqueue(msg, wp, lp),
        // SAFETY: forward untouched window-procedure arguments.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    0
}

pub fn run() {
    let args: Vec<_> = std::env::args_os().collect();
    let flag = |s: &str| args.iter().any(|v| v == s);
    let demo = flag("--demo");
    // SAFETY: this GUI thread owns all class registrations and windows until exit.
    // Handles left on startup failure are reclaimed immediately by process exit.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        DEMO.set(demo);
        let (class, lock) = if demo {
            (DEMO_HOST, w!("Local\\NekoStatusRust.Demo.v1"))
        } else {
            (HOST, w!("Local\\NekoStatusRust.Resident.v1"))
        };
        let mutex = CreateMutexW(null(), 0, lock);
        if mutex.is_null() {
            return error();
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            let mut other = FindWindowW(class, null());
            for _ in 0..10 {
                if !other.is_null() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
                other = FindWindowW(class, null());
            }
            if other.is_null() || PostMessageW(other, SHOW, 0, 0) == 0 {
                error();
            }
            return;
        }
        let instance = GetModuleHandleW(null());
        let icon = tray::icon();
        SHELL_RESTART.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        for (class, proc) in [
            (
                class,
                resident as unsafe extern "system" fn(_, _, _, _) -> _,
            ),
            (WINDOW, view::window_proc),
        ] {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hIcon: icon,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return error();
            }
        }
        // Hidden top-level windows receive Explorer broadcasts; message-only windows don't.
        let sink = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if sink.is_null() || SetTimer(sink, 1, INTERVAL as u32, None) == 0 {
            return error();
        }
        SINK.set(sink);
        let tray = tray::Tray::new(
            sink,
            icon,
            flag("--no-tray") || SHELL_RESTART.get() == 0,
            None,
        );
        if !demo {
            LIVE.with_borrow_mut(|history| sensors::sample(history, sink, WM_TIMER));
        }
        let history = LIVE.with_borrow(Clone::clone);
        let state = view::Snapshot::new(
            history,
            demo,
            flag("--dark"),
            flag("--stale"),
            flag("--failed"),
        );
        let size = if flag("--compact") {
            (344, 401)
        } else if flag("--wide") {
            (900, 560)
        } else {
            (520, 716)
        };
        let mut host = Host {
            instance,
            window: null_mut(),
            tray,
            state,
            size,
        };
        if host.open() {
            host.dispatch();
        } else {
            error();
        }
        host.release();
        drop(host);
        KillTimer(sink, 1);
        DestroyWindow(sink);
        UnregisterClassW(class, instance);
        UnregisterClassW(WINDOW, instance);
        if !icon.is_null() {
            DestroyIcon(icon);
        }
        CloseHandle(mutex);
    }
}

fn error() {
    // SAFETY: literals remain valid for the entire blocking call.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("无法打开 Neko。请检查已有实例，稍后重新启动。"),
            w!("Neko Status"),
            MB_ICONERROR,
        );
    }
}
