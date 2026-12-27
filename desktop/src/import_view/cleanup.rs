use super::*;
use preferences::{Cleanup, Profile, SettingsSource};

pub(super) struct Draft {
    source: SettingsSource,
    epoch: u64,
    opened: Instant,
    choice: Cleanup,
    preview: Option<Instant>,
}

impl Draft {
    pub(super) fn new(source: SettingsSource, epoch: u64) -> Self {
        Self {
            source,
            epoch,
            opened: Instant::now(),
            choice: Cleanup::default(),
            preview: None,
        }
    }

    pub(super) fn phase(&self) -> usize {
        if self.preview.is_some() { 7 } else { 6 }
    }

    pub(super) fn live(&self, profile: &Profile) -> bool {
        self.epoch == guard::generation()
            && self.opened.elapsed() < TIMEOUT
            && self.source.matches(profile)
    }

    pub(super) fn ready(&self) -> bool {
        self.preview
            .is_some_and(|since| since.elapsed() >= Duration::from_millis(600))
    }
}

impl Desktop {
    pub(super) fn cleanup_available(&self) -> bool {
        cfg!(windows)
            && self.persist
            && !self.rehearse
            && !flag("--demo")
            && !self.ask_close
            && !self.automatic.busy()
            && !self.host.borrow().preview()
            && !self.host.borrow().snapshot().active
            && !self.storage_unavailable()
            && !self.profile.saving()
            && !self.profile.preferences_pending()
            && !self.profile.rules_pending()
            && !self.save_failed
            && self.prefs == self.profile.prefs
            && self.interval == self.profile.interval
    }

