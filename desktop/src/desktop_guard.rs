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
