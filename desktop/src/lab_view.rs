//! The optional loopback rehearsal is visibly separate from local measurements.
use super::*;
use pairing::Status;

impl Desktop {
    pub(super) fn pairing_text(&self) -> &'static str {
        if !self.rehearse {
            return match self.host.borrow().state() {
                device::State::Reading => "正在读取配对",
                device::State::ReadFailed(_) => "配对待核对",
                device::State::Local => "未配对",
                device::State::Locked => "凭据待核对",
                device::State::Removing => "移除中",
                device::State::RemovalFailed => "移除未确认",
                device::State::Paired { .. } if self.fixed.is_some() => "已模拟配对",
                device::State::Paired { remembered: true } => "已记住",
                device::State::Paired { remembered: false } => "仅本次运行",
            };
        }
        if self.lab.status() == Status::Paired {
            "已模拟配对"
        } else {
            "未配对"
        }
    }
    fn pending(&self) -> bool {
        matches!(self.lab.status(), Status::Checking | Status::Candidate)
    }
    pub(super) fn leave_lab(&mut self, cx: &mut Context<Self>) {
        self.leave_forms(false, cx);
    }
    pub(super) fn leave_forms(&mut self, keep_rules: bool, cx: &mut Context<Self>) {
        #[cfg(windows)]
        self.stop_startup_edit();
        if self.page == Page::Health {
            self.health = Default::default();
            cx.notify();
        }
        if self.automatic.busy() {
            self.cancel_automatic();
            cx.notify();
        }
        if self.page == Page::Account {
            self.close_account(cx);
        }
        if self.transfer.busy() {
            self.transfer.dismiss();
            cx.notify();
        }
        if !keep_rules && (self.connect.busy() || self.connect.has_paired_test()) {
            self.connect.abandon();
            cx.notify();
        }
        if self.pending() {
            self.lab.cancel();
            self.wait = None;
            cx.notify();
        }
    }
    pub(super) fn pair_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.rehearse || self.page != Page::Privacy || !w.is_window_active() || !w.is_visible()
        {
            return;
        }
        match id {
            Start if !self.pending() && self.lab.status() != Status::Paired => {
                self.candidate_seen = None;
                self.lab.start();
                self.wait = Some(cx.spawn(async move |weak, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        if !weak
                            .update(cx, |s, cx| {
                                if s.lab.poll() {
                                    s.candidate_seen =
                                        (s.lab.status() == Status::Candidate).then(Instant::now);
                                    cx.notify();
                                } else if s.candidate_seen.is_some_and(|seen| {
                                    seen.elapsed() >= Duration::from_millis(600)
                                }) {
                                    s.candidate_seen = None;
                                    cx.notify();
                                }
                                s.pending()
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                }));
            }
            Confirm if self.lab.status() == Status::Candidate && self.candidate_seen.is_none() => {
                self.lab.confirm()
            }
            Cancel if self.pending() => self.leave_lab(cx),
            Forget if self.lab.status() == Status::Paired => self.lab.cancel(),
            _ => return,
        }
        self.keys[Back as usize].focus(w, cx);
        cx.notify();
    }
    pub(super) fn pairing_panel(&self, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let status = self.lab.status();
        let message = match status {
            Status::Local => "仅在本机生成测试身份，通过临时回环服务演练登录、换钥和注销。",
            Status::Checking => "正在核对本机服务…",
            Status::Candidate => "已换取模拟密钥。请在 20 秒内核对来源并确认。离开将取消。",
            Status::Expired => "确认已过期。模拟密钥已丢弃，可以重新开始。",
            Status::Failed => "本机演练未能完成。未配对，可重试。",
            Status::Paired => "已模拟配对，未上报。仅本次运行有效，退出后清除。",
        };
        let action = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .when(!matches!(id, Start | Confirm), |e| e.bg(rgb(p.surface)))
                .child(label)
        };
        let mut buttons = row().gap(dp(12.)).h(dp(36.));
        match status {
            Status::Paired => {
                buttons = buttons.child(action(Forget, "解除模拟配对").a11y_disabled(false))
            }
            Status::Checking | Status::Candidate => {
                buttons = buttons.child(
                    action(Cancel, "取消")
                        .w(dp(108.))
                        .justify_center()
                        .a11y_disabled(false),
                );
                if status == Status::Candidate && self.candidate_seen.is_none() {
                    buttons = buttons.child(action(Confirm, "确认模拟配对").a11y_disabled(false));
                }
            }
            _ => {
                buttons = buttons.child(
                    action(Start, "开始本机演练")
                        .w(dp(108.))
                        .justify_center()
                        .px(dp(5.))
                        .a11y_disabled(false),
                )
            }
        }
        col()
            .w_full()
            .gap(dp(10.))
            .p(dp(16.))
            .rounded(dp(12.))
            .bg(rgb(p.banner))
            .child(bold("配对演练 · 合成身份", 16., p.text))
            .child(text(message, 14., p.text))
            .child(text(
                self.lab
                    .origin()
                    .unwrap_or_else(|| "127.0.0.1 · 本进程随机端口".to_owned()),
                13.,
                p.quiet,
            ))
            .child(buttons)
    }
}
