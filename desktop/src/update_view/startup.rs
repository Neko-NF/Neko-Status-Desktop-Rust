use super::*;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

#[derive(Default)]
pub(crate) struct Startup {
    attempted: bool,
    task: Option<Task<()>>,
    reserving: Option<Arc<AtomicBool>>,
    panel: Panel,
}

impl Startup {
    pub(crate) fn checking(&self) -> bool {
        self.panel.checking()
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(live) = self.reserving.take() {
            live.store(false, Ordering::Release);
        }
        self.task = None;
        self.panel.cancel();
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Desktop {
    fn can_check_on_startup(&self, w: &Window) -> bool {
        self.page == Page::Overview
            && !self.ask_close
            && !self.opening.visible()
            && !self.welcome
            && !self.automatic.busy()
            && !self.picture.open()
            && !self.transfer.busy()
            && !self.connect.busy()
            && !self.profile.preferences_pending()
            && self.profile.auto_updates
            && self.profile.available()
            && !self.save_failed
            && self.updates_enabled()
            && self.host.borrow().state() != device::State::Reading
            && self.host.borrow().cold_start.is_none()
            && guard::monitor_ready()
            && w.is_window_active()
            && w.is_visible()
    }

    pub(super) fn sync_startup_updates(&mut self, w: &Window, cx: &mut Context<Self>) {
        if !self.can_check_on_startup(w) {
            if self.startup_updates.task.is_some() {
                self.startup_updates.cancel();
            }
            return;
        }
        if self.startup_updates.attempted {
            return;
        }
        self.startup_updates.attempted = true;
        let live = Arc::new(AtomicBool::new(true));
        self.startup_updates.reserving = Some(live.clone());
        let epoch = guard::generation();
        let started = SystemTime::now();
        let window = guard::Foreground::read(w);
        self.startup_updates.task = Some(cx.spawn_in(w, async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let current = move || {
                epoch == guard::generation()
                    && started
                        .elapsed()
                        .is_ok_and(|age| age < Duration::from_secs(20))
            };
            let Ok(Some(source)) = weak.update_in(cx, |s, w, _| {
                (s.can_check_on_startup(w) && current() && update::remaining() == 0)
                    .then(|| s.profile.settings_source())
            }) else {
                return;
            };
            let reserved = cx
                .background_executor()
                .spawn(async move {
                    source.reserve_update_check(|| {
                        live.load(Ordering::Acquire) && current() && window.valid()
                    })
                })
                .await;
            let running = weak.update_in(cx, |s, w, cx| {
                s.startup_updates.reserving = None;
                if !s.can_check_on_startup(w) || !current() {
                    return false;
                }
                let panel = &mut s.startup_updates.panel;
                match reserved {
                    Ok(true) => panel.start(Step::Check, window),
                    Ok(false) => return false,
                    Err(_) => panel.complete(Reply::Checked(Err(Failure::Storage))),
                }
                cx.notify();
                panel.checking()
            });
            if !running.unwrap_or(false) {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep = weak.update_in(cx, |s, w, cx| {
                    if !s.can_check_on_startup(w) || epoch != guard::generation() {
                        s.startup_updates.panel.cancel();
                    } else {
                        s.startup_updates.panel.poll();
                    }
                    if s.startup_updates.checking() {
                        return true;
                    }
                    if s.keys[CancelAutoCheck as usize].is_focused(w) {
                        s.keys[Home as usize].focus(w, cx);
                    }
                    cx.notify();
                    false
                });
                if !keep.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    pub(crate) fn cancel_startup_check(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Overview && self.startup_updates.checking() {
            self.startup_updates.cancel();
            self.keys[Home as usize].focus(w, cx);
            cx.notify();
        }
    }

    pub(crate) fn can_enter_updates(&self) -> bool {
        !self.transfer.busy()
            && (self.page == Page::Settings
                || (self.page == Page::Overview && self.startup_updates.panel.offer().is_some()))
    }

    pub(crate) fn use_startup_result(&mut self) {
        self.startup_updates.attempted = true;
        self.startup_updates.cancel();
        self.updates = std::mem::take(&mut self.startup_updates.panel);
        self.updates.seconds = update::remaining();
    }

    pub(crate) fn startup_update_banner(&self, cx: &Context<Self>) -> Option<Div> {
        if self.page != Page::Overview || self.welcome || self.automatic.busy() {
            return None;
        }
        let (id, label, message) = if self.startup_updates.checking() {
            (CancelAutoCheck, "取消检查", "正在检查更新…".to_owned())
        } else {
            let offer = self.startup_updates.panel.offer()?;
            (
                UpdateCenter,
                "查看更新",
                format!("发现新版本 {}", offer.version()),
            )
        };
        let p = self.ink;
        Some(
            row()
                .w_full()
                .h(dp(44.))
                .flex_none()
                .justify_center()
                .gap(dp(12.))
                .bg(rgb(p.surface))
                .child(
                    LiveRegion::new("automatic-update", message)
                        .text_size(dp(14.))
                        .text_color(rgb(p.text)),
                )
                .child(
                    self.button(id, label, false, cx)
                        .child(text(label, 14., p.accent))
                        .a11y_disabled(false),
                ),
        )
    }

    fn update_choice_blocked(&self) -> Option<&'static str> {
        if self.updates.checking() {
            Some("结束检查或下载后可更改")
        } else if self.profile.saving() {
            Some("正在保存设置…")
        } else if !self.profile.available() || self.save_failed {
            Some("请先核对本机设置")
        } else {
            None
        }
    }

    pub(super) fn change_auto_updates(
        &mut self,
        enabled: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if enabled == self.profile.auto_updates || self.update_choice_blocked().is_some() {
            return;
        }
        self.with_settings_edit(
            false,
            AutoUpdates,
            None,
            w,
            cx,
            move |profile, live| profile.save_update_choice(enabled, live),
            |s, result, _, _| {
                s.save_notice = result.err();
            },
        );
    }

    pub(super) fn auto_updates_control(&self, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let (id, state, action, name) = if self.profile.auto_updates {
            (DisableAutoUpdates, "已开启", "关闭", "关闭自动检查更新")
        } else {
            (AutoUpdates, "已关闭", "开启", "开启自动检查更新")
        };
        let state = if self.profile.available() {
            state
        } else {
            "暂不可用"
        };
        let controls = row().flex_wrap().justify_between().gap(dp(8.)).child(
            row()
                .gap(dp(8.))
                .child(bold("自动检查更新", 15., p.text))
                .child(text(state, 13., p.quiet)),
        );
        let controls = match self.update_choice_blocked() {
            Some(reason) => controls.child(text(reason, 13., p.quiet).a11y_disabled(true)),
            None => controls.child(
                self.button(id, name, false, cx)
                    .child(action)
                    .a11y_disabled(false),
            ),
        };
        col().gap(dp(4.)).child(controls).child(text(
            "启动后仅在概览页处于前台时检查 GitHub 稳定版。每 24 小时最多一次，不自动下载。",
            13.,
            p.quiet,
        ))
    }
}
