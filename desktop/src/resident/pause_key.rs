use super::*;
use std::sync::{Mutex, MutexGuard};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F9,
};

pub(super) const REQUEST: u32 = WM_APP + 8;
const MODIFIERS: u32 = MOD_CONTROL | MOD_SHIFT;
const KEY: u32 = VK_F9 as u32;
const FIRST_ID: i32 = 0x4e60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Unavailable,
    Off,
    Enabling,
    On,
    Disabling,
    Conflict,
    EnableFailed,
    ReleaseFailed,
}

use Status::*;

struct Control {
    sink: usize,
    status: Status,
    requested: Option<(Instant, u64, desktop_guard::Foreground)>,
    id: Option<i32>,
}

static CONTROL: Mutex<Control> = Mutex::new(Control {
    sink: 0,
    status: Unavailable,
    requested: None,
    id: None,
});

fn control() -> MutexGuard<'static, Control> {
    CONTROL.lock().unwrap_or_else(|err| err.into_inner())
}

pub(crate) fn status() -> Status {
    control().status
}

pub(crate) fn request(enable: bool, window: desktop_guard::Foreground) {
    let mut state = control();
    if state.sink == 0 {
        return;
    }
    state.status = match (enable, state.status) {
        (true, Off | Conflict | EnableFailed) if state.id.is_none() => Enabling,
        (false, On | ReleaseFailed) => Disabling,
        _ => return,
    };
    state.requested = Some((Instant::now(), desktop_guard::generation(), window));
    // SAFETY: only wake the resident. The message cannot request an action.
    if unsafe { PostMessageW(state.sink as HWND, REQUEST, 0, 0) } == 0 {
        state.requested = None;
        state.status = if enable { EnableFailed } else { ReleaseFailed };
    }
}

pub(super) fn pressed(sink: HWND, id: usize, chord: isize) -> bool {
    let state = control();
    state.sink == sink as usize
        && state.status == On
        && state.id.is_some_and(|expected| expected as usize == id)
        && chord == ((KEY << 16) | MODIFIERS) as isize
}

pub(super) struct Binding {
    sink: HWND,
    next: i32,
    registered: Option<i32>,
}

impl Binding {
    pub(super) fn new(sink: HWND, available: bool) -> Self {
        let mut state = control();
        state.sink = sink as usize;
        state.status = if available { Off } else { Unavailable };
        Self {
            sink,
            next: FIRST_ID,
            registered: None,
        }
    }

    fn enable(&mut self) -> Status {
        if self.registered.is_some() || self.next > 0xbfff {
            return EnableFailed;
        }
        let id = self.next;
        // SAFETY: the resident owns this hidden window and its message loop.
        if unsafe { RegisterHotKey(self.sink, id, MODIFIERS | MOD_NOREPEAT, KEY) } == 0 {
            // SAFETY: read the error on the thread that attempted registration.
            return if unsafe { GetLastError() } == ERROR_HOTKEY_ALREADY_REGISTERED {
                Conflict
            } else {
                EnableFailed
            };
        }
        self.next += 1;
        self.registered = Some(id);
        On
    }

    fn release(&mut self) -> bool {
        let Some(id) = self.registered else {
            return true;
        };
        // SAFETY: release only the exact binding owned by this resident thread.
        if unsafe { UnregisterHotKey(self.sink, id) } == 0 {
            return false;
        }
        self.registered = None;
        true
    }

    pub(super) fn sync(&mut self, available: bool, tx: &Sender<Event>) {
        let (status, request) = {
            let mut state = control();
            (state.status, state.requested.take())
        };
        let next = if !available {
            if self.release() {
                Unavailable
            } else {
                ReleaseFailed
            }
        } else if status == Unavailable {
            Off
        } else if status == Disabling && request.is_some() {
            if self.release() { Off } else { ReleaseFailed }
        } else if status == Enabling && request.is_some() {
            if request.is_some_and(|(at, epoch, window)| {
                at.elapsed() < Duration::from_secs(4)
                    && epoch == desktop_guard::generation()
                    && window.valid()
            }) && !desktop_guard::closing()
            {
                self.enable()
            } else {
                EnableFailed
            }
        } else {
            return;
        };
        let mut state = control();
        state.status = next;
        state.id = self.registered;
        if status != next {
            let _ = tx.try_send(Event::PauseKeyChanged);
        }
    }

    pub(super) fn close(&mut self) {
        {
            let mut state = control();
            state.sink = 0;
            state.status = Unavailable;
            state.requested = None;
            state.id = None;
        }
        self.release();
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.close();
    }
}
