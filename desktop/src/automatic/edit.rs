//! Keep consent and the final action in the original window. Disk workers
//! receive a settings snapshot and a one-use handoff, never a GPUI object.
use super::*;
use device::preflight::SettingsCheck;
use preferences::{Profile, Saving};
use std::time::SystemTime;

type Result = std::result::Result<(), &'static str>;
type Work = dyn FnOnce(&mut Profile, &dyn Fn() -> bool) -> Result + Send;
type Finish = dyn FnOnce(&mut Desktop, Result, &mut Window, &mut Context<Desktop>);

#[derive(Clone, Copy)]
struct Lease {
    window: guard::Foreground,
    preview: bool,
    epoch: u64,
    deadline: Instant,
    wall: SystemTime,
}

impl Lease {
    fn live(self) -> bool {
        (self.preview || self.window.valid())
            && self.epoch == guard::generation()
            && Instant::now() < self.deadline
            && self
                .wall
                .elapsed()
                .is_ok_and(|t| t < Duration::from_secs(8))
    }
}

struct CheckRequest {
    ticket: Option<Ticket>,
}

pub(super) struct PendingEdit {
    wait_for_preferences: bool,
    request: Option<CheckRequest>,
    check: Option<SettingsCheck>,
    lease: Lease,
    page: Page,
    focus: Intent,
    work: Option<Box<Work>>,
    writing: Option<Saving>,
    confirming: bool,
    finish: Box<Finish>,
}

impl Panel {
    pub(crate) fn editing(&self) -> bool {
        self.edit.is_some()
    }
}

impl Desktop {
    pub(crate) fn with_settings_edit(
        &mut self,
        changed: bool,
        focus: Intent,
        source: Option<(u64, Instant)>,
        w: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut Profile, &dyn Fn() -> bool) -> Result + Send + 'static,
        finish: impl FnOnce(&mut Self, Result, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.automatic.busy() || self.ask_close || !w.is_window_active() || !w.is_visible() {
            return;
        }
        if !self.persist {
            finish(self, Ok(()), w, cx);
            cx.notify();
            return;
        }
        let finish = move |s: &mut Self, result: Result, w: &mut Window, cx: &mut Context<Self>| {
            s.save_result = Some(result.is_ok());
            finish(s, result, w, cx);
        };
        if self.profile.saving() {
            finish(self, Err("正在核对上次保存，请稍后再试。"), w, cx);
            cx.notify();
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        let lease = Lease {
            window: guard::Foreground::read(w),
            preview: self.host.borrow().preview(),
            epoch: source.map_or_else(guard::generation, |s| s.0),
            deadline: source.map_or(deadline, |s| s.1.min(deadline)),
            wall: SystemTime::now(),
        };
        let wait_for_preferences = self.profile.preferences_pending();
        if wait_for_preferences {
            self.host.borrow().revisions.expedite();
        }
        let request = (changed && !lease.preview).then(|| CheckRequest {
            ticket: self.automatic.ticket(),
        });
        self.automatic.edit = Some(PendingEdit {
            wait_for_preferences,
            request,
            check: None,
            lease,
            page: self.page,
            focus,
            work: Some(Box::new(work)),
            writing: None,
            confirming: false,
            finish: Box::new(finish),
        });
        self.automatic.edit_task = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| s.poll_settings_edit(w, cx))
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
        self.keys[CancelStartup as usize].focus(w, cx);
        cx.notify();
    }

    pub(super) fn cancel_edit(&mut self) -> bool {
        let Some(edit) = self.automatic.edit.take() else {
            return false;
        };
        self.automatic.edit_task = None;
        match edit.writing {
            Some(ref save) => {
                let message = if save.cancel() {
                    "已取消保存。"
                } else {
                    "保存已提交，正在核对结果。"
                };
                self.save_notice = Some(message);
            }
            None if edit.check.is_some() => {
                if self.page == Page::Settings {
                    self.transfer.startup_note =
                        Some("已取消保存。请在「上报与隐私」中核对启动上报是否已关闭。");
                }
                self.automatic.note = None;
                self.automatic.stored = Stored::Unknown("已取消保存。请核对启动上报是否已关闭。");
            }
            None => self.save_notice = Some("已取消保存。"),
        }
        if edit.page == Page::Notices {
            self.save_notice = Some(if edit.writing.as_ref().is_some_and(Saving::committed) {
                "通知偏好已提交，本次仍静音。请核对保存结果。"
            } else {
                "已停止保存通知偏好，本次仍静音。"
            });
        }
        self.connect.abandon();
        true
    }

