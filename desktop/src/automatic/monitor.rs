use super::*;

impl Desktop {
    pub(super) fn watch_automatic(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.automatic.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let mut enabled = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let keep = weak.update_in(cx, |s, w, cx| s.automatic_tick(&mut enabled, w, cx));
                if !keep.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    fn automatic_tick(
        &mut self,
        enabled: &mut bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.automatic.busy() {
            return false;
        }
        let previous = self.automatic.scroll_step();
        let changed = self.poll_automatic(w, cx);
        let phase = self.automatic.scroll_step();
        if previous != phase {
            let focus = if self.automatic.busy() {
                CancelStartup
            } else if self.host.borrow().snapshot().active {
                Pause
            } else {
                Privacy
            };
            self.keys[focus as usize].focus(w, cx);
        }
        let ready = matches!(&self.automatic.phase,
            Phase::Confirm(_, _, Some(at)) if at.elapsed() >= Duration::from_millis(800));
        if changed || previous != phase || ready != *enabled {
            *enabled = ready;
            cx.notify();
        }
        self.automatic.busy()
    }

    fn poll_automatic(&mut self, w: &Window, cx: &mut Context<Self>) -> bool {
        let window = guard::Foreground::read(w);
        let visible = w.is_visible()
            && w.is_window_active()
            && privacy::manual::trigger::preview_allowed(window);
        if self.page != Page::Privacy
            || self.ask_close
            || !self.tray
            || !guard::monitor_ready()
            || self.host.borrow().snapshot().active
        {
            self.cancel_automatic();
            return true;
        }
        match &mut self.automatic.phase {
            Phase::Idle => false,
            Phase::Countdown(pending) => {
                if pending.cold.epoch != guard::generation() {
                    self.automatic.end("桌面已切换。本次未启动上报。", true);
                    return true;
                }
                let area = pending
                    .visible
                    .get()
                    .filter(|a| visible && guard::screen_on() && a.fits(window));
                let shown = area.is_some();
                if pending.counter.is_none() {
                    if !pending.cold.fresh() {
                        self.automatic.end(
                            if shown {
                                "启动等待超时。本次未启动上报。"
                            } else {
                                "未能完整显示倒计时。本次未启动上报。"
                            },
                            true,
                        );
                        return true;
                    }
                    if !shown {
                        return false;
                    }
                    pending.counter = Some(Countdown::new());
                    return true;
                }
                if pending.preflight.is_none() {
                    let Some(left) = pending.counter.as_mut().and_then(|timer| timer.tick(shown))
                    else {
                        self.automatic.end(
                            if shown {
                                "倒计时中断。本次未启动上报。"
                            } else {
                                "未能完整显示倒计时。本次未启动上报。"
                            },
                            true,
                        );
                        return true;
                    };
                    if left != 0 {
                        return std::mem::replace(&mut pending.left, left) != left;
                    }
                    let check = device::preflight::Preflight::begin_with_ticket(
                        &self.host.borrow(),
                        pending.cold.epoch,
                        Some(&pending.cold.ticket),
                    );
                    match check {
                        Ok(check) => {
                            pending.preflight = Some(check);
                            pending.left = 0;
                        }
                        Err(reason) => self.automatic.end(reason, true),
                    }
                    return true;
                }
                if !pending.counter.as_mut().is_some_and(Countdown::confirming) {
                    self.read_automatic(cx);
                    self.automatic.end("授权核对中断。本次未启动上报。", true);
                    return true;
                }
                let Some(area) = area else {
                    self.automatic
                        .end("未能完整显示倒计时。本次未启动上报。", true);
                    return true;
                };
                let reply = pending
                    .preflight
                    .as_ref()
                    .and_then(|check| check.poll(&mut self.host.borrow_mut()));
                let verified = match reply {
                    Some(Ok(permit)) => permit,
                    Some(Err(reason)) => {
                        self.read_automatic(cx);
                        self.automatic.end(reason, true);
                        return true;
                    }
                    None => return false,
                };
                let plan = pending.plan;
                let consent = sharing::Consent {
                    startup: Some((pending.cold.ticket.clone(), area)),
                    epoch: pending.cold.epoch,
                    window,
                    scope: plan.scope,
                    minutes: plan.minutes,
                    screen_interval: self
                        .profile
                        .prefs
                        .screenshot
                        .interval()
                        .filter(|_| plan.scope.screen),
                };
                if self
                    .host
                    .borrow_mut()
                    .start(consent, &self.profile, Some(verified))
                {
                    self.automatic.phase = Phase::Idle;
                    self.automatic.note = None;
                    self.retry_motion = None;
                    self.history_open = false;
                    Self::observe_reports(w, cx);
                } else {
                    self.read_automatic(cx);
                    self.automatic
                        .end("未能启动上报。请核对配对和本机设置。", true);
                }
                true
            }
            _ if !visible => {
                self.cancel_automatic();
                true
            }
            Phase::Saving(save) => {
                let Some(area) = self.automatic.visible.get() else {
                    self.cancel_automatic();
                    return true;
                };
                let Some(result) = save.poll(&self.host.borrow(), &self.profile, window, area)
                else {
                    return false;
                };
                match result {
                    Ok(ticket) => {
                        self.host.borrow_mut().startup_close_unconfirmed = false;
                        self.automatic.stored = Stored::On(ticket, save.plan);
                        self.automatic
                            .end("已记住。下次启动上报前有 15 秒可以取消。", false);
                    }
                    Err(reason) => {
                        if save.retract_failed {
                            self.host.borrow_mut().startup_close_unconfirmed = true;
                        }
                        self.automatic.stored = Stored::Unknown(reason);
                        self.automatic.end(reason, true);
                    }
                }
                true
            }
            Phase::Checking(check, scope, minutes) => {
                let Some(result) = check.poll() else {
                    return false;
                };
                let plan = match result {
                    Ok(device_id) => Plan {
                        device_id,
                        scope: *scope,
                        minutes: *minutes,
                    },
                    Err(reason) => {
                        self.read_automatic(cx);
                        self.automatic.end(reason, true);
                        return true;
                    }
                };
                let Phase::Checking(check, _, _) = std::mem::take(&mut self.automatic.phase) else {
                    return false;
                };
                self.automatic.visible.set(None);
                self.automatic.phase = Phase::Confirm(check, plan, None);
                true
            }
            Phase::Confirm(check, _, shown) => {
                if !check.live() {
                    self.automatic.end("确认已过期。未记住授权。", true);
                    return true;
                }
                let complete = self
                    .automatic
                    .visible
                    .get()
                    .is_some_and(|area| guard::screen_on() && area.fits(window));
                match (*shown, complete) {
                    (None, true) => *shown = Some(Instant::now()),
                    (Some(_), false) => {
                        self.automatic
                            .end("授权内容未完整显示。本次未记住授权。", true);
                    }
                    _ => return false,
                }
                true
            }
        }
    }
}
