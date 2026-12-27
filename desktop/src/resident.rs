//! The shell, popup menu and sampling clock belong to a single Win32 thread.
//! Only owned snapshots and commands cross into the GPUI event loop.
use crate::{
    desktop_guard::{self, Monitor},
    monitor::{History, INTERVAL},
    sensors,
};
use async_channel::{Receiver, Sender, WeakSender};
use std::{
    cell::{Cell, OnceCell, RefCell},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*, Threading::CreateMutexW},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

pub mod notifications;
pub(crate) mod pause_key;
#[path = "../../src/win/tray.rs"]
mod tray;

const SHOW: u32 = WM_APP + 1;
const QUIT: u32 = WM_APP + 4;
const CLOCK: usize = 1;
const PAUSE: u32 = WM_APP + 5;
const REFRESH: u32 = WM_APP + 6;
const TRAY_CHANGED: u32 = WM_APP + 7;

const UPDATING: u8 = 1;
const UNCERTAIN: u8 = 2;
const REMOVAL: u8 = 4;
const PAIRING: u8 = 8;
static STARTUP: AtomicU8 = AtomicU8::new(0);

#[cfg(not(test))]
pub(crate) fn startup_menu(updating: bool, uncertain: bool, removal: bool, pairing: bool) {
    let next = (u8::from(updating) * UPDATING)
        | (u8::from(uncertain) * UNCERTAIN)
        | (u8::from(removal) * REMOVAL)
        | (u8::from(pairing) * PAIRING);
    if STARTUP.swap(next, Ordering::AcqRel) != next {
        tray_changed();
    }
}

fn sharing_menu() -> tray::Report {
    let flags = STARTUP.load(Ordering::Acquire);
    tray::Report {
        scope: crate::sharing::tray_scope(),
        updating: flags & UPDATING != 0,
        uncertain: flags & UNCERTAIN != 0,
        removal: flags & REMOVAL != 0,
        pairing: flags & PAIRING != 0,
    }
}

#[cfg(not(test))]
pub fn refresh() {
    notify(REFRESH);
}

/// Opening the menu can blur a one-off preview and cancel its transfer.
/// Never dismiss that same menu or edit it inside TrackPopupMenu.
#[cfg(not(test))]
pub fn tray_changed() {
    notify(TRAY_CHANGED);
}

