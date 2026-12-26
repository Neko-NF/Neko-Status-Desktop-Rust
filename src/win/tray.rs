//! One icon and one popup per host, all owned by the GUI thread.
use super::*;
use windows_sys::Win32::UI::Shell::*;

pub const NOTIFY: u32 = WM_APP + 40;
pub const ICON_ID: u32 = 1;
const OPEN: usize = 10;
const EXIT: usize = 11;
const PAUSE: usize = 12;
type ShareMenu = (u32, fn() -> Report);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Report {
    pub scope: Option<&'static str>,
    pub updating: bool,
    pub uncertain: bool,
    pub removal: bool,
    pub pairing: bool,
}

impl Report {
    fn exit_label(self) -> &'static str {
        if self.removal {
            "退出，可能保留本机配对和启动授权"
        } else if self.pairing {
            "退出，可能保留本机密钥"
        } else if self.updating || self.uncertain {
            "退出，可能保留启动授权"
        } else {
            "退出 Neko"
        }
    }
}
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;

pub fn is_action(lp: LPARAM) -> bool {
    matches!(
        lp as u32 & 0xffff,
        WM_CONTEXTMENU | WM_LBUTTONDBLCLK | NIN_SELECT | KEY_SELECT
    )
}

pub struct Tray {
    data: NOTIFYICONDATAW,
    menu: HMENU,
    pub active: bool,
    sharing: Option<ShareMenu>,
    report: Report,
}

