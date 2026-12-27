use super::*;

fn foreground(w: &Window) -> bool {
    if !w.is_visible() || !w.is_window_active() {
        return false;
    }
    #[cfg(windows)]
    {
        desktop_guard::Foreground::read(w).local_foreground()
            && (!desktop_guard::monitor_ready() || desktop_guard::available())
    }
    #[cfg(not(windows))]
    true
}

impl Desktop {
    pub(super) fn shortcut_allowed(&self, id: Intent, w: &Window) -> bool {
        match id {
            KeyboardHelp => self.page == Page::Settings && self.can_open_shortcuts(),
            ShortcutHome | ShortcutPrivacy | ShortcutAccount | ShortcutNotices
            | ShortcutSettings => self.page == Page::Shortcuts && foreground(w),
            SystemInfo if self.page == Page::Shortcuts => foreground(w),
            _ => true,
        }
    }

    pub(super) fn can_open_shortcuts(&self) -> bool {
        matches!(self.page, Page::Overview | Page::Settings)
            && !self.ask_close
            && !self.transfer.busy()
            && !self.automatic.busy()
            && !self.picture.open()
            && !self.connect.busy()
            && self.host.borrow().state() != device::State::Reading
    }

    pub(super) fn open_shortcuts(
        &mut self,
        source: Option<Intent>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_open_shortcuts() || !foreground(w) {
            return false;
        }
        let focus = match source {
            Some(id) => id as usize,
            None => match self.keys.iter().position(|key| key.is_focused(w)) {
                Some(index) => index,
                None if w.focused(cx).is_some() => return false,
                None if self.page == Page::Settings => KeyboardHelp as usize,
                None => Home as usize,
            },
        };
        #[cfg(windows)]
        self.stop_startup_edit();
        self.shortcut_origin = (self.page, focus);
        self.page = Page::Shortcuts;
        self.keys[Back as usize].focus(w, cx);
        cx.notify();
        true
    }

    pub(super) fn close_shortcuts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (page, mut focus) = self.shortcut_origin;
        self.page = page;
        if focus == Pause as usize && !self.host.borrow().snapshot().active {
            focus = if page == Page::Settings {
                KeyboardHelp
            } else {
                Home
            } as usize;
        }
        self.keys[focus].focus(w, cx);
        #[cfg(windows)]
        if page == Page::Settings {
            self.refresh_startup(w, cx);
        }
        cx.notify();
    }

    pub(super) fn shortcut_destination(
        &mut self,
        id: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination = match id {
            ShortcutHome => Home,
            ShortcutPrivacy => Privacy,
            ShortcutAccount => AccountPage,
            ShortcutNotices => Notices,
            ShortcutSettings => Settings,
            _ => return,
        };
        self.act(destination, w, cx);
    }

    pub(super) fn shortcuts_body(
        &self,
        body: Div,
        panel: Div,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let key = |value: &'static str| {
            bold(value, 13., p.text)
                .flex_none()
                .bg(rgb(p.base))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(dp(5.))
                .px(dp(7.))
                .py(dp(1.))
        };
        let group = |label| col().gap(dp(4.)).child(bold(label, 15., p.text).mb(dp(4.)));
        let action = |label, binding| {
            row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .min_h(dp(32.))
                .gap(dp(6.))
                .child(text(label, 14., p.text))
                .child(key(binding))
        };
        let mut pages = group("打开页面");
        for (id, label, binding, aria) in [
            (ShortcutHome, "概览", "Ctrl+1", "概览，Ctrl+1"),
            (
                ShortcutPrivacy,
                "上报与隐私",
                "Ctrl+2",
                "上报与隐私，Ctrl+2",
            ),
            (ShortcutAccount, "账号", "Ctrl+3", "账号，Ctrl+3"),
            (
                SystemInfo,
                "网络与系统信息（概览）",
                "Ctrl+4",
                "网络与系统信息，概览中按 Ctrl+4",
            ),
            (ShortcutNotices, "本机提醒", "Ctrl+5", "本机提醒，Ctrl+5"),
            (ShortcutSettings, "设置", "Ctrl+,", "设置，Ctrl+,"),
        ] {
            pages = pages.child(
                self.button(id, aria, false, cx)
                    .w_full()
                    .justify_between()
                    .flex_wrap()
                    .h_auto()
                    .min_h(dp(36.))
                    .px(dp(5.))
                    .child(text(label, 14., p.accent))
                    .child(key(binding))
                    .a11y_disabled(false),
            );
        }
        let theme = if self.system_contrast {
            "打开设置"
        } else if self.prefs.contrast {
            "退出高对比度"
        } else {
            "切换明暗模式"
        };
        let close = if !self.tray && self.prefs.close == preferences::CloseAction::Tray {
            "最小化窗口"
        } else {
            "关闭窗口"
        };
        let view = group("显示")
            .child(action(theme, "Ctrl+T"))
            .child(action("放大界面", "Ctrl+="))
            .child(action("缩小界面", "Ctrl+-"))
            .child(action("恢复默认缩放", "Ctrl+0"));
        let window = group("上报与窗口")
            .child(action("暂停上报或取消确认", "Ctrl+."))
            .child(action("返回或取消", "Esc"))
            .child(action(close, "Ctrl+W"))
            .child(action("退出程序", "Ctrl+Q"));
        let pages = col()
            .gap(dp(12.))
            .child(pages)
            .child(action("概览或设置中打开快捷键", "Ctrl+/"))
            .child(action("上一项设置分类", "Ctrl+Page Up"))
            .child(action("下一项设置分类", "Ctrl+Page Down"));
        let controls = col().gap(dp(16.)).child(view).child(window);
        body.child(if narrow {
            panel.gap(dp(18.)).child(pages).child(controls)
        } else {
            panel
                .flex_row()
                .gap(dp(36.))
                .child(pages.flex_1())
                .child(controls.flex_1())
        })
    }
}
