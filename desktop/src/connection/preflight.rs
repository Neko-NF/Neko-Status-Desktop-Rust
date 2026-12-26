use super::*;
use device::preflight::Preflight;

impl Form {
    pub(crate) fn checking_device(&self) -> bool {
        matches!(self.stage, Step::Preflight(..) | Step::Saving(_))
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
            return self.checked_action(id, None, w, cx);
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
                self.checked_action(action, Some(verified), w, cx);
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
