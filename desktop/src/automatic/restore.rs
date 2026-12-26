use super::*;

impl Desktop {
    pub(crate) fn restore_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_visible()
            || !w.is_window_active()
            || self.ask_close
            || !matches!(self.page, Page::Overview | Page::Privacy)
            || self.connect.busy()
        {
            return;
        }
        let state = self.host.borrow().state();
        match (id, state) {
            (CancelRestore, State::Reading) => self.host.borrow_mut().cancel_restore(),
            (RetryRestore, State::ReadFailed(_)) => {
                self.host.borrow_mut().retry_restore();
                if self.host.borrow().state() == State::Reading {
                    self.watch_restore(w, cx);
                }
            }
            _ => return,
        }
        let target = if self.page == Page::Overview {
            Home
        } else {
            Privacy
        };
        self.keys[target as usize].focus(w, cx);
        cx.notify();
    }

    pub(crate) fn watch_restore(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(launch) = self.read_done() {
            self.finish_restore(launch, None, w, cx);
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let keep = weak.update_in(cx, |s, w, cx| {
                    if s.host.borrow().state() != State::Reading {
                        return false;
                    }
                    let Some(launch) = s.read_done() else {
                        return true;
                    };
                    let foreground = w.is_window_active() && w.is_visible();
                    s.finish_restore(launch && foreground, None, w, cx);
                    cx.notify();
                    false
                });
                if !keep.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_done(&self) -> Option<bool> {
        self.host.borrow_mut().poll_restore()
    }

    pub(crate) fn finish_restore(
        &mut self,
        launch: bool,
        checked: Option<(Ticket, Plan)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let launch = launch
            && self.page == Page::Overview
            && !self.ask_close
            && !self.connect.busy()
            && !self.picture.open()
            && !self.transfer.busy();
        if self.keys[CancelRestore as usize].is_focused(w) {
            let fallback = if self.page == Page::Overview {
                Home
            } else {
                Privacy
            };
            self.keys[fallback as usize].focus(w, cx);
        }
        if self.host.borrow().startup_close_unconfirmed
            || self.host.borrow().narrowing_startup()
            || self.host.borrow().scope_unconfirmed()
        {
            self.pending_page = None;
            if launch {
                self.page = Page::Privacy;
                self.keys[Privacy as usize].focus(w, cx);
            }
            self.read_automatic(cx);
            return;
        }
        let saved = self.host.borrow_mut().cold_start.take();
        let Some(cold) = saved else {
            if self.host.borrow().awaiting_pairing() {
                self.pending_page = None;
                return;
            }
            if launch {
                self.restore_page(w, cx);
                self.offer_welcome();
            } else if self.page == Page::Settings && !self.transfer.busy() && !self.ask_close {
                self.flush_page();
            }
            return;
        };
        self.pending_page = None;
        let launch = launch && !matches!(&cold, Ok(cold) if !cold.eligible);
        if launch {
            self.page = Page::Privacy;
            self.keys[Privacy as usize].focus(w, cx);
        }
        let checked = cold.and_then(|cold| {
            let Some((ticket, plan)) = checked else {
                return Err(if launch {
                    CHANGED
                } else {
                    "请重新读取并核对启动上报。"
                });
            };
            if ticket != cold.ticket || self.profile.rules_pending() {
                return Err(CHANGED);
            }
            Ok((cold, plan))
        });
        let (cold, plan) = match checked {
            Ok(pair) => pair,
            Err(reason) => {
                self.automatic.stored = Stored::Unknown(reason);
                self.automatic.end("本次未启动上报。", true);
                return;
            }
        };
        self.automatic.stored = Stored::On(cold.ticket.clone(), plan);
        if !launch {
            self.automatic
                .end("本次未启动上报。下次启动时仍会倒计时。", false);
            return;
        }
        if !cold.fresh() || !self.tray || !guard::monitor_ready() {
            self.automatic
                .end("本次未启动上报。请核对托盘和设备状态。", true);
            return;
        }
        self.automatic.phase = Phase::Countdown(Pending {
            cold,
            plan,
            visible: Default::default(),
            counter: None,
            preflight: None,
            left: 15,
        });
        self.keys[CancelStartup as usize].focus(w, cx);
        self.watch_automatic(w, cx);
    }
}
