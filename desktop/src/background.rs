use super::*;
use preferences::CloseAction;

impl Desktop {
    pub(super) fn choose_close(&mut self, id: Intent, cx: &mut Context<Self>) {
        let close = match id {
            AskOnClose => CloseAction::Ask,
            TrayOnClose if self.tray => CloseAction::Tray,
            ExitOnClose => CloseAction::Exit,
            _ => return,
        };
        let prefs = Preferences {
            close,
            ..self.prefs
        };
        self.save_failed = self.persist && !self.profile.save(prefs, self.interval);
        if !self.save_failed {
            self.prefs = prefs;
        } else if !self.profile.current() {
            self.host.borrow_mut().pause();
        }
        cx.notify();
    }

    // Called by both the platform close request and Ctrl+W. Returning false
    // keeps the window alive until a focused choice has been made.
    pub(super) fn should_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.host.borrow_mut().cancel_unstarted();
        self.updates.cancel();
        self.clear_picture(w);
        self.leave_lab(cx);
        let pending = self.host.borrow().removal_unconfirmed()
            || self.host.borrow().startup_close_unconfirmed
            || self.host.borrow().narrowing_startup()
            || self.host.borrow().scope_unconfirmed()
            || (self.host.borrow().saving() && self.host.borrow().state() == device::State::Local);
        match self.prefs.close {
            CloseAction::Tray if self.tray => true,
            action if action == CloseAction::Ask || pending => {
                self.ask_close = true;
                self.keys[CancelClose as usize].focus(w, cx);
                cx.notify();
                false
            }
            _ => {
                self.host.borrow_mut().exit(false);
                cx.set_quit_mode(QuitMode::LastWindowClosed);
                true
            }
        }
    }

    pub(super) fn close_choice(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ask_close {
            return;
        }
        match id {
            CancelClose => {
                self.ask_close = false;
                let focus = match self.page {
                    Page::Overview => Home,
                    Page::Privacy => Privacy,
                    Page::Settings => Settings,
                    Page::Notices => Notices,
                    Page::Health => Back,
                    Page::Account => AccountPage,
                    Page::System | Page::Updates => Back,
                };
                self.keys[focus as usize].focus(w, cx);
                cx.notify();
            }
            KeepRunning => {
                self.ask_close = false;
                if self.tray {
                    w.remove_window();
                } else {
                    self.keys[Home as usize].focus(w, cx);
                    w.minimize_window();
                    cx.notify();
                }
            }
            QuitNow => {
                self.host.borrow_mut().exit(false);
                cx.quit();
            }
            _ => (),
        }
    }

    pub(super) fn close_dialog(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let active = self.host.borrow().snapshot().active;
        let keep = if self.tray {
            "最小化到托盘"
        } else {
            "最小化到任务栏"
        };
        let button = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .border_color(rgb(p.muted))
                .child(label)
                .when(narrow && id == KeepRunning, |e| e.w_full().justify_center())
                .when(narrow && matches!(id, CancelClose | QuitNow), |e| {
                    e.flex_1().justify_center()
                })
                .a11y_disabled(false)
        };
        let dialog = col()
            .w_full()
            .max_w(dp(450.))
            .p(dp(if narrow { 14. } else { 20. }))
            .gap(dp(if narrow { 10. } else { 16. }))
            .bg(rgb(p.surface))
            .rounded(dp(14.))
            .border_1()
            .border_color(rgb(p.line))
            .child(
                row()
                    .gap(dp(10.))
                    .child(logo(p.accent))
                    .child(bold("关闭窗口", 20., p.text)),
            )
            .child(text(
                if self.host.borrow().removal_unconfirmed() {
                    "尚未确认移除配对。现在退出可能保留本机密钥和启动上报授权。"
                } else if self.host.borrow().startup_close_unconfirmed {
                    "尚未确认关闭启动上报。现在退出，下次启动时可能仍会显示上报倒计时。"
                } else if self.host.borrow().narrowing_startup()
                    || self.host.borrow().scope_unconfirmed()
                {
                    "尚未确认下次启动的上报范围。现在退出可能保留原来的分享选择。"
                } else if self.host.borrow().saving()
                    && self.host.borrow().state() == device::State::Local
                {
                    "配对尚未确认。现在退出可能留下设备密钥。请等清理完成后再退出。"
                } else if active && self.fixed.is_some() {
                    "最小化后继续模拟，不会向服务器发送数据。"
                } else if active {
                    "最小化后会继续上报。退出程序会停止上报。"
                } else {
                    "最小化后 Neko 会继续在后台运行。"
                },
                14.,
                p.text,
            ))
            .when(active, |e| e.child(row().child(button(Pause, "暂停上报"))))
            .child(if narrow {
                col()
                    .gap(dp(8.))
                    .w_full()
                    .child(button(KeepRunning, keep))
                    .child(
                        row()
                            .gap(dp(8.))
                            .w_full()
                            .child(button(CancelClose, "取消"))
                            .child(button(QuitNow, "退出程序")),
                    )
            } else {
                row()
                    .gap(dp(8.))
                    .justify_end()
                    .child(button(CancelClose, "取消"))
                    .child(button(QuitNow, "退出程序"))
                    .child(button(KeepRunning, keep))
            });
        col()
            .size_full()
            .font(self.fonts.active.clone())
            .bg(rgb(p.base))
            .text_color(rgb(p.text))
            .p(dp(16.))
            .items_center()
            .justify_center()
            .on_key_down(cx.listener(Self::key))
            .child(dialog)
    }

    pub(super) fn background_preferences(&self, section: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let mut choices = row().gap(dp(4.)).flex_wrap();
        for (id, action) in [
            (AskOnClose, CloseAction::Ask),
            (TrayOnClose, CloseAction::Tray),
            (ExitOnClose, CloseAction::Exit),
        ] {
            if action == CloseAction::Tray && !self.tray {
                if self.prefs.close == action {
                    choices = choices.child(
                        row()
                            .h(dp(32.))
                            .px(dp(9.))
                            .rounded(dp(8.))
                            .bg(rgb(p.base))
                            .border_1()
                            .border_color(rgb(p.line))
                            .child(text(action.label(), 14., p.quiet)),
                    );
                }
                continue;
            }
            choices = choices.child(
                self.button(id, action.label(), action == self.prefs.close, cx)
                    .h(dp(32.))
                    .px(dp(9.))
                    .child(action.label())
                    .a11y_disabled(false),
            );
        }
        let title = if self.fixed.is_some() {
            "窗口行为"
        } else {
            "后台与启动"
        };
        let panel = section.child(bold(title, 15., p.text));
        #[cfg(windows)]
        let panel = self.startup_panel(panel, cx).when(self.persist, |e| {
            e.child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(dp(6.))
                    .justify_between()
                    .child(text("系统推送通知", 14., p.text))
                    .child(
                        self.button(ManageNotices, "管理系统通知和勿扰模式", false, cx)
                            .child(self.notice_status())
                            .child(Icon::Next.draw(p.quiet, 15.))
                            .a11y_disabled(false),
                    ),
            )
        });
        panel
            .child(text("关闭窗口时", 14., p.text))
            .when(!self.storage_unavailable(), |e| e.child(choices))
            .when(!self.tray && self.prefs.close == CloseAction::Tray, |e| {
                e.child(text(
                    "托盘不可用，关闭窗口将退出。按 Ctrl+W 可最小化。",
                    13.,
                    p.quiet,
                ))
            })
    }
}