#[cfg(not(test))]
fn notify(message: u32) {
    // SAFETY: only a notification, with no borrowed memory or privileges.
    unsafe {
        let sink = FindWindowW(w!("NekoDesktop.Resident.v1"), null());
        if !sink.is_null() {
            PostMessageW(sink, message, 0, 0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub enum Event {
    Open,
    Notice(notifications::Click),
    Exit,
    TrayExit(Option<crate::sharing::ExitWait>),
    Paused,
    PauseKeyChanged,
    Sample(History),
    Tray(bool),
}

#[derive(Debug)]
pub enum StartError {
    AlreadyRunning,
    Unavailable,
}

pub struct Guard {
    sink: usize,
    events: WeakSender<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(events) = self.events.upgrade() {
            events.close();
        }
        if let Some(worker) = self.worker.take() {
            // The receiver may have closed first. Wake the pump in either case.
            // SAFETY: WM_NULL carries no pointer or command, even after HWND reuse.
            if !worker.is_finished() {
                unsafe { PostMessageW(self.sink as HWND, WM_NULL, 0, 0) };
            }
            // Explorer can hang during Shell_NotifyIcon. Never leave the
            // GUI's synchronous quit callback waiting indefinitely on the shell.
            let deadline = Instant::now() + Duration::from_millis(500);
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

pub fn start(demo: bool, no_tray: bool) -> Result<(Guard, Receiver<Event>), StartError> {
    let (tx, rx) = async_channel::bounded(8);
    let events = tx.downgrade();
    let (ready, result) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("neko-resident".into())
        .spawn(move || {
            DEMO.set(demo);
            CHANNEL.with(|slot| {
                let _ = slot.set(tx.clone());
            });
            let mut owner = match Owner::create(demo, no_tray) {
                Ok(owner) => owner,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            let mut tray = tray::Tray::new(
                owner.sink,
                owner.icon,
                no_tray,
                (!demo).then_some((PAUSE, sharing_menu)),
            );
            sample(&tx, owner.sink, WM_TIMER);
            report_tray(owner.sink, &tx, tray.active);
            if ready.send(Ok(owner.sink as usize)).is_ok() {
                dispatch(&mut owner, &mut tray, &tx);
            }
            // Drop the shell registration and menu before their owner and icon.
            drop(tray);
            drop(owner);
        })
        .map_err(|_| StartError::Unavailable)?;
    match result.recv().unwrap_or(Err(StartError::Unavailable)) {
        Ok(sink) => Ok((
            Guard {
                sink,
                events,
                worker: Some(worker),
            },
            rx,
        )),
        Err(error) => {
            let _ = worker.join();
            Err(error)
        }
    }
}

struct Owner {
    mutex: HANDLE,
    instance: HINSTANCE,
    class: *const u16,
    sink: HWND,
    icon: HICON,
    monitor: Monitor,
}

impl Owner {
    fn create(demo: bool, no_tray: bool) -> Result<Self, StartError> {
        let (class, lock) = if demo {
            (w!("NekoDesktop.Demo.v1"), w!("Local\\NekoDesktop.Demo.v1"))
        } else {
            (
                w!("NekoDesktop.Resident.v1"),
                w!("Local\\NekoDesktop.Resident.v1"),
            )
        };
        // SAFETY: static UTF-16 names. All GUI handles stay on this thread.
        unsafe {
            let mutex = CreateMutexW(null(), 0, lock);
            if mutex.is_null() {
                return Err(StartError::Unavailable);
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                if crate::startup::background() {
                    return Err(StartError::AlreadyRunning);
                }
                // Another process can be between CreateMutex and CreateWindow.
                for _ in 0..20 {
                    let other = FindWindowW(class, null());
                    if !other.is_null() && PostMessageW(other, SHOW, 0, 0) != 0 {
                        return Err(StartError::AlreadyRunning);
                    }
                    thread::sleep(Duration::from_millis(40));
                }
                return Err(StartError::Unavailable);
            }

            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(resident),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            if instance.is_null() || RegisterClassW(&wc) == 0 {
                CloseHandle(mutex);
                return Err(StartError::Unavailable);
            }
            TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            // Explorer broadcasts reach hidden top-level windows, not HWND_MESSAGE.
            let mut owner = Self {
                monitor: Monitor::new(demo, Instant::now()),
                mutex,
                instance,
                class,
                sink: CreateWindowExW(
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
                ),
                icon: if no_tray || TASKBAR.get() == 0 {
                    null_mut()
                } else {
                    tray::icon()
                },
            };
            if owner.sink.is_null() || SetTimer(owner.sink, CLOCK, INTERVAL as u32, None) == 0 {
                return Err(StartError::Unavailable);
            }
            owner.refresh_monitor();
            Ok(owner)
        }
    }

    fn refresh_monitor(&mut self) {
        let sink = self.sink;
        // SAFETY: the owner has created the sink on this thread. A successful
        // registration is matched by exactly one unregister before destruction.
        if self.monitor.register(Instant::now(), || unsafe {
            WTSRegisterSessionNotification(sink, NOTIFY_FOR_THIS_SESSION) != 0
        }) {
            desktop_guard::registered(true);
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: created here, used after the dispatch loop or during startup rollback.
        unsafe {
            if !self.sink.is_null() {
                if matches!(self.monitor, Monitor::Active) {
                    desktop_guard::registered(false);
                    WTSUnRegisterSessionNotification(self.sink);
                }
                KillTimer(self.sink, CLOCK);
                DestroyWindow(self.sink);
            }
            UnregisterClassW(self.class, self.instance);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
            CloseHandle(self.mutex);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Pending {
    open: bool,
    notice: bool,
    exit: bool,
    tick: bool,
    tray_changed: bool,
    display_changed: bool,
    restore: bool,
    menu: Option<(usize, isize)>,
}

thread_local! {
    static DEMO: Cell<bool> = const { Cell::new(false) };
    static TASKBAR: Cell<u32> = const { Cell::new(0) };
    static MENU: Cell<bool> = const { Cell::new(false) };
    static CHANNEL: OnceCell<Sender<Event>> = const { OnceCell::new() };
    static HISTORY: RefCell<History> = RefCell::new(History::default());
    static PENDING: Cell<Pending> = Cell::default();
}

fn sample(tx: &Sender<Event>, sink: HWND, message: u32) {
    if DEMO.get() || tx.is_closed() {
        return;
    }
    HISTORY.with(|history| {
        if let Ok(mut history) = history.try_borrow_mut() {
            if !sensors::sample(&mut history, sink, message) {
                return;
            }
            if let Some(sample) = history.current(sensors::now()) {
                notifications::observe(sample);
            }
            // Preserve ongoing observations while the UI is busy. Later snapshots
            // contain the entire rolling history. Reserve space for commands.
            if tx.len() < 2 {
                let _ = tx.try_send(Event::Sample(history.clone()));
            }
        }
    });
}

unsafe extern "system" fn resident(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    let mut pending = PENDING.get();
    match msg {
        pause_key::REQUEST => {}
        WM_HOTKEY
            if !DEMO.get() && !desktop_guard::closing() && pause_key::pressed(hwnd, wp, lp) =>
        {
            if crate::sharing::pause_from_hotkey() {
                pending.tray_changed = true;
                CHANNEL.with(|slot| {
                    if let Some(tx) = slot.get() {
                        let _ = tx.try_send(Event::PauseKeyChanged);
                    }
                });
            }
        }
        REFRESH => pending.tick = true,
        TRAY_CHANGED => pending.tray_changed = true,
        WM_TIMER if wp == CLOCK => pending.tick = true,
        sensors::CPU_READY => (),
        WM_WTSSESSION_CHANGE => {
            crate::desktop_guard::interrupt();
            pending.display_changed = true;
        }
        WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => crate::desktop_guard::interrupt(),
        WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC as usize => {
            crate::desktop_guard::interrupt();
            pending.display_changed = true;
            pending.tick = true;
        }
        WM_CLOSE => pending.exit = true,
        WM_ENDSESSION if wp != 0 => pending.exit = true,
        SHOW => pending.open = true,
        WM_NULL => {}
        _ if msg != 0 && msg == TASKBAR.get() => pending.restore = true,
        tray::NOTIFY if notifications::clicked(lp) => pending.notice = true,
        tray::NOTIFY if tray::is_action(lp) && !MENU.get() => pending.menu = Some((wp, lp)),
        // SAFETY: forward the unchanged message on its owning thread.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    if pending.exit {
        crate::desktop_guard::interrupt();
    }
    PENDING.set(pending);
    let closed = CHANNEL.with(|slot| {
        let Some(tx) = slot.get() else { return true };
        // The shell's modal loop dispatches timers even while TrackPopupMenu is active.
        if matches!(msg, WM_TIMER | WM_POWERBROADCAST | sensors::CPU_READY) && !pending.exit {
            sample(tx, hwnd, msg);
        }
        tx.is_closed()
    });
    if (closed
        || pending.exit
        || pending.open
        || pending.notice
        || pending.restore
        || msg == WM_WTSSESSION_CHANGE
        || (msg == WM_POWERBROADCAST && wp == PBT_APMSUSPEND as usize)
        || msg == WM_HOTKEY
        || msg == pause_key::REQUEST
        || msg == REFRESH)
        && MENU.replace(false)
    {
        // SAFETY: only cancel the active popup here. Its owner drops it after return.
        unsafe { EndMenu() };
    }
    // GetMessage can dispatch a sent broadcast and keep waiting. Make sure
    // Explorer restarts and synchronous close requests reach the outer loop.
    // SAFETY: post to the sink processing this message, with no borrowed data.
    unsafe {
        if msg != WM_NULL && InSendMessage() != 0 {
            PostMessageW(hwnd, WM_NULL, 0, 0);
        }
    }
    isize::from(msg == WM_POWERBROADCAST)
}

fn report_tray(sink: HWND, tx: &Sender<Event>, active: bool) {
    if DEMO.get() {
        // Allow a synthetic probe to distinguish legitimate fallback from
        // premature process exit. Never put live readings in a window title.
        let title = if active {
            w!("Neko.Demo.Tray")
        } else {
            w!("Neko.Demo.Fallback")
        };
        // SAFETY: our hidden window on this thread and a static UTF-16 string.
        unsafe { SetWindowTextW(sink, title) };
    }
    let _ = tx.force_send(Event::Tray(active));
}

fn dispatch(owner: &mut Owner, tray: &mut tray::Tray, tx: &Sender<Event>) {
    let sink = owner.sink;
    let mut msg = MSG::default();
    let mut open = false;
    let mut notifications = notifications::Shell::default();
    let mut clicked = None;
    let mut active = tray.active;
    let mut pause_key = pause_key::Binding::new(sink, active && !DEMO.get());
    let mut tray_retries = 6;
    let mut display_retries = 6;
    let mut closing = false;
    let mut display = if DEMO.get() {
        None
    } else {
        crate::power_status::watch()
    };
    while !tx.is_closed() {
        // SAFETY: this is the private shell thread, not GPUI's message pump.
        unsafe {
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Keep pumping WTS and power notifications during the final request.
        // No subsequent tray event may evict or duplicate the exit command.
        if closing {
            continue;
        }
        while !tx.is_closed() {
            let pending = PENDING.take();
            if pending.exit {
                let _ = tx.force_send(Event::Exit);
                return;
            }
            if pending.tick {
                owner.refresh_monitor();
            }
            if pending.display_changed {
                display_retries = 6;
            }
            if !DEMO.get()
                && (pending.display_changed
                    || (pending.tick && display.is_none() && display_retries > 0))
            {
                if !pending.display_changed {
                    display_retries -= 1;
                }
                drop(display.take());
                display = crate::power_status::watch();
            }
            if pending.restore {
                tray_retries = 6;
                tray.add();
            } else if pending.tick && !active && tray_retries > 0 {
                tray_retries -= 1;
                tray.add();
            } else if pending.tick || pending.tray_changed || pending.menu.is_some() {
                tray.check();
            }
            if active != tray.active {
                active = tray.active;
                if active {
                    tray_retries = 6;
                }
                if !active && !DEMO.get() {
                    crate::desktop_guard::interrupt();
                }
                report_tray(sink, tx, active);
            }
            pause_key.sync(active && !DEMO.get(), tx);
            open |= pending.open;
            if pending.restore {
                notifications.restart();
                clicked = None;
            } else if !active {
                notifications.disconnect();
                clicked = None;
            } else if pending.notice && clicked.is_none() && !DEMO.get() {
                clicked = notifications.click();
            }
            if let Some((wp, lp)) = pending.menu {
                MENU.set(true);
                let action = tray.event(wp, lp);
                MENU.set(false);
                match action {
                    Some(QUIT) => {
                        pause_key.close();
                        notifications::shutdown();
                        let wait = crate::sharing::begin_tray_exit();
                        let _ = tx.force_send(Event::TrayExit(wait));
                        closing = true;
                        break;
                    }
                    Some(PAUSE) => {
                        notifications::pause_from_tray();
                        let _ = tx.force_send(Event::Paused);
                        let mut pending = PENDING.get();
                        pending.tick = true;
                        PENDING.set(pending);
                    }
                    Some(SHOW) => open = true,
                    _ => {}
                }
                continue;
            }
            if !DEMO.get() {
                notifications.pump(sink, active);
            }
            if tx.len() < 6
                && let Some(click) = clicked.take().filter(|click| click.valid())
            {
                let _ = tx.try_send(Event::Notice(click));
                open = false;
            }
            if open && tx.len() < 6 {
                let _ = tx.try_send(Event::Open);
                open = false;
            }
            break;
        }
    }
    if !closing && !tx.is_closed() {
        let _ = tx.force_send(Event::Exit);
    }
}
