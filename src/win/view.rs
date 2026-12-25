//! A replaceable native window. Only a read-only copy of local measurements
//! survives between paint callbacks. Button text remains available to UIA.
mod canvas;
mod dashboard;
use super::*;
use canvas::{Canvas, Colors, mix};
pub use dashboard::Snapshot;
use std::cell::{Cell, RefCell};
use windows_sys::Win32::{
    Graphics::Dwm::*,
    UI::{
        Controls::*,
        Shell::{DefSubclassProc, SetWindowSubclass},
    },
};
type Box2 = (i32, i32, i32, i32);
const INFO: u32 = 100;
const BUTTONS: [u32; 3] = [THEME, QUIT, HIDE];
const STYLE: u32 = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
thread_local! {
    static CURRENT:RefCell<Option<Snapshot>>=const{RefCell::new(None)};
    static HOVER:Cell<HWND>=const{Cell::new(null_mut())};
}
pub fn clear() {
    CURRENT.replace(None);
    HOVER.set(null_mut());
}
fn snapshot() -> Option<Snapshot> {
    CURRENT.with_borrow(Clone::clone)
}
fn caption(s: &Snapshot, id: u32) -> &'static str {
    match id {
        THEME if Colors::get(s.dark).hc => "系统高对比",
        THEME if s.dark => "切换浅色",
        THEME => "切换深色",
        HIDE if s.tray => "收起到托盘",
        HIDE => "最小化",
        _ => "退出",
    }
}
fn dpi(hwnd: HWND) -> u32 {
    // SAFETY: window belongs to this thread.
    unsafe { GetDpiForWindow(hwnd).max(96) }
}
pub fn size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    // SAFETY: local output pointer.
    unsafe {
        GetClientRect(hwnd, &mut r);
    }
    let logical = |n: i32| (n * 96 + dpi(hwnd) as i32 / 2) / dpi(hwnd) as i32;
    (logical(r.right), logical(r.bottom))
}
fn frame(w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let mut r = RECT {
        right: w * dpi as i32 / 96,
        bottom: h * dpi as i32 / 96,
        ..Default::default()
    };
    // SAFETY: local rectangle and matching window styles.
    unsafe {
        AdjustWindowRectExForDpi(&mut r, STYLE, 0, 0, dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

pub fn create(instance: HINSTANCE, (w, h): (i32, i32), s: &Snapshot) -> HWND {
    CURRENT.replace(Some(s.clone()));
    // SAFETY: the GUI thread owns all created handles, children die with their parent.
    unsafe {
        let mut area = RECT::default();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) == 0 {
            area.right = GetSystemMetrics(SM_CXSCREEN);
            area.bottom = GetSystemMetrics(SM_CYSCREEN);
        }
        let (width, height) = frame(w, h, GetDpiForSystem());
        let width = width.min(area.right - area.left);
        let height = height.min(area.bottom - area.top);
        let hwnd = CreateWindowExW(
            0,
            WINDOW,
            if s.demo {
                w!("Neko Status · 演示")
            } else {
                w!("Neko Status")
            },
            STYLE,
            (area.left + area.right - width) / 2,
            (area.top + area.bottom - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return hwnd;
        }
        for id in [INFO, THEME, QUIT, HIDE] {
            let (class, style) = if id == INFO {
                (w!("STATIC"), 0x000d /* SS_OWNERDRAW */)
            } else {
                (w!("BUTTON"), WS_TABSTOP | BS_OWNERDRAW as u32)
            };
            let child = CreateWindowExW(
                0,
                class,
                null(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                1,
                1,
                hwnd,
                id as HMENU,
                instance,
                null(),
            );
            if child.is_null() {
                DestroyWindow(hwnd);
                return null_mut();
            }
            if id != INFO {
                SetWindowSubclass(child, Some(hover), 1, 0);
            }
        }
        arrange(hwnd);
        hwnd
    }
}
fn arrange(hwnd: HWND) {
    let (w, h) = size(hwnd);
    let d = dpi(hwnd) as i32;
    let scale = |n: i32| (n * d + 48) / 96;
    let tight = w < 420 || h < 535;
    let margin = if tight { 14 } else { 24 };
    let row = if tight { 54 } else { 70 };
    let height = if tight { 38 } else { 42 };
    let primary = if tight { 112 } else { 136 };
    // SAFETY: GetDlgItem may return null during creation; no external HWNDs.
    unsafe {
        let place = |id, x, y, width, height| {
            let child = GetDlgItem(hwnd, id as _);
            if !child.is_null() {
                MoveWindow(child, scale(x), scale(y), scale(width), scale(height), 1);
                // MoveWindow may preserve the old client pixels and repaint only
                // newly exposed strips. The entire owner-drawn chart reflows.
                if id == INFO {
                    InvalidateRect(child, null(), 0);
                }
            }
        };
        place(INFO, 0, 0, w, h - row);
        place(THEME, margin, h - row, 94, height);
        place(QUIT, w - margin - primary - 72, h - row, 64, height);
        place(HIDE, w - margin - primary, h - row, primary, height);
        InvalidateRect(hwnd, null(), 0);
    }
}

pub fn refresh(hwnd: HWND, s: &Snapshot) {
    let prev = CURRENT.replace(Some(s.clone()));
    let repaint = prev.is_none_or(|v| s.tray != v.tray || s.dark != v.dark);
    // SAFETY: SetWindowTextW copies labels during the call; no state borrow spans callbacks.
    unsafe {
        SetDlgItemTextW(hwnd, INFO as _, wide(&s.summary()).as_ptr());
        InvalidateRect(GetDlgItem(hwnd, INFO as _), null(), 0);
        if repaint
            || (IsWindowEnabled(GetDlgItem(hwnd, THEME as _)) != 0) == Colors::get(s.dark).hc
            || GetWindowTextLengthW(GetDlgItem(hwnd, HIDE as _)) == 0
        {
            let forced = Colors::get(s.dark).hc;
            let theme = GetDlgItem(hwnd, THEME as _);
            if forced && GetFocus() == theme {
                SetFocus(GetDlgItem(hwnd, HIDE as _));
            }
            EnableWindow(theme, i32::from(!forced));
            let dark = i32::from(s.dark && !forced);
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as _,
                (&raw const dark).cast(),
                4,
            );
            for id in BUTTONS {
                SetDlgItemTextW(hwnd, id as _, wide(caption(s, id)).as_ptr());
                InvalidateRect(GetDlgItem(hwnd, id as _), null(), 0);
            }
            InvalidateRect(hwnd, null(), 0);
        }
    }
}
pub fn key(hwnd: HWND, msg: &MSG) -> Option<u32> {
    // SAFETY: inspect only the current thread's focused button.
    unsafe {
        let focus = GetFocus();
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        let event = match msg.wParam as u16 {
            VK_ESCAPE => HIDE,
            VK_W if ctrl => HIDE,
            VK_Q if ctrl => QUIT,
            VK_TAB => {
                let next =
                    GetNextDlgTabItem(hwnd, focus, i32::from(GetKeyState(VK_SHIFT as i32) < 0));
                if !next.is_null() {
                    SetFocus(next);
                }
                return Some(WM_NULL);
            }
            VK_RETURN if BUTTONS.contains(&(GetDlgCtrlID(focus) as u32)) => {
                GetDlgCtrlID(focus) as u32
            }
            _ => return None,
        };
        Some(if msg.lParam & (1 << 30) != 0 {
            WM_NULL
        } else {
            event
        })
    }
}

unsafe extern "system" fn hover(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    // SAFETY: installed only on live native buttons; no retained callback data.
    unsafe {
        if msg == WM_MOUSEMOVE && HOVER.get() != hwnd {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                ..Default::default()
            };
            if TrackMouseEvent(&mut track) != 0 {
                HOVER.set(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
        } else if msg == WM_MOUSELEAVE && HOVER.get() == hwnd {
            HOVER.set(null_mut());
            InvalidateRect(hwnd, null(), 0);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

fn paint(s: &Snapshot, item: &DRAWITEMSTRUCT) {
    let p = Colors::get(s.dark);
    Canvas::paint(item, dpi(item.hwndItem), |c| {
        let id = item.CtlID;
        if id == INFO {
            s.draw(c, &p);
            return;
        }
        let (w, h) = (c.w, c.h);
        let (bg, fg) = if id == HIDE {
            (p.action, p.on_action)
        } else {
            (p.card, p.text)
        };
        let amount = if p.hc {
            0
        } else if item.itemState & ODS_SELECTED != 0 {
            15
        } else if HOVER.get() == item.hwndItem {
            10
        } else {
            0
        };
        c.panel((-2, -2, w + 4, h + 4), 0, p.bg, p.bg);
        c.panel(
            (0, 0, w, h),
            9,
            mix(bg, fg, amount),
            if id == HIDE { bg } else { p.muted },
        );
        c.text((0, 0, w, h), caption(s, id), 14, true, fg, DT_CENTER);
        if item.itemState & ODS_FOCUS != 0 {
            c.path(
                &[(5, 5), (w - 5, 5), (w - 5, h - 5), (5, h - 5), (5, 5)],
                fg,
                2,
            );
        }
    });
}

pub unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    // SAFETY: message-specific pointers are only read for the matching USER32 message
    // during the dispatch. GDI paint objects never outlive BeginPaint/EndPaint.
    unsafe {
        match msg {
            WM_COMMAND | WM_CLOSE => {
                let event = if msg == WM_CLOSE {
                    CLOSE
                } else {
                    wp as u32 & 0xffff
                };
                if event == CLOSE || BUTTONS.contains(&event) {
                    let host = SINK.get();
                    if !host.is_null() {
                        PostMessageW(host, event, 0, 0);
                    }
                }
            }
            WM_SETFOCUS => {
                let theme = GetDlgItem(hwnd, THEME as _);
                SetFocus(if IsWindowEnabled(theme) != 0 {
                    theme
                } else {
                    GetDlgItem(hwnd, HIDE as _)
                });
            }
            WM_SIZE if wp != SIZE_MINIMIZED as usize => arrange(hwnd),
            WM_GETMINMAXINFO => {
                let m = &mut *(lp as *mut MINMAXINFO);
                let (mut x, mut y) = frame(344, 401, dpi(hwnd));
                let mut monitor = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as _,
                    ..Default::default()
                };
                if GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &mut monitor,
                ) != 0
                {
                    let a = monitor.rcWork;
                    x = x.min(a.right - a.left);
                    y = y.min(a.bottom - a.top);
                }
                m.ptMinTrackSize = POINT { x, y };
            }
            WM_DPICHANGED => {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                arrange(hwnd);
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
                if !GetDlgItem(hwnd, THEME as _).is_null()
                    && let Some(s) = snapshot()
                {
                    refresh(hwnd, &s);
                }
                InvalidateRect(hwnd, null(), 0);
                for id in [INFO, THEME, QUIT, HIDE] {
                    let child = GetDlgItem(hwnd, id as _);
                    if !child.is_null() {
                        InvalidateRect(child, null(), 0);
                    }
                }
            }
            WM_DRAWITEM if lp != 0 => {
                if let Some(s) = snapshot() {
                    paint(&s, &*(lp as *const DRAWITEMSTRUCT));
                }
                return 1;
            }
            WM_ERASEBKGND | WM_PRINTCLIENT => {
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let dc = wp as HDC;
                let bg = Colors::get(snapshot().is_some_and(|s| s.dark)).bg;
                SetDCBrushColor(dc, bg.swap_bytes() >> 8);
                FillRect(dc, &r, GetStockObject(DC_BRUSH));
                return 1;
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let bg = Colors::get(snapshot().is_some_and(|s| s.dark)).bg;
                SetDCBrushColor(dc, bg.swap_bytes() >> 8);
                FillRect(dc, &ps.rcPaint, GetStockObject(DC_BRUSH));
                EndPaint(hwnd, &ps);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}