impl Tray {
    pub fn new(host: HWND, icon: HICON, disabled: bool, sharing: Option<ShareMenu>) -> Self {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: host,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: NOTIFY,
            hIcon: icon,
            ..Default::default()
        };
        let tip = wide(if DEMO.get() {
            "Neko Status · 演示，未上报"
        } else {
            "Neko Status · 仅本机，未上报"
        });
        data.szTip[..tip.len()].copy_from_slice(&tip);
        let mut tray = Self {
            data,
            menu: null_mut(),
            active: false,
            sharing,
            report: Report::default(),
        };
        if disabled || icon.is_null() {
            return tray;
        }
        // SAFETY: AppendMenu copies each NUL-terminated label. No submenu handles.
        unsafe {
            let menu = CreatePopupMenu();
            if !menu.is_null() {
                if AppendMenuW(
                    menu,
                    MF_GRAYED,
                    0,
                    if DEMO.get() {
                        w!("演示 · 未上报")
                    } else {
                        w!("仅本机 · 未上报")
                    },
                ) != 0
                    && AppendMenuW(menu, MF_STRING, OPEN, w!("打开 Neko")) != 0
                    && AppendMenuW(menu, MF_SEPARATOR, 0, null()) != 0
                    && AppendMenuW(menu, MF_STRING, EXIT, w!("退出 Neko")) != 0
                {
                    tray.menu = menu;
                    tray.add();
                } else {
                    DestroyMenu(menu);
                }
            }
        }
        tray
    }
    fn refresh_status(&mut self) -> bool {
        match self.sharing {
            Some((_, read)) => self.set_report(read()),
            None => true,
        }
    }
    fn set_report(&mut self, report: Report) -> bool {
        if self.report == report {
            return true;
        }
        let (label, tip) = match report.scope {
            Some(_) if report.updating => (
                wide("正在更新上报范围 · 暂停发送"),
                wide("Neko · 正在更新上报范围，右键暂停"),
            ),
            None if report.removal => (
                wide("未上报 · 移除配对尚未确认"),
                wide("Neko · 未上报，移除配对尚未确认"),
            ),
            None if report.pairing => (
                wide("未上报 · 本机配对尚未确认"),
                wide("Neko · 未上报，本机配对尚未确认"),
            ),
            None if report.updating => (
                wide("已暂停 · 正在更新启动授权"),
                wide("Neko · 已暂停，正在更新启动授权"),
            ),
            None if report.uncertain => (
                wide("未上报 · 请核对启动授权"),
                wide("Neko · 未上报，请核对启动授权"),
            ),
            Some(name) => (
                wide(&format!("上报中 · {name}")),
                wide(&format!("Neko · {name}，右键暂停")),
            ),
            None => (
                wide("仅本机 · 未上报"),
                wide("Neko Status · 仅本机，未上报"),
            ),
        };
        if tip.len() > self.data.szTip.len() {
            return false;
        }
        // SAFETY: on the owning GUI thread. The API copies each terminated
        // UTF-16 label. Scope-only changes keep the single existing pause item.
        let ok = unsafe {
            ModifyMenuW(
                self.menu,
                0,
                MF_BYPOSITION | MF_GRAYED | MF_STRING,
                0,
                label.as_ptr(),
            ) != 0
                && (self.report.exit_label() == report.exit_label()
                    || ModifyMenuW(
                        self.menu,
                        EXIT as u32,
                        MF_BYCOMMAND | MF_STRING,
                        EXIT,
                        wide(report.exit_label()).as_ptr(),
                    ) != 0)
                && match (self.report.scope, report.scope) {
                    (None, Some(_)) => {
                        InsertMenuW(
                            self.menu,
                            2,
                            MF_BYPOSITION | MF_STRING,
                            PAUSE,
                            w!("立即暂停上报"),
                        ) != 0
                    }
                    (Some(_), None) => DeleteMenu(self.menu, PAUSE as u32, MF_BYCOMMAND) != 0,
                    _ => true,
                }
        };
        if ok {
            self.report = report;
            self.data.szTip.fill(0);
            self.data.szTip[..tip.len()].copy_from_slice(&tip);
        }
        ok
    }
    pub fn add(&mut self) {
        if self.menu.is_null() {
            return;
        }
        self.remove();
        if !self.refresh_status() {
            return;
        }
        // SAFETY: host, icon, and menu outlive registration. Require V4 callbacks.
        unsafe {
            self.active = Shell_NotifyIconW(NIM_ADD, &self.data) != 0;
            self.data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if self.active && Shell_NotifyIconW(NIM_SETVERSION, &self.data) == 0 {
                self.remove();
            }
        }
    }
    pub fn check(&mut self) -> bool {
        // SAFETY: same registration, no borrowed memory held by the shell.
        if self.active
            && (!self.refresh_status() || unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) } == 0)
        {
            self.remove();
        }
        self.active
    }
    fn remove(&mut self) {
        if self.active {
            // SAFETY: called before the host and the owned icon are destroyed.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &self.data);
            }
            self.active = false;
        }
    }
    pub fn event(&mut self, position: usize, event: isize) -> Option<u32> {
        if !self.active || ((event as u32) >> 16) != self.data.uID {
            return None;
        }
        match event as u32 & 0xffff {
            NIN_SELECT | KEY_SELECT | WM_LBUTTONDBLCLK => Some(SHOW),
            WM_CONTEXTMENU => {
                let (x, y) = (position as i16 as i32, (position >> 16) as i16 as i32);
                // SAFETY: the host owns the popup. Use the returned command synchronously.
                unsafe {
                    let host = self.data.hWnd;
                    SetForegroundWindow(host);
                    let cmd = TrackPopupMenu(
                        self.menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                        x,
                        y,
                        0,
                        host,
                        null(),
                    );
                    PostMessageW(host, WM_NULL, 0, 0);
                    match cmd as usize {
                        OPEN => Some(SHOW),
                        PAUSE => self.sharing.map(|(command, _)| command),
                        EXIT => Some(QUIT),
                        _ => {
                            Shell_NotifyIconW(NIM_SETFOCUS, &self.data);
                            None
                        }
                    }
                }
            }
            _ => None,
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        // SAFETY: the sole menu owner, after TrackPopupMenu has returned.
        if !self.menu.is_null() {
            unsafe {
                DestroyMenu(self.menu);
            }
        }
    }
}

