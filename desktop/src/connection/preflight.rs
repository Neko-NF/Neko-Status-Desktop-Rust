use super::*;
use device::preflight::Preflight;

pub(super) struct PendingFile {
    check: preferences::FileCheck,
    verified: Option<device::preflight::Verified>,
    recipient: uuid::Uuid,
    form: Step,
}

impl Form {
    #[cfg(windows)]
    pub(crate) fn pause_share_consent(&mut self) -> bool {
        let form = match &self.stage {
            Step::Preflight(_, StartShare, form) => form.as_ref(),
            Step::CheckingFile(pending) => &pending.form,
            other => other,
        };
        if !matches!(form, Step::Consent { startup: false, .. }) {
            return false;
        }
        self.fail("已取消本次上报。");
        true
    }

    pub(crate) fn checking_file(&self) -> bool {
        matches!(self.stage, Step::CheckingFile(_))
    }

    pub(crate) fn checking_device(&self) -> bool {
        self.checking_file() || matches!(self.stage, Step::Preflight(..) | Step::Saving(_))
    }

    fn needs_check(&self, id: Intent) -> bool {
        match (&self.stage, id) {
            (Step::Checking(op, None, _), AcceptDevice) => op.ready(),
            (Step::Register(_), SubmitRegistration)
            | (Step::Secret { remaining: 0, .. }, Verify)
            | (
                Step::Consent {
                    startup: false,
                    base: true,
                    since: None,
                    ..
                },
                StartShare,
            ) => true,
            _ => false,
        }
    }
}

impl Desktop {
    pub(crate) fn connection_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.connect.checking_device() {
            if id == CancelDevice {
                self.cancel_device_check(w, cx);
            }
            return;
        }
        if !self.connect.needs_check(id) || self.host.borrow().preview() {
            return self.checked_action(id, None, None, w, cx);
        }
        if !self.device_window(w) {
            self.cancel_device_check(w, cx);
            return;
        }
        match &mut self.connect.stage {
            Step::Register(draft) => {
                if !draft.validate_all(w, cx) {
                    cx.notify();
                    return;
                }
            }
            Step::Secret { user, input, .. } => {
                let secret = input.read(cx).value();
                if let Err(reason) = validate_secret(user.is_some(), &secret) {
                    self.connect.error = Some(reason);
                    input.update(cx, |v, cx| v.focus(w, cx));
                    cx.notify();
                    return;
                }
            }
            _ => (),
        }
        match Preflight::begin(&self.host.borrow(), self.connect.epoch) {
            Ok(check) => {
                self.connect.error = None;
                let form = Box::new(std::mem::take(&mut self.connect.stage));
                self.connect.stage = Step::Preflight(check, id, form);
                self.keys[CancelDevice as usize].focus(w, cx);
            }
            Err(reason) => self.connect.error = Some(reason),
        }
        cx.notify();
    }

    pub(super) fn begin_share_check(
        &mut self,
        verified: Option<device::preflight::Verified>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.host.borrow().recipient().map(|(id, _)| id);
        let Some(recipient) = target.filter(|_| self.device_window(w)) else {
            self.cancel_device_check(w, cx);
            return;
        };
        let window = guard::Foreground::read(w);
        let epoch = self.connect.epoch;
        match self
            .profile
            .prepare_file(move || window.valid() && epoch == guard::generation())
        {
            Ok(check) => {
                let form = std::mem::take(&mut self.connect.stage);
                self.connect.stage = Step::CheckingFile(Box::new(PendingFile {
                    check,
                    verified,
                    recipient,
                    form,
                }));
                self.keys[CancelDevice as usize].focus(w, cx);
            }
            Err(reason) => self.connect.fail(reason),
        }
        cx.notify();
    }

    fn cancel_device_check(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.connect.abandon();
        if self.page == Page::Privacy && !self.ask_close {
            self.keys[Privacy as usize].focus(w, cx);
        }
        cx.notify();
    }

    fn device_window(&self, w: &Window) -> bool {
        self.page == Page::Privacy
            && !self.ask_close
            && !self.rehearse
            && w.is_visible()
            && w.is_window_active()
            && guard::monitor_ready()
            && self.connect.epoch == guard::generation()
            && guard::Foreground::read(w).valid()
    }

    pub(super) fn watch_save(
        &mut self,
        settlement: device::saving::Settlement,
        cx: &mut Context<Self>,
    ) {
        let host = self.host.clone();
        cx.spawn(async move |weak, cx| {
            while !settlement.done(&mut host.borrow_mut()) {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let _ = weak.update(cx, |desktop, cx| desktop.read_automatic(cx));
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
    }

    pub(super) fn poll_device(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.device_window(w) {
            self.cancel_device_check(w, cx);
            return;
        }
        if let Step::CheckingFile(pending) = &mut self.connect.stage {
            let epoch = self.connect.epoch;
            let current = {
                let host = self.host.borrow();
                !host.snapshot().active
                    && host
                        .recipient()
                        .is_some_and(|(id, _)| id == pending.recipient)
                    && pending
                        .verified
                        .as_ref()
                        .is_none_or(|v| v.current(&host, epoch))
            };
            let result = if current {
                let Some(result) = pending.check.poll(&mut self.profile) else {
                    return;
                };
                result
            } else {
                Err("未开始上报，请重新核对本机配对。")
            };
            let Step::CheckingFile(pending) = std::mem::take(&mut self.connect.stage) else {
                return;
            };
            match result {
                Ok(file) => {
                    self.connect.stage = pending.form;
                    self.checked_action(StartShare, pending.verified, Some(file), w, cx);
                }
                Err(reason) => {
                    self.connect.fail(reason);
                    self.keys[Privacy as usize].focus(w, cx);
                }
            }
            cx.notify();
            return;
        }
        if let Step::Saving(save) = &mut self.connect.stage {
            let active = || w.is_visible() && w.is_window_active() && guard::monitor_ready();
            let Some(result) = save.poll(&mut self.host.borrow_mut(), active) else {
                return;
            };
            self.connect.stage = Step::Closed;
            match result {
                Ok(()) => self.connect.animated = Some(Instant::now()),
                Err(why) => self.connect.storage_error(why),
            }
            self.keys[Privacy as usize].focus(w, cx);
            cx.notify();
            return;
        }
        let Step::Preflight(check, ..) = &self.connect.stage else {
            return;
        };
        let Some(result) = check.poll(&mut self.host.borrow_mut()) else {
            return;
        };
        let Step::Preflight(_, action, form) = std::mem::take(&mut self.connect.stage) else {
            return;
        };
        match result {
            Ok(verified) => {
                self.connect.stage = *form;
                self.checked_action(action, Some(verified), None, w, cx);
                cx.notify();
            }
            Err(reason) => {
                if self.host.borrow().state() == State::Locked {
                    self.read_automatic(cx);
                }
                self.connect.fail(reason);
                self.keys[Privacy as usize].focus(w, cx);
                cx.notify();
            }
        }
    }
}
