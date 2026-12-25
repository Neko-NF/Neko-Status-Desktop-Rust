//! One icon and one popup per host, all owned by the GUI thread.
use super::*;
use windows_sys::Win32::UI::Shell::*;

pub const NOTIFY: u32 = WM_APP + 40;
const OPEN: usize = 10;
const EXIT: usize = 11;
const PAUSE: usize = 12;
type ShareMenu = (u32, fn() -> bool);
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
    live: bool,
}

impl Tray {
    pub fn new(host: HWND, icon: HICON, disabled: bool, sharing: Option<ShareMenu>) -> Self {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: host,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: NOTIFY,
            hIcon: icon,
            ..Default::default()
        };
        let tip = wide(if DEMO.get() {
            "Neko Status · 演示，未分享"
        } else {
            "Neko Status · 仅本机，未分享"
        });
        data.szTip[..tip.len()].copy_from_slice(&tip);
        let mut tray = Self {
            data,
            menu: null_mut(),
            active: false,
            sharing,
            live: false,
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
                        w!("演示 · 未分享")
                    } else {
                        w!("仅本机 · 未分享")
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
        let Some((_, active)) = self.sharing else {
            return true;
        };
        let live = active();
        if live == self.live {
            return true;
        }
        let (label, tip) = if live {
            (w!("分享中 · 仅设备状态"), "Neko · 分享设备状态，右键暂停")
        } else {
            (w!("仅本机 · 未分享"), "Neko Status · 仅本机，未分享")
        };
        // SAFETY: self owns this menu on the shell thread. Labels are static.
        let ok = unsafe {
            ModifyMenuW(
                self.menu,
                0,
                MF_BYPOSITION | MF_GRAYED | MF_STRING,
                0,
                label,
            ) != 0
                && if live {
                    InsertMenuW(
                        self.menu,
                        2,
                        MF_BYPOSITION | MF_STRING,
                        PAUSE,
                        w!("立即暂停分享"),
                    ) != 0
                } else {
                    DeleteMenu(self.menu, PAUSE as u32, MF_BYCOMMAND) != 0
                }
        };
        if ok {
            self.live = live;
            let tip = wide(tip);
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