// Sleepy cat, 1-bit transparency mask plus BGRA. CreateIcon copies both arrays.
pub fn icon() -> HICON {
    let mut mask = [255u8; 128];
    let mut pixels = [0u8; 4096];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let dx = (x - 15).abs();
            let face = dx * dx * 3 + (y - 18).pow(2) * 4 < 600;
            let ear = (2..17).contains(&y) && dx >= 14 - y && dx <= 11 + y / 5;
            if !(face || ear) {
                continue;
            }
            let eye = (4..=9).contains(&dx) && y == 16 + i32::from((5..=8).contains(&dx));
            let nose = dx < 2 && y == 21;
            let color = if eye || nose {
                [52, 38, 28, 255]
            } else {
                [112, 192, 255, 255]
            };
            let i = (y * 32 + x) as usize;
            mask[i / 8] &= !(128 >> (i % 8));
            pixels[i * 4..i * 4 + 4].copy_from_slice(&color);
        }
    }
    // SAFETY: correct 32×32 packed mask and color buffer sizes. Caller owns the icon.
    unsafe { CreateIcon(null_mut(), 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}

#[cfg(test)]
#[test]
fn popup_and_tooltip_track_scope_without_duplicate_pause_actions() {
    // Exercise a private native popup without adding an icon to Explorer.
    let mut tray = Tray::new(null_mut(), null_mut(), true, None);
    // SAFETY: on this thread only. Drop owns the menu. Each native string
    // output buffer is sized in UTF-16 units and read only on success.
    unsafe {
        tray.menu = CreatePopupMenu();
        assert!(!tray.menu.is_null());
        assert_ne!(
            AppendMenuW(tray.menu, MF_GRAYED, 0, w!("仅本机 · 未上报")),
            0
        );
        assert_ne!(AppendMenuW(tray.menu, MF_STRING, OPEN, w!("打开 Neko")), 0);
        assert_ne!(AppendMenuW(tray.menu, MF_STRING, EXIT, w!("退出 Neko")), 0);
        for scope in [
            Some("状态、应用、标题与截图"),
            Some("状态、应用名与截图"),
            Some("状态与截图"),
            Some("仅设备状态"),
            None,
            Some("状态、应用与标题"),
            Some("状态与应用名"),
            None,
        ] {
            let report = Report {
                scope,
                ..Default::default()
            };
            assert!(tray.set_report(report));
            assert!(tray.set_report(report));
            let mut text = [0u16; 128];
            let len = GetMenuStringW(tray.menu, 0, text.as_mut_ptr(), 128, MF_BYPOSITION);
            assert!(len > 0);
            let expected = scope.unwrap_or("未上报");
            assert!(String::from_utf16_lossy(&text[..len as usize]).contains(expected));
            assert!(String::from_utf16_lossy(&tray.data.szTip).contains(expected));
            assert_eq!(
                GetMenuItemCount(tray.menu),
                if scope.is_some() { 4 } else { 3 }
            );
            if scope.is_some() {
                assert_eq!(GetMenuItemID(tray.menu, 2), PAUSE as u32);
            }
        }
        for (scope, updating, uncertain, removal, pairing, label) in [
            (
                Some("状态与截图"),
                true,
                false,
                false,
                false,
                "正在更新上报范围",
            ),
            (None, true, false, false, false, "已暂停"),
            (None, false, true, false, false, "请核对启动授权"),
            (None, false, true, true, false, "移除配对尚未确认"),
            (None, false, false, true, false, "移除配对尚未确认"),
            (None, false, false, false, true, "本机配对尚未确认"),
            (None, false, false, false, false, "仅本机"),
        ] {
            let report = Report {
                scope,
                updating,
                uncertain,
                removal,
                pairing,
            };
            assert!(tray.set_report(report));
            let mut text = [0u16; 128];
            let len = GetMenuStringW(tray.menu, 0, text.as_mut_ptr(), 128, MF_BYPOSITION);
            assert!(len > 0);
            assert!(String::from_utf16_lossy(&text[..len as usize]).contains(label));
            assert!(String::from_utf16_lossy(&tray.data.szTip).contains(label));
            assert_eq!(
                GetMenuItemCount(tray.menu),
                if scope.is_some() { 4 } else { 3 }
            );
            let len = GetMenuStringW(tray.menu, EXIT as u32, text.as_mut_ptr(), 128, MF_BYCOMMAND);
            assert!(len > 0);
            assert_eq!(
                String::from_utf16_lossy(&text[..len as usize]),
                if removal {
                    "退出，可能保留本机配对和启动授权"
                } else if pairing {
                    "退出，可能保留本机密钥"
                } else if updating || uncertain {
                    "退出，可能保留启动授权"
                } else {
                    "退出 Neko"
                }
            );
        }
    }
}