#[cfg(windows)]
impl Desktop {
    pub(super) fn refresh_startup(&mut self) {
        self.startup_error = None;
        self.startup = (!self.host.borrow().preview() && self.persist).then(startup::status);
    }
    pub(super) fn startup_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        use startup::{Error, State};
        let Some(state) = self.startup else { return };
        if self.page != Page::Settings
            || self.transfer.busy()
            || self.host.borrow().preview()
            || !w.is_window_active()
            || !w.is_visible()
            || !self.persist
        {
            return;
        }
        self.startup_error = None;
        match id {
            RefreshStartup => self.refresh_startup(),
            SystemStartup => {
                if !startup::open_settings() {
                    self.startup_error =
                        Some("无法打开系统设置。请前往 Windows 设置 → 应用 → 启动。");
                }
            }
            EnableStartup | DisableStartup
                if state.editable() && state.registered() == (id == DisableStartup) =>
            {
                match startup::set(id == EnableStartup) {
                    Ok(next) => self.startup = Some(next),
                    Err(err) => {
                        self.startup = Some(startup::status());
                        self.startup_error = Some(match err {
                            Error::Other => "同名启动项已变更，未覆盖。",
                            Error::Unavailable => "无法核对当前程序路径和启动项，请重试。",
                            Error::Save => "无法确认更改，请检查启动项和写入权限。",
                        });
                    }
                }
            }
            _ => return,
        }
        let focus = match self.startup {
            Some(State::Off) => EnableStartup,
            Some(s) if s.registered() => DisableStartup,
            _ => RefreshStartup,
        };
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }

    fn startup_panel(&self, panel: Div, cx: &Context<Self>) -> Div {
        use startup::State;
        let Some(state) = self.startup else {
            return panel;
        };
        let p = self.ink;
        let (action, label, note) = match state {
            State::Off => (
                EnableStartup,
                "开启",
                "登录 Windows 后在托盘运行。启动上报需在隐私中单独开启。",
            ),
            State::Registered => (
                DisableStartup,
                "关闭",
                "登录 Windows 后在托盘运行。若已开启启动上报，会先显示倒计时。",
            ),
            State::DisabledByWindows => (
                DisableStartup,
                "取消登记",
                "Windows 已禁用。可在系统启动应用中恢复。",
            ),
            State::Unconfirmed => (
                DisableStartup,
                "取消登记",
                "已登记，请在 Windows 中确认是否启用。",
            ),
            State::Other => (
                RefreshStartup,
                "重新检查",
                "已有其他同名启动项。请先在原位置关闭。",
            ),
            State::Unavailable => (RefreshStartup, "重新检查", "无法核对程序位置或启动项。"),
        };
        let show_system = matches!(
            state,
            State::Unconfirmed | State::DisabledByWindows | State::Other
        );
        panel
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .flex_wrap()
                    .child(text("开机自启动", 14., p.text))
                    .child(
                        self.button(
                            action,
                            match action {
                                EnableStartup => "开启开机自启动",
                                DisableStartup => "关闭开机自启动",
                                _ => "重新检查启动项",
                            },
                            false,
                            cx,
                        )
                        .border_color(rgb(p.muted))
                        .h(dp(32.))
                        .child(label)
                        .a11y_disabled(false),
                    ),
            )
            .child(text(
                note,
                13.,
                if state.editable() && !show_system {
                    p.quiet
                } else {
                    p.warning
                },
            ))
            .when(show_system, |e| {
                e.child(
                    row().child(
                        self.button(SystemStartup, "打开 Windows 启动设置", false, cx)
                            .child("打开 Windows 启动设置")
                            .a11y_disabled(false),
                    ),
                )
            })
            .when_some(self.startup_error, |e, msg| {
                e.child(text(msg, 13., p.danger))
            })
            .child(div().h(px(1.)).w_full().bg(rgb(p.line)))
    }
}
