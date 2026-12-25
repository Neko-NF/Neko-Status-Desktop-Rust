//! Session changes invalidate outstanding forms even if GPUI was suspended.
//! The shell thread interrupts a request directly, without waiting for a redraw.
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

static GENERATION: AtomicU64 = AtomicU64::new(0);
static REQUEST: Mutex<Weak<AtomicBool>> = Mutex::new(Weak::new());

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

#[cfg(windows)]
static REGISTERED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub fn registered(available: bool) {
    REGISTERED.store(available, Ordering::Release);
    interrupt();
}

#[cfg(windows)]
pub fn interrupt() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Ok(current) = REQUEST.lock()
        && let Some(stop) = current.upgrade()
    {
        stop.store(true, Ordering::Release);
    }
}

pub fn watch(stop: &Arc<AtomicBool>, epoch: u64) -> bool {
    let Ok(mut slot) = REQUEST.lock() else {
        return false;
    };
    if generation() != epoch {
        return false;
    }
    *slot = Arc::downgrade(stop);
    true
}

#[cfg(not(windows))]
pub fn available() -> bool {
    false
}

#[cfg(windows)]
pub fn available() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    if !REGISTERED.load(Ordering::Acquire) {
        return false;
    }
    let mut name = [0u16; 64];
    let mut used = 0;
    // SAFETY: this non-inheritable desktop handle is never attached to a thread
    // and is closed once. The UTF-16 buffer and length live across the call.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return false;
        }
        let ok = GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            std::mem::size_of_val(&name) as u32,
            &mut used,
        );
        CloseDesktop(desktop);
        ok != 0
            && used == 16
            && name[7] == 0
            && String::from_utf16_lossy(&name[..7]).eq_ignore_ascii_case("default")
    }
}

/// The GUI's cached activation can lag behind a blocked WinCred call. The
/// worker borrows no window, checks foreground and ownership at dispatch, and
/// can only use this token while the original operation is still alive.
#[derive(Clone, Copy)]
pub struct Foreground {
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(all(test, windows))]
    synthetic: bool,
}

impl Foreground {
    pub fn read(window: &gpui_kit::Window) -> Self {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let hwnd = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
                _ => 0,
            };
            Self {
                hwnd,
                #[cfg(test)]
                synthetic: false,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            Self {}
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn fixture() -> Self {
        Self {
            hwnd: 0,
            synthetic: true,
        }
    }

    pub fn valid(self) -> bool {
        #[cfg(all(test, windows))]
        if self.synthetic {
            return true;
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let hwnd = self.hwnd as windows_sys::Win32::Foundation::HWND;
            let mut pid = 0;
            // SAFETY: query only. No messages or pointers are sent to the
            // window and a stale, hidden or foreign HWND cannot pass.
            unsafe {
                !hwnd.is_null()
                    && available()
                    && GetForegroundWindow() == hwnd
                    && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                    && pid == std::process::id()
                    && IsWindowVisible(hwnd) != 0
                    && IsIconic(hwnd) == 0
            }
        }
        #[cfg(not(windows))]
        false
    }
}
