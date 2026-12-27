//! Session changes invalidate outstanding forms even if GPUI was suspended.
//! The shell thread interrupts a request directly, without waiting for a redraw.
mod visibility;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

static GENERATION: AtomicU64 = AtomicU64::new(0);
struct Gate {
    current: Weak<AtomicBool>,
    account: Weak<AtomicBool>,
    probe: Weak<AtomicBool>,
    alerts: Weak<AtomicBool>,
    closing: bool,
}

static REQUEST: Mutex<Gate> = Mutex::new(Gate {
    current: Weak::new(),
    account: Weak::new(),
    probe: Weak::new(),
    alerts: Weak::new(),
    closing: false,
});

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

#[cfg(any(windows, test))]
pub fn interrupt() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let slot = REQUEST.lock().unwrap_or_else(|p| p.into_inner());
    for request in [&slot.current, &slot.account, &slot.probe, &slot.alerts] {
        if let Some(stop) = request.upgrade() {
            stop.store(true, Ordering::Release);
        }
    }
}

// Login and anonymous readiness requests must never take ownership of
// each other's cancellation signal or that of an active report.
fn watch_separate(
    stop: &Arc<AtomicBool>,
    epoch: u64,
    select: fn(&mut Gate) -> &mut Weak<AtomicBool>,
) -> bool {
    let Ok(mut gate) = REQUEST.lock() else {
        return false;
    };
    if gate.closing || generation() != epoch {
        return false;
    }
    let slot = select(&mut gate);
    if slot.upgrade().is_some_and(|s| !s.load(Ordering::Acquire)) {
        return false;
    }
    *slot = Arc::downgrade(stop);
    true
}

pub fn watch_account(stop: &Arc<AtomicBool>, epoch: u64) -> bool {
    watch_separate(stop, epoch, |g| &mut g.account)
}

pub fn watch_alerts(stop: &Arc<AtomicBool>, epoch: u64) -> bool {
    watch_separate(stop, epoch, |g| &mut g.alerts)
}

pub fn watch_probe(stop: &Arc<AtomicBool>, epoch: u64) -> bool {
    watch_separate(stop, epoch, |g| &mut g.probe)
}

pub fn watch(stop: &Arc<AtomicBool>, epoch: u64) -> bool {
    let Ok(mut slot) = REQUEST.lock() else {
        return false;
    };
    if slot.closing || generation() != epoch {
        return false;
    }
    slot.current = Arc::downgrade(stop);
    true
}

/// Terminal transition, serialized with watch. Reserve only the exit request
/// for interruption by lock/suspend. The caller must match the stopped token
/// to a live grant before sending a lifecycle event.
#[cfg(any(windows, test))]
pub fn close_for_tray_exit(exit: &Arc<AtomicBool>) -> Option<Arc<AtomicBool>> {
    let mut slot = REQUEST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if slot.closing {
        return None;
    }
    slot.closing = true;
    for request in [&slot.account, &slot.probe, &slot.alerts] {
        if let Some(stop) = request.upgrade() {
            stop.store(true, Ordering::Release);
        }
    }
    let previous = slot.current.upgrade();
    slot.current = Arc::downgrade(exit);
    previous.filter(|token| !token.swap(true, Ordering::AcqRel) && !REQUEST.is_poisoned())
}

#[cfg(any(windows, test))]
pub fn closing() -> bool {
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).closing
}

/// Registration is separate from being on the unlocked input desktop. Views
/// can explain temporary unavailability without probing the desktop on paint.
pub fn monitor_ready() -> bool {
    #[cfg(windows)]
    {
        REGISTERED.load(Ordering::Acquire)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

// At sign-in Remote Desktop Services may not yet accept notification
// registrations. Retry on the existing sampling clock, never per message.
#[cfg(any(windows, test))]
pub enum Monitor {
    Disabled,
    Pending { due: std::time::Instant, delay: u64 },
    Active,
}

#[cfg(any(windows, test))]
impl Monitor {
    pub fn new(demo: bool, now: std::time::Instant) -> Self {
        if demo {
            Self::Disabled
        } else {
            Self::Pending { due: now, delay: 5 }
        }
    }

    pub fn register(&mut self, now: std::time::Instant, register: impl FnOnce() -> bool) -> bool {
        let Self::Pending { due, delay } = self else {
            return false;
        };
        if now < *due {
            return false;
        }
        if register() {
            *self = Self::Active;
            true
        } else {
            *due = now + std::time::Duration::from_secs(*delay);
            *delay = (*delay * 2).min(60);
            false
        }
    }
}

#[cfg(not(windows))]
pub fn available() -> bool {
    monitor_ready()
}

#[cfg(windows)]
pub fn available() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    if !monitor_ready() {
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

#[derive(Clone, Copy, Default)]
pub(crate) struct PaintedArea {
    edges: [f32; 4],
    scale: f32,
    viewport: [f32; 2],
}

impl PaintedArea {
    pub(crate) fn read(bounds: gpui_kit::Bounds<gpui_kit::Pixels>, w: &gpui_kit::Window) -> Self {
        let size = w.viewport_size();
        Self {
            edges: [
                bounds.left().into(),
                bounds.top().into(),
                bounds.right().into(),
                bounds.bottom().into(),
            ],
            scale: w.scale_factor(),
            viewport: [size.width.into(), size.height.into()],
        }
    }

    pub(crate) fn fits(self, window: Foreground) -> bool {
        visibility::fits(window.handle(), self.edges, self.scale, self.viewport)
    }
}

pub(crate) fn screen_on() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        crate::power_status::read().screen == Some("on")
    }
    #[cfg(not(all(windows, not(test))))]
    {
        false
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

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            #[cfg(windows)]
            hwnd: 0,
            #[cfg(windows)]
            synthetic: true,
        }
    }

    pub(crate) fn handle(self) -> isize {
        #[cfg(windows)]
        {
            self.hwnd
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    pub fn valid(self) -> bool {
        #[cfg(all(test, windows))]
        if self.synthetic {
            return true;
        }
        #[cfg(windows)]
        {
            available() && self.local_foreground()
        }
        #[cfg(not(windows))]
        false
    }

    // A local login setting can be turned off even when WTS registration
    // failed. Session, identity and sharing checks always use valid().
    #[cfg(windows)]
    pub(crate) fn local_foreground(self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let hwnd = self.hwnd as windows_sys::Win32::Foundation::HWND;
        let mut pid = 0;
        // SAFETY: query only. No messages or pointers are sent to the
        // window and a stale, hidden or foreign HWND cannot pass.
        unsafe {
            !closing()
                && !hwnd.is_null()
                && GetForegroundWindow() == hwnd
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Monitor;
    use std::time::{Duration, Instant};

    #[test]
    fn late_session_monitor_recovers_once_without_repeated_registration() {
        let now = Instant::now();
        let mut demo = Monitor::new(true, now);
        assert!(!demo.register(now, || panic!("never register in demo")));
        let mut monitor = Monitor::new(false, now);
        for (second, next) in [(0, 5), (5, 15), (15, 35), (35, 75), (75, 135), (135, 195)] {
            assert!(!monitor.register(now + Duration::from_secs(second), || false));
            assert!(!monitor.register(now + Duration::from_secs(next - 1), || panic!("too soon")));
        }
        assert!(monitor.register(now + Duration::from_secs(195), || true));
        assert!(!monitor.register(now + Duration::from_secs(500), || panic!(
            "already registered"
        )));
        assert!(matches!(monitor, Monitor::Active));
    }
}
