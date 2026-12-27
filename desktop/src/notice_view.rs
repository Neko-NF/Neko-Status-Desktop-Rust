use super::*;
use preferences::{Notifications, Profile};
use resident::notifications::{self, Delivery};

pub(crate) fn sync(profile: &Profile) {
    let choice = profile.prefs.notifications;
    notifications::configure(
        profile.available() && !profile.notices_muted() && choice.enabled,
        choice.quiet,
    );
}

impl Desktop {
    pub(crate) fn notice_status(&self) -> &'static str {
        let choice = self.prefs.notifications;
        if self.storage_unavailable() {
            "设置不可用"
        } else if notifications::changed() {
            "请重新核对"
        } else if self.profile.notices_muted() {
            "本次已静音"
        } else if choice.quiet {
            "勿扰模式"
        } else if !choice.enabled {
            "仅应用内"
        } else if !self.tray {
            "托盘不可用"
        } else if !desktop_guard::monitor_ready() {
            "等待 Windows"
        } else {
            "已开启"
        }
    }

    fn choose_notices(&mut self, next: Notifications, w: &Window, cx: &mut Context<Self>) {
        if self.page != Page::Notices
            || !self.persist
            || self.storage_unavailable()
            || notifications::changed()
            || self.ask_close
            || !w.is_window_active()
            || !w.is_visible()
            || next == self.prefs.notifications
        {
            return;
        }

        // Stop pending delivery before persisting a restriction. Re-enabling
        // always requires successful readback and a visible foreground window.
        notifications::configure(false, false);
        let window = desktop_guard::Foreground::read(w);
        let epoch = desktop_guard::generation();
        let expands = next != next.reviewed(self.prefs.notifications, false);
        let valid = || !expands || (epoch == desktop_guard::generation() && window.valid());
        if self.profile.save_notifications(next, valid) {
            self.prefs.notifications = next;
        } else if self.profile.preferences_pending() {
            self.host.borrow().revisions.expedite();
            self.save_notice = Some("偏好正在保存。通知已暂时静音，请稍后重新选择。");
        } else if !self.profile.current() {
            self.host.borrow_mut().pause();
        }
        sync(&self.profile);
        cx.notify();
    }

    pub(super) fn notice_panel(&self, body: Div, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let choice = self.prefs.notifications;
        let panel = col()
            .w_full()
            .gap(dp(10.))
            .p(dp(16.))
            .rounded(dp(12.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.surface));
        let panel = if self.storage_unavailable() {
            panel.child(text(
                "本机设置无法读取，系统通知已暂停。请恢复设置后重新打开窗口。",
                14.,
                p.warning,
            ))
        } else if notifications::changed() {
            panel.child(text(
                "通知设置已变化或无法读取，已暂停系统通知。请重新打开窗口核对。",
                14.,
                p.warning,
            ))
        } else {
            let toggle = |label: &'static str, checked: bool, enabled: bool| {
                row()
                    .w_full()
                    .justify_between()
                    .gap(dp(8.))
                    .child(text(label, 14., p.text).flex_1())
                    .child(
                        toggle_switch(label, w)
                            .accessibility_label(label)
                            .checked(checked)
                            .color(rgb(p.accent))
                            .on_change(cx.listener(move |s, value: &bool, w, cx| {
                                let mut next = s.prefs.notifications;
                                if enabled {
                                    next.enabled = *value;
                                } else {
                                    next.quiet = *value;
                                }
                                s.choose_notices(next, w, cx);
                            })),
                    )
            };
            let (hint, color) = if self.profile.notices_muted() {
                (
                    "未能保存。已在本次运行中静音，重启后将使用上次保存的设置。",
                    p.warning,
                )
            } else if choice.quiet {
                ("仅在 Neko 内提醒，不影响其他应用。", p.quiet)
            } else if choice.enabled && !self.tray {
                ("托盘不可用，暂时仅在 Neko 内提醒。", p.warning)
            } else if choice.enabled && !desktop_guard::monitor_ready() {
                (
                    "等待 Windows 恢复锁屏检测，暂时仅在 Neko 内提醒。",
                    p.warning,
                )
            } else if choice.enabled {
                (
                    "上报状态变化或系统负载较高时提醒。Windows 可能会将通知静音。",
                    p.quiet,
                )
            } else {
                ("开启后，Windows 可显示系统负载和上报状态提醒。", p.quiet)
            };
            panel
                .child(toggle("系统推送通知", choice.enabled, true))
                .child(toggle("勿扰模式", choice.quiet, false))
                .child(text(hint, 13., color))
        };
        let items = notifications::recent();
        let mut recent = col()
            .w_full()
            .gap(dp(9.))
            .child(bold("最近 15 分钟", 16., p.text))
            .when(items.is_empty(), |e| {
                e.child(text("暂无提醒。", 14., p.quiet))
            });
        for item in items {
            let (title, detail) = item.notice.text();
            let minutes = item.at.elapsed().as_secs() / 60;
            let when = if minutes == 0 {
                "刚刚".to_owned()
            } else {
                format!("{minutes} 分钟前")
            };
            let color = match item.delivery {
                Delivery::Failed | Delivery::Unknown | Delivery::Unavailable => p.warning,
                _ => p.quiet,
            };
            recent = recent.child(
                col()
                    .w_full()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .pt(dp(9.))
                    .gap(dp(5.))
                    .child(
                        row()
                            .flex_wrap()
                            .gap(dp(6.))
                            .justify_between()
                            .child(bold(title, 14., p.text))
                            .child(text(
                                format!("{when} · {}", item.delivery.label()),
                                13.,
                                color,
                            )),
                    )
                    .child(text(detail, 14., p.quiet))
                    .when(
                        item.notice
                            .activity()
                            .is_some_and(|tag| self.host.borrow().account.alert_click(tag)),
                        |e| {
                            e.child(
                                row().child(
                                    self.button(OpenRecentActivity, "查看关注动态", false, cx)
                                        .child("查看关注动态")
                                        .a11y_disabled(false),
                                ),
                            )
                        },
                    ),
            );
        }
        body.child(panel).child(recent)
    }
}