    pub(crate) fn dismiss_settings_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.cancel_edit() {
            return false;
        }
        let destination = match self.page {
            Page::Settings => Settings,
            Page::Updates => AutoUpdates,
            Page::Notices => Notices,
            _ => Privacy,
        };
        self.keys[destination as usize].focus(w, cx);
        cx.notify();
        true
    }

    fn poll_settings_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.automatic.edit.as_mut() else {
            return false;
        };
        if self.page != edit.page || self.ask_close || !w.is_window_active() || !w.is_visible() {
            self.dismiss_settings_edit(w, cx);
            return false;
        }
        if let Some(save) = &edit.writing {
            if !edit.lease.live()
                || (!matches!(edit.focus, AutoUpdates | Notices)
                    && self.host.borrow().snapshot().active)
                || edit
                    .check
                    .as_ref()
                    .is_some_and(|c| !c.current(&self.host.borrow()))
            {
                self.dismiss_settings_edit(w, cx);
                return false;
            }
            let Some(result) = save.poll(&mut self.profile) else {
                if !edit.confirming && save.committed() {
                    edit.confirming = true;
                    cx.notify();
                }
                return true;
            };
            let edit = self.automatic.edit.take().unwrap();
            self.keys[edit.focus as usize].focus(w, cx);
            (edit.finish)(self, result, w, cx);
            cx.notify();
            return false;
        }

        if edit.wait_for_preferences {
            if !edit.lease.live() {
                self.dismiss_settings_edit(w, cx);
                return false;
            }
            if self.profile.preferences_pending() {
                return true;
            }
            if self.save_failed || !self.profile.available() {
                let edit = self.automatic.edit.take().unwrap();
                self.keys[edit.focus as usize].focus(w, cx);
                (edit.finish)(self, Err("偏好保存失败，请核对本机设置后重试。"), w, cx);
                cx.notify();
                return false;
            }
            edit.wait_for_preferences = false;
            cx.notify();
        }
        if let Some(request) = edit.request.take() {
            let result = SettingsCheck::begin(
                &self.host.borrow(),
                edit.lease.window,
                request.ticket,
                Some((edit.lease.epoch, edit.lease.deadline)),
            );
            match result {
                Ok(check) => {
                    edit.check = Some(check);
                    self.automatic.task = None;
                    self.host.borrow_mut().unconfirmed_close();
                }
                Err(reason) => {
                    let edit = self.automatic.edit.take().unwrap();
                    self.keys[edit.focus as usize].focus(w, cx);
                    (edit.finish)(self, Err(reason), w, cx);
                    cx.notify();
                    return false;
                }
            }
        }
        let gate = match &edit.check {
            Some(check) => {
                let Some(result) = check.poll(&self.host.borrow()) else {
                    return true;
                };
                result.map(Some)
            }
            None => Ok(None),
        };
        let mut edit = self.automatic.edit.take().unwrap();
        let gate = match gate {
            Ok(gate) => gate,
            Err(reason) => {
                if edit.page == Page::Settings {
                    self.transfer.startup_note = Some("请在「上报与隐私」中核对启动授权。");
                }
                self.automatic.stored = Stored::Unknown(reason);
                self.automatic.note = None;
                self.keys[edit.focus as usize].focus(w, cx);
                (edit.finish)(self, Err(reason), w, cx);
                cx.notify();
                return false;
            }
        };
        if gate.is_some() {
            self.host.borrow_mut().cleared_startup();
            self.automatic.note = self
                .automatic
                .configured()
                .then_some(("启动上报已关闭。核对本机设置后可重新授权。", false));
            if edit.page == Page::Settings && self.automatic.configured() {
                self.transfer.startup_note = Some("启动上报已关闭。需要时请重新授权。");
            }
            self.automatic.stored = Stored::Off;
        }
        let work = edit.work.take().unwrap();
        let lease = edit.lease;
        let writing = self.profile.save_in_background(
            move || lease.live(),
            move |profile, live| {
                let _gate = gate;
                work(profile, live)
            },
        );
        cx.notify();
        match writing {
            Ok(writing) => {
                edit.writing = Some(writing);
                self.automatic.edit = Some(edit);
                true
            }
            Err(reason) => {
                self.keys[edit.focus as usize].focus(w, cx);
                (edit.finish)(self, Err(reason), w, cx);
                false
            }
        }
    }

    pub(crate) fn editing_settings(&self, body: Div, cx: &Context<Self>) -> Div {
        let (message, button) = match self
            .automatic
            .edit
            .as_ref()
            .and_then(|e| e.writing.as_ref())
        {
            Some(save) if self.page == Page::Notices && save.committed() => {
                ("正在核对通知偏好，系统通知仍静音…", "停止等待")
            }
            _ if self.page == Page::Notices => ("正在保存通知偏好，系统通知仍静音…", "取消保存"),
            Some(save) if save.committed() => ("正在核对保存结果…", "停止等待"),
            Some(_) => ("正在保存设置…", "取消保存"),
            None if self.profile.preferences_pending() => ("正在保存偏好…", "取消保存"),
            None if self
                .automatic
                .edit
                .as_ref()
                .is_some_and(|edit| edit.focus == OpenCleanup) =>
            {
                ("正在准备清理…", "取消保存")
            }
            None if self.page == Page::Updates => ("正在保存设置…", "取消保存"),
            None => ("正在核对启动上报…", "取消保存"),
        };
        body.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(dp(12.))
                .child(
                    gpui_kit::component::live_region::LiveRegion::new("save-progress", message)
                        .text_size(dp(14.))
                        .line_height(dp(20.))
                        .text_color(rgb(self.ink.text)),
                )
                .child(
                    self.button(CancelStartup, button, false, cx)
                        .child(button)
                        .a11y_disabled(false),
                ),
        )
    }

    pub(crate) fn recover_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.recovering.is_some()
            || self.automatic.editing()
            || self.connect.checking_file()
            || self.picture.preparing()
            || !self.profile.saving()
        {
            return;
        }
        self.recovering = Some(cx.spawn_in(w, async move |weak, cx| {
            let read = loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let Ok(read) = weak.update_in(cx, |s, _, _| s.profile.recovery()) else {
                    return;
                };
                if let Some(read) = read {
                    break read;
                }
            };
            let result = cx.background_executor().spawn(async move { read() }).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.recovering = None;
                if let Some(message) = result.apply(&mut s.profile) {
                    s.save_notice = Some(message);
                    if s.profile.available() {
                        s.sync_saved_settings(w, cx);
                    }
                    #[cfg(windows)]
                    {
                        if !s.profile.available() {
                            s.host.borrow_mut().pause();
                        } else if s.profile.notices_muted()
                            && s.profile.prefs.notifications.allowed()
                        {
                            s.save_notice = Some("本次仍静音，请在「本机提醒」核对通知偏好。");
                        }
                        notice_view::sync(&s.profile);
                    }
                    cx.notify();
                }
            });
        }));
    }
}