    pub(super) fn cleanup_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.cleanup_available() || !guard::Foreground::read(w).valid() {
            self.expire_import("请在设置保存后重新打开清理选项。", w, cx);
            return;
        }
        if id == OpenCleanup && !self.transfer.busy() {
            self.start_cleanup(w, cx);
            return;
        }
        let Some(draft) = self.transfer.cleanup.as_mut() else {
            return;
        };
        if !draft.live(&self.profile) {
            self.expire_import(EXPIRED, w, cx);
            return;
        }
        if draft.preview.is_none() {
            let allowed = self.profile.cleanup_choices();
            let choice = &mut draft.choice;
            match id {
                CleanOrdinary if allowed.ordinary => choice.ordinary = !choice.ordinary,
                CleanHistory if allowed.history => choice.history = !choice.history,
                CleanUpdates if allowed.updates => choice.updates = !choice.updates,
                CleanNotices if allowed.notices => choice.notices = !choice.notices,
                PreviewCleanup if *choice != Cleanup::default() => {
                    draft.preview = Some(Instant::now());
                    self.keys[CancelImport as usize].focus(w, cx);
                }
                _ => return,
            }
        } else if id == EditCleanup {
            draft.preview = None;
            self.keys[CancelImport as usize].focus(w, cx);
        } else if id == ConfirmCleanup && draft.ready() {
            let Some(draft) = self.transfer.cleanup.take() else {
                return;
            };
            self.transfer.dismiss();
            let lifetime = (draft.epoch, draft.opened + TIMEOUT);
            let choice = draft.choice;
            if choice.updates {
                self.startup_updates.cancel();
            }
            #[cfg(windows)]
            if choice.notices {
                self.profile.set_notices_muted(true);
                resident::notifications::configure(false, false);
            }
            self.with_settings_edit(
                false,
                OpenCleanup,
                Some(lifetime),
                w,
                cx,
                move |profile, live| profile.cleanup_preferences(choice, &draft.source, live),
                move |s, result, w, cx| {
                    if let Err(reason) = result {
                        s.transfer.notice = Some(reason);
                        return;
                    }
                    #[cfg(windows)]
                    if choice.notices {
                        s.profile.set_notices_muted(false);
                        notice_view::sync(&s.profile);
                    }
                    s.sync_saved_settings(w, cx);
                    s.transfer.notice = Some(if choice.history {
                        "已清理所选偏好和导入前记录。排除名单和本机备份已保留。"
                    } else if choice.ordinary {
                        "已重置所选偏好。可从「本机备份」恢复之前备份的设置。"
                    } else {
                        "已关闭所选功能。其他偏好和本机备份已保留。"
                    });
                },
            );
        }
        cx.notify();
    }

    pub(super) fn cleanup_panel(&self, mut panel: Div, draft: &Draft, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let choice = draft.choice;
        let available = self.profile.cleanup_choices();
        let reviewing = draft.preview.is_some();
        let action = |id, name: &'static str| {
            self.button(id, name, false, cx)
                .child(name)
                .a11y_disabled(false)
        };
        panel = panel
            .child(bold(if reviewing { "确认清理范围" } else { "清理本机偏好" }, 18., p.text))
            .child(text(
                format!(
                    "保留全部 {} 项排除规则、上报与截图间隔、账号、设备配对和上报授权。旧版文件和本机备份不变。",
                    self.profile.rules.len()
                ),
                14.,
                p.quiet,
            ));
        if reviewing {
            if choice.ordinary {
                let before = self.prefs;
                let after = choice.apply(before);
                for (label, old, new) in [
                    ("主题模式", mode(before.mode), mode(after.mode)),
                    ("深色时间段", before.night.label(), after.night.label()),
                    ("主题色", accent(before.accent), accent(after.accent)),
                    (
                        "界面字体",
                        before.font.label().to_owned(),
                        after.font.label().to_owned(),
                    ),
                    (
                        "界面缩放",
                        format!("{}%", before.scale.percent()),
                        format!("{}%", after.scale.percent()),
                    ),
                    (
                        "概览布局",
                        before.layout.label().to_owned(),
                        after.layout.label().to_owned(),
                    ),
                    (
                        "启动时恢复上次页面",
                        before.reopen.label().to_owned(),
                        after.reopen.label().to_owned(),
                    ),
                    (
                        "关闭窗口时",
                        before.close.label().to_owned(),
                        after.close.label().to_owned(),
                    ),
                ] {
                    if old != new {
                        panel = panel.child(
                            row()
                                .w_full()
                                .flex_wrap()
                                .justify_between()
                                .gap(dp(8.))
                                .child(text(label, 14., p.quiet))
                                .child(bold(format!("{old}  →  {new}"), 14., p.text)),
                        );
                    }
                }
                if before.swatch.is_some() {
                    panel = panel.child(text("清除上次编辑的自定义主题色。", 14., p.text));
                }
                panel = panel.child(text("保留增强对比度和减少动态效果的选择。", 13., p.quiet));
            }
            if choice.history {
                panel = panel.child(text(
                    "清除导入前记录，以后无法再选择「还原导入前设置」。本机备份不含这条记录。",
                    14.,
                    p.warning,
                ));
            }
            if choice.updates {
                panel = panel.child(text("关闭自动检查更新，仍可手动检查。", 14., p.text));
            }
            if choice.notices {
                panel = panel.child(text(
                    "关闭 Neko 的系统推送通知，保留应用内提醒和勿扰偏好。",
                    14.,
                    p.text,
                ));
            }
            return panel.child(
                row()
                    .flex_wrap()
                    .gap(dp(8.))
                    .child(action(CancelImport, "取消"))
                    .child(action(EditCleanup, "重新选择"))
                    .when_else(
                        draft.ready(),
                        |e| e.child(action(ConfirmCleanup, "确认清理")),
                        |e| e.child(text("确认清理", 14., p.quiet).a11y_disabled(true)),
                    ),
            );
        }
        panel = panel.child(
            row()
                .flex_wrap()
                .justify_between()
                .gap(dp(8.))
                .child(text("想保留现在的偏好，可以先备份。", 14., p.quiet))
                .child(action(LocalBackups, "先去备份")),
        );
        for (id, label, description, empty, enabled, selected) in [
            (
                CleanOrdinary,
                "重置普通偏好",
                "重置主题、字体、缩放和布局，不再恢复上次页面。关闭窗口时每次询问。",
                "已重置",
                available.ordinary,
                choice.ordinary,
            ),
            (
                CleanHistory,
                "清除导入前记录",
                "保留当前设置，放弃还原到导入前的机会。",
                "无记录",
                available.history,
                choice.history,
            ),
            (
                CleanUpdates,
                "关闭自动检查更新",
                "只在你手动检查时获取更新。",
                "已关闭",
                available.updates,
                choice.updates,
            ),
            (
                CleanNotices,
                "关闭系统推送通知",
                "仅在 Neko 内提醒，勿扰模式不变。",
                "已关闭",
                available.notices,
                choice.notices,
            ),
        ] {
            panel = panel.child(
                col()
                    .w_full()
                    .gap(dp(4.))
                    .pt(dp(8.))
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(
                        row()
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .gap(dp(8.))
                            .child(bold(label, 14., p.text))
                            .when_else(
                                enabled,
                                |e| {
                                    e.child(
                                        self.button(id, label, selected, cx)
                                            .child(if selected { "已选择" } else { "选择" })
                                            .a11y_disabled(false),
                                    )
                                },
                                |e| e.child(text(empty, 13., p.quiet).a11y_disabled(true)),
                            ),
                    )
                    .child(text(description, 13., p.quiet)),
            );
        }
        panel.child(
            row()
                .flex_wrap()
                .gap(dp(8.))
                .child(action(CancelImport, "取消"))
                .when_else(
                    choice != Cleanup::default(),
                    |e| e.child(action(PreviewCleanup, "预览更改")),
                    |e| {
                        e.child(text(
                            if available == Cleanup::default() {
                                "没有需要清理的偏好"
                            } else {
                                "请选择要清理的偏好"
                            },
                            14.,
                            p.quiet,
                        ))
                    },
                ),
        )
    }
}
