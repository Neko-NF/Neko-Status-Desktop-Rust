use super::{Focus, Inspect, Layout, ScreenBlock};
use crate::desktop_guard;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, ERROR_MORE_DATA, HWND, POINT, RECT, SetLastError},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::*,
    },
    System::StationsAndDesktops::EnumDesktopWindows,
    UI::WindowsAndMessaging::*,
};

const MAX_VISITED: usize = 2048;
const MAX_VISIBLE: usize = 256;

struct Scan {
    epoch: u64,
    visited: usize,
    handles: Vec<HWND>,
    incomplete: bool,
}

unsafe extern "system" fn visit(hwnd: HWND, context: isize) -> i32 {
    // SAFETY: EnumDesktopWindows calls synchronously. The exclusive borrow of
    // this stack value lives until it returns. No allocation or user closure
    // crosses the ABI boundary.
    let scan = unsafe { &mut *(context as *mut Scan) };
    if desktop_guard::generation() != scan.epoch {
        scan.incomplete = true;
        unsafe { SetLastError(ERROR_CANCELLED) };
        return 0;
    }
    if scan.visited == MAX_VISITED || scan.handles.len() == MAX_VISIBLE {
        scan.incomplete = true;
        unsafe { SetLastError(ERROR_MORE_DATA) };
        return 0;
    }
    scan.visited += 1;
    // SAFETY: borrowed top-level HWNDs. Include owned popups and tool windows.
    if unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && hwnd != GetDesktopWindow() } {
        scan.handles.push(hwnd);
    }
    1
}

fn primary(focus: Focus) -> Result<Layout, ScreenBlock> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: bounded local outputs, borrowed monitors. The device name is
    // checked for a terminator before use. Match the physical display mode
    // against the exact GDI copy dimensions before using DWM pixel bounds.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONULL);
        if monitor.is_null()
            || GetMonitorInfoW(monitor, (&raw mut info).cast()) == 0
            || info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY == 0
            || info.szDevice[0] == 0
            || !info.szDevice.contains(&0)
            || EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) == 0
        {
            return Err(ScreenBlock::Unknown);
        }
        let rect = info.monitorInfo.rcMonitor;
        if rect.left != 0
            || rect.top != 0
            || rect.right <= 0
            || rect.bottom <= 0
            || rect.right as u32 != mode.dmPelsWidth
            || rect.bottom as u32 != mode.dmPelsHeight
            || rect.right != GetSystemMetrics(SM_CXSCREEN)
            || rect.bottom != GetSystemMetrics(SM_CYSCREEN)
        {
            return Err(ScreenBlock::Unknown);
        }
        let active = MonitorFromWindow(focus.hwnd as HWND, MONITOR_DEFAULTTONULL);
        if active.is_null() {
            return Err(ScreenBlock::Unknown);
        }
        if active != monitor {
            return Err(ScreenBlock::Secondary);
        }
        Ok(Layout {
            monitor: monitor as isize,
            device: info.szDevice,
            size: [rect.right, rect.bottom],
            windows: Vec::new(),
        })
    }
}

fn inspect(hwnd: HWND, layout: &mut Layout) -> Result<(), ScreenBlock> {
    let mut pid = 0;
    let mut cloaked = 0u32;
    let mut rect = RECT::default();
    // SAFETY: query-only calls on borrowed HWNDs. No window text or messages
    // are requested. Each local DWM output has the attribute's exact size.
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || tid == 0 || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return Err(ScreenBlock::Changed);
        }
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) != 0
        {
            return Err(ScreenBlock::Unknown);
        }
        if cloaked != 0 {
            return Ok(());
        }
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        ) != 0
            || rect.left > rect.right
            || rect.top > rect.bottom
        {
            return Err(ScreenBlock::Unknown);
        }
        if rect.left == rect.right || rect.top == rect.bottom {
            // Some system windows own no pixels. An empty DWM result alone
            // is insufficient to classify a window as empty.
            if GetWindowRect(hwnd, &mut rect) != 0
                && (rect.left == rect.right || rect.top == rect.bottom)
            {
                return Ok(());
            }
            return Err(ScreenBlock::Unknown);
        }
        layout.windows.push((
            Focus {
                hwnd: hwnd as isize,
                pid,
                tid,
            },
            [rect.left, rect.top, rect.right, rect.bottom],
        ));
    }
    Ok(())
}

impl Inspect for super::super::windows::Desktop {
    fn layout(&self, focus: Focus, current: &dyn Fn() -> bool) -> Result<Layout, ScreenBlock> {
        if !current() {
            return Err(ScreenBlock::Changed);
        }
        let mut scan = Scan {
            epoch: desktop_guard::generation(),
            handles: Vec::with_capacity(MAX_VISIBLE),
            visited: 0,
            incomplete: false,
        };
        let mut layout = primary(focus)?;
        // SAFETY: null selects the calling thread's desktop. The scan remains
        // live until enumeration ends. A partial list is never usable.
        if !current()
            || unsafe { EnumDesktopWindows(null_mut(), Some(visit), (&raw mut scan) as isize) } == 0
            || scan.incomplete
        {
            return Err(ScreenBlock::Unknown);
        }
        for hwnd in scan.handles {
            if !current() {
                return Err(ScreenBlock::Changed);
            }
            inspect(hwnd, &mut layout)?;
        }
        Ok(layout)
    }
}
