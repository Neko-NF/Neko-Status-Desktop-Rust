use super::*;

impl Desktop {
    pub(super) fn can_welcome(&self) -> bool {
        if self.page != Page::Overview
            || !self.persist
            || self.fixed.is_some()
            || self.rehearse
            || self.ask_close
            || self.storage_unavailable()
            || self.save_failed
            || self.profile.rules_pending()
            || self.transfer.busy()
            || self.connect.busy()
            || self.picture.open()
            || self.automatic.busy()
            || self.automatic.configured()
        {
            return false;
        }
        let host = self.host.borrow();
        if host.preview()
            || host.state() != device::State::Local
            || host.cold_start.is_some()
            || host.registration_pending
            || host.account.busy()
        {
            return false;
        }
        let report = host.snapshot();
        !report.has_session && !report.active && report.start_issue.is_none() && !report.can_retry
    }

    fn can_welcome_import(&self) -> bool {
        cfg!(windows) && !self.profile.can_undo()
    }

    pub(crate) fn offer_welcome(&mut self) {
        if std::mem::take(&mut self.offer_pending) && self.can_welcome() {
            self.welcome = true;
        }
    }

    pub(super) fn welcome_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_window_active() || !w.is_visible() {
            return;
        }
        self.offer_pending = false;
        match id {
            QuickStart => {
                self.welcome = true;
                self.keys[SkipSetup as usize].focus(w, cx);
            }
            SkipSetup if self.welcome => {
                self.welcome = false;
                self.keys[Home as usize].focus(w, cx);
            }
            SetupServer if self.welcome => {
                self.act(Details, w, cx);
                self.connection_action(LoginMethod, w, cx);
                return;
            }
            SetupImport if self.welcome && self.can_welcome_import() => {
                self.act(Settings, w, cx);
                self.transfer_action(PreviewSettings, w, cx);
                return;
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn welcome_panel(
        &self,
        width: f32,
        height: f32,
        split: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let compact = !split && width < 560.;
        let action = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .when(split, |e| e.w_full().justify_center())
                .child(label)
                .a11y_disabled(false)
        };
        let mut actions = if split {
            col().w_full()
        } else {
            row().flex_wrap()
        }
        .gap(dp(6.))
        .child(action(SetupServer, "连接服务器"));
        if self.can_welcome_import() {
            actions = actions.child(action(SetupImport, "预览旧版配置"));
        }
        actions = actions.child(action(SkipSetup, "跳过，稍后配置"));
        col()
            .w(dp(width))
            .min_h(dp(height))
            .flex_none()
            .justify_center()
            .gap(dp(if split { 16. } else { 8. }))
            .px(dp(if compact { 12. } else { 22. }))
            .py(dp(12.))
            .bg(rgb(p.banner))
            .rounded(dp(14.))
            .border_1()
            .border_color(rgb(p.line))
            .when(split, |e| {
                e.child(
                    row()
                        .gap(dp(8.))
                        .child(Icon::Monitor.draw(p.quiet, 16.))
                        .child(text("仅本机", 14., p.quiet)),
                )
            })
            .child(bold(
                "欢迎使用 Neko Status",
                if split { 20. } else { 18. },
                p.text,
            ))
            .child(text(
                if compact {
                    "无需登录即可查看本机状态。配对后不会自动上报。"
                } else {
                    "无需登录即可查看本机状态。用账号或设备密钥配对后，由你决定是否上报。"
                },
                14.,
                p.quiet,
            ))
            .child(actions)
    }
}
