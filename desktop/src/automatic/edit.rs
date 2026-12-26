//! The worker can disable a stored startup choice. Only the original
//! foreground view can apply the submitted settings, with the gate held.
use super::*;
use device::preflight::SettingsCheck;

type Permission<'a> = Result<&'a dyn Fn() -> bool, &'static str>;
type Finish = dyn FnOnce(&mut Desktop, Permission<'_>, &mut Window, &mut Context<Desktop>);

pub(super) struct PendingEdit {
    check: SettingsCheck,
    page: Page,
    focus: Intent,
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
        finish: impl FnOnce(&mut Self, Permission<'_>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.automatic.busy() || self.ask_close || !w.is_window_active() || !w.is_visible() {
            return;
        }
        if !changed || !self.persist || self.host.borrow().preview() {
            finish(self, Ok(&|| true), w, cx);
            cx.notify();
            return;
        }
        let check = SettingsCheck::begin(
            &self.host.borrow(),
            guard::Foreground::read(w),
            self.automatic.ticket(),
            source,
        );
        let check = match check {
            Ok(check) => check,
            Err(reason) => {
                finish(self, Err(reason), w, cx);
                cx.notify();
                return;
            }
        };
        self.host.borrow_mut().unconfirmed_close();
        self.automatic.edit = Some(PendingEdit {
            check,
            page: self.page,
            focus,
            finish: Box::new(finish),
        });
        self.automatic.task = Some(cx.spawn_in(w, async move |weak, cx| {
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

    pub(crate) fn dismiss_settings_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.automatic.editing() {
            return false;
        }
        self.cancel_automatic();
        let destination = if self.page == Page::Settings {
            Settings
        } else {
            Privacy
        };
        self.keys[destination as usize].focus(w, cx);
        cx.notify();
        true
    }

    fn poll_settings_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.automatic.edit.as_ref() else {
            return false;
        };
        if self.page != edit.page || self.ask_close || !w.is_window_active() || !w.is_visible() {
            self.dismiss_settings_edit(w, cx);
            return false;
        }
        let Some(result) = edit.check.poll(&self.host.borrow()) else {
            return true;
        };
        let Some(edit) = self.automatic.edit.take() else {
            return false;
        };
        self.keys[edit.focus as usize].focus(w, cx);
        match result {
            Ok(_gate) => {
                self.host.borrow_mut().cleared_startup();
                self.automatic.note = self
                    .automatic
                    .configured()
                    .then_some(("启动上报已关闭。核对本机设置后可重新授权。", false));
                if edit.page == Page::Settings && self.automatic.configured() {
                    self.transfer.startup_note = Some("启动上报已关闭。需要时请重新授权。");
                }
                self.automatic.stored = Stored::Off;
                (edit.finish)(self, Ok(&|| edit.check.live()), w, cx);
            }
            Err(reason) => {
                if edit.page == Page::Settings {
                    self.transfer.startup_note = Some("请在「上报与隐私」中核对启动授权。");
                }
                self.automatic.stored = Stored::Unknown(reason);
                self.automatic.note = None;
                (edit.finish)(self, Err(reason), w, cx);
            }
        }
        cx.notify();
        false
    }

    pub(crate) fn editing_settings(&self, body: Div, cx: &Context<Self>) -> Div {
        body.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(dp(12.))
                .child(text("正在核对启动上报…", 14., self.ink.text))
                .child(
                    self.button(CancelStartup, "取消保存", false, cx)
                        .child("取消保存")
                        .a11y_disabled(false),
                ),
        )
    }
}
