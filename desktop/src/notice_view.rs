use super::*;
use crate::external_link::{Handoff, NOTIFICATIONS};
use gpui_kit::component::live_region::LiveRegion;
use preferences::{Notifications, Profile};
use resident::notifications::{self, Delivery};
use std::time::SystemTime;

pub(crate) fn sync(profile: &Profile) {
    let choice = profile.prefs.notifications;
    notifications::configure(
        profile.available() && !profile.notices_muted() && choice.enabled,
        choice.quiet,
    );
}

impl Desktop {
    pub(crate) fn notice_status(&self) -> &'static str {
        let choice = self.profile.prefs.notifications;
        if self.profile.requested_limit().is_some() && self.profile.preferences_pending() {
            "已静音，正在保存"
        } else if self.storage_unavailable() {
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

    fn can_open_notice_settings(&self) -> bool {
        self.page == Page::Notices
            && self.persist
            && !self.ask_close
            && !self.automatic.busy()
            && !self.host.borrow().preview()
            && !self.storage_unavailable()
            && !self.profile.notices_muted()
            && self.notice_choice().allowed()
            && !notifications::changed()
            && self.tray
            && desktop_guard::monitor_ready()
    }

    pub(super) fn sync_notice_link(&mut self) {
        if !matches!(self.notice_link, Handoff::Idle) && !self.can_open_notice_settings() {
            self.notice_link = Handoff::Idle;
        }
    }

    pub(super) fn open_notice_settings(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.can_open_notice_settings() && w.is_visible() && w.is_window_active() {
            self.open_external(NOTIFICATIONS, |s| &mut s.notice_link, w, cx);
        }
    }

    fn notice_choice(&self) -> Notifications {
        self.profile
            .requested_limit()
            .unwrap_or(self.profile.prefs.notifications)
    }

    // The tray can reopen a different window after the queue has drained.
    // Only an exact, non-delivering choice may release the temporary mute here.
    pub(crate) fn finish_notice_limit(&mut self) {
        self.prefs.notifications = self.profile.prefs.notifications;
        let Some(requested) = self.profile.requested_limit() else {
            return;
        };
        if self.profile.preferences_pending() {
            return;
        }
        let saved = self.profile.available()
            && !requested.allowed()
            && self.profile.prefs.notifications == requested;
        if saved {
            self.profile.set_notices_muted(false);
            sync(&self.profile);
        }
        self.save_notice = Some(if !saved {
            "通知偏好未保存，本次已静音。请在「本机提醒」重试。"
        } else if requested.quiet {
            "已保存勿扰模式。"
        } else {
            "系统推送通知已关闭。"
        });
    }

    pub(super) fn retry_notices(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile.preferences_pending() || !self.profile.notices_muted() {
            return;
        }
        match (id, self.profile.requested_limit()) {
            (RetryNotices, Some(choice)) if !choice.allowed() => {
                self.choose_notices(choice, w, cx);
            }
            (ResumeNotices, None) if self.profile.prefs.notifications.allowed() => {
                self.choose_notices(self.profile.prefs.notifications, w, cx);
            }
            _ => return,
        }
        if !self.automatic.editing() {
            self.keys[Notices as usize].focus(w, cx);
        }
    }

    fn choose_notices(&mut self, next: Notifications, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Notices
            || !self.persist
            || self.storage_unavailable()
            || notifications::changed()
            || self.automatic.busy()
            || self.ask_close
            || !w.is_window_active()
            || !w.is_visible()
            || (next == self.notice_choice() && !self.profile.notices_muted())
        {
            return;
        }
        let current = self.notice_choice();
        let stored = self.profile.prefs.notifications;
        let expands = next.allowed()
            || next != next.reviewed(current, false)
            || next != next.reviewed(stored, false);

        // Stop pending shell delivery before waiting for any disk operation.
        notifications::configure(false, false);
        self.save_result = None;
        if !expands {
            if self.profile.queue_limit(next) {
                self.save_notice = Some("系统通知已静音，正在保存…");
                self.host.borrow().revisions.expedite();
            } else {
                self.save_notice = Some("通知偏好未保存，本次已静音。请稍后重试。");
                if !self.profile.available() {
                    self.host.borrow_mut().pause();
                }
            }
            cx.notify();
            return;
        }

        self.profile.set_notices_muted(true);
        self.save_notice = None;
        let window = desktop_guard::Foreground::read(w);
        let epoch = desktop_guard::generation();
        let deadline = Instant::now() + Duration::from_secs(8);
        let wall = SystemTime::now();
        let valid = move || {
            window.valid()
                && desktop_guard::generation() == epoch
                && Instant::now() < deadline
                && wall.elapsed().is_ok_and(|age| age < Duration::from_secs(8))
        };
        self.with_settings_edit(
            false,
            Notices,
            Some((epoch, deadline)),
            w,
            cx,
            move |profile, live| {
                profile
                    .save_notifications(next, || live() && valid())
                    .then_some(())
                    .ok_or("通知偏好未保存，本次已静音。请稍后重试。")
            },
            move |s, result, w, _| {
                s.prefs.notifications = s.profile.prefs.notifications;
                if !s.profile.available() {
                    s.host.borrow_mut().pause();
                }
                if result.is_ok()
                    && s.page == Page::Notices
                    && !s.ask_close
                    && w.is_visible()
                    && w.is_window_active()
                    && valid()
                    && !notifications::changed()
                    && s.profile.available()
                    && s.prefs.notifications == next
                {
                    s.profile.set_notices_muted(false);
                    sync(&s.profile);
                    s.save_notice = None;
                } else {
                    s.save_result = Some(false);
                    s.save_notice = Some("未能确认通知偏好，本次已静音。请重新核对。");
                }
            },
        );
    }

    pub(super) fn notice_panel(&self, body: Div, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let choice = self.notice_choice();
        let items = notifications::recent();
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
                                let mut next = s.notice_choice();
                                if enabled {
                                    next.enabled = *value;
                                } else {
                                    next.quiet = *value;
                                }
                                s.choose_notices(next, w, cx);
                            })),
                    )
            };
            let limit = self.profile.requested_limit().is_some();
            let waiting = self.profile.preferences_pending();
            let (hint, color) = if limit && waiting {
                ("已静音。收起窗口后仍会继续保存。", p.quiet)
            } else if limit {
                (
                    "本次已静音。通知偏好未保存，重启后仍会使用原设置。",
                    p.warning,
                )
            } else if self.profile.notices_muted() {
                (
                    "本次已静音。请核对通知设置，重启后将使用已保存的选择。",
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
                match items.first().map(|entry| entry.delivery) {
                    Some(Delivery::Quiet) => (
                        "上次提醒时 Windows 暂不接收通知。可检查系统勿扰或全屏状态。",
                        p.quiet,
                    ),
                    Some(Delivery::Failed) => {
                        ("上一条提醒未能提交给 Windows，仍可在下方查看。", p.warning)
                    }
                    Some(Delivery::Unknown) => (
                        "上次提醒时无法确认 Windows 通知状态。请检查系统设置。",
                        p.warning,
                    ),
                    Some(Delivery::Submitted) => (
                        "上一条提醒已提交给 Windows。若没有看到，请检查系统通知设置。",
                        p.quiet,
                    ),
                    _ => ("上报状态变化或系统负载较高时提醒。", p.quiet),
                }
            } else {
                ("开启后，Windows 可显示系统负载和上报状态提醒。", p.quiet)
            };
            let (hint, color) = match self.notice_link {
                Handoff::Idle => (hint, color),
                Handoff::Pending { .. } => ("正在打开 Windows 通知设置…", p.quiet),
                Handoff::Slow => (
                    "Windows 暂未响应。可手动打开「设置 → 系统 → 通知」。",
                    p.warning,
                ),
                Handoff::Inactive => ("已取消打开，请返回主窗口重试。", p.quiet),
                Handoff::Failed => (
                    "无法打开通知设置。请前往 Windows「设置 → 系统 → 通知」。",
                    p.warning,
                ),
            };
            panel
                .child(toggle("系统推送通知", choice.enabled, true))
                .child(toggle("勿扰模式", choice.quiet, false))
                .child(
                    LiveRegion::new("notice-choice", hint)
                        .text_size(dp(13.))
                        .line_height(dp(19.))
                        .text_color(rgb(color)),
                )
                .when(self.can_open_notice_settings(), |e| {
                    e.child(
                        row().child(
                            self.button(WindowsNotifications, "Windows 通知设置", false, cx)
                                .child("Windows 通知设置")
                                .a11y_disabled(self.notice_link.pending()),
                        ),
                    )
                })
                .when(limit && !waiting, |e| {
                    e.child(
                        self.button(RetryNotices, "重试保存", false, cx)
                            .child("重试保存")
                            .a11y_disabled(false),
                    )
                })
                .when(
                    !limit && !waiting && self.profile.notices_muted() && choice.allowed(),
                    |e| {
                        e.child(
                            self.button(ResumeNotices, "确认开启系统推送通知", false, cx)
                                .child("确认开启系统推送通知")
                                .a11y_disabled(false),
                        )
                    },
                )
        };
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
