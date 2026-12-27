use super::*;
use crate::{account::alerts::Phase, protocol::account::alerts::Failure};

pub(super) struct Consent {
    site: String,
    uid: i32,
    revision: u64,
    opened: Instant,
}

impl Consent {
    pub(super) fn ready(&self, who: &account::Identity<'_>) -> bool {
        self.site == who.site
            && self.uid == who.uid
            && self.revision == who.revision
            && who
                .expires
                .is_some_and(|until| until > account::now().saturating_add(30))
            && (Duration::from_millis(900)..Duration::from_secs(60))
                .contains(&self.opened.elapsed())
    }
}

impl Desktop {
    #[cfg(windows)]
    pub(crate) fn open_alert(&mut self, tag: uuid::Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if self.ask_close
            || self.account_preview()
            || !w.is_visible()
            || !w.is_window_active()
            || !guard::Foreground::read(w).valid()
            || !self.host.borrow().account.alert_click(tag)
        {
            return;
        }
        self.act(AccountPage, w, cx);
        if self.host.borrow().account.alert_click(tag) {
            self.act(OpenFollows, w, cx);
        }
    }

    pub(super) fn alert_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.account_preview()
            || self.user.avatar.is_some()
            || self.user.editor.is_some()
            || self.user.confirm.is_some()
        {
            return;
        }
        if id == StopAlerts {
            self.host.borrow().account.stop_alerts();
            self.keys[AccountPage as usize].focus(w, cx);
            cx.notify();
            return;
        }
        if matches!(id, CancelAlerts | CancelAccount) {
            self.user.alert_consent = None;
            self.after_account(w, cx);
            return;
        }
        if !guard::Foreground::read(w).valid() {
            return;
        }
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return;
        };
        if self.user.site != who.site || who.expires.is_none_or(|at| at <= account::now()) {
            return;
        }
        let state = host.account.alerts_status();
        let revision = who.revision;
        match id {
            ReviewAlerts
                if self.user.alert_consent.is_none()
                    && !state.phase.working()
                    && state.ticket.is_none() =>
            {
                self.user.follows = None;
                self.user.warning = None;
                self.user.alert_consent = Some(Consent {
                    site: who.site.to_owned(),
                    uid: who.uid,
                    revision,
                    opened: Instant::now(),
                });
                self.keys[CancelAlerts as usize].focus(w, cx);
                cx.notify();
                return;
            }
            BeginAlerts
                if self
                    .user
                    .alert_consent
                    .as_ref()
                    .is_some_and(|choice| choice.ready(&who)) => {}
            RevokeAlerts if state.ticket.is_some() && self.user.alert_consent.is_none() => {}
            _ => return,
        }
        drop(host);
        self.user.alert_consent = None;
        self.user.follows = None;
        let outcome = {
            let mut host = self.host.borrow_mut();
            host.account.message = None;
            host.account
                .begin_alerts(revision, id == RevokeAlerts, guard::Foreground::read(w))
        };
        self.after_account(w, cx);
        self.user.warning = outcome.err();
        self.keys[AccountPage as usize].focus(w, cx);
        cx.notify();
    }

    pub(super) fn alert_prompt(
        &self,
        panel: Div,
        consent: &Consent,
        who: &account::Identity<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let ready = consent.ready(who);
        let expired = consent.opened.elapsed() >= Duration::from_secs(60);
        let short = who
            .expires
            .is_none_or(|at| at <= account::now().saturating_add(30));
        panel
            .child(bold("在这台设备接收应用上线提醒？", 18., p.text))
            .when_some(who.profile, |e, profile| e.child(connection::destination(&profile.username, p)))
            .child(text(format!("当前账号 UID {}", who.uid), 14., p.quiet))
            .child(connection::destination(who.site, p))
            .child(text("这台设备会同时获得发布应用状态和快照的权限，Neko 仅用来接收提醒。", 15., p.warning))
            .child(text("只在本次运行接收。最小化到托盘后仍会接收，锁屏、登录到期或退出时会停止并尝试撤销登记。", 14., p.text))
            .child(text("系统推送沿用「本机提醒」设置。不会发布应用状态或上传截图。", 14., p.quiet))
            .when(expired || short, |e| e.child(text(if short { "请先返回账号页续期。" } else { "确认已过期，请重新选择。" }, 14., p.warning)))
            .child(row().gap(dp(10.)).flex_wrap()
                .child(self.account_button(CancelAlerts, "取消", cx))
                .when_else(ready,
                    |e| e.child(self.account_button(BeginAlerts, "本次开启并登记", cx)),
                    |e| e.child(text("本次开启并登记", 14., p.quiet).a11y_disabled(true))))
    }

    pub(super) fn alert_controls(&self, mut panel: Div, active: bool, cx: &Context<Self>) -> Div {
        let status = self.host.borrow().account.alerts_status();
        let p = self.ink;
        if !active && status.phase == Phase::Off {
            return panel;
        }
        let mut line = row().gap(dp(8.)).flex_wrap();
        let (label, color) = match status.phase {
            Phase::Off => ("本次未开启", p.quiet),
            Phase::Starting => ("正在登记并连接…", p.quiet),
            Phase::Receiving => ("本次运行接收中", p.success),
            Phase::Retrying(Failure::Limited(_)) => ("服务器限流，稍后自动重试", p.warning),
            Phase::Retrying(Failure::Reset) => ("正在重新同步提醒规则", p.warning),
            Phase::Retrying(_) => ("连接中断，稍后自动重试", p.warning),
            Phase::Revoking => ("本机已停收，正在撤销登记…", p.quiet),
            Phase::Stopped(Failure::Cancelled) => ("已停收并撤销登记", p.quiet),
            Phase::Stopped(_) => ("接收已中断，已撤销登记", p.warning),
            Phase::Failed(_) => ("未开启接收", p.warning),
            Phase::Unconfirmed(_) => ("本机已停收，服务器撤销未确认", p.warning),
        };
        line = line
            .child(bold("应用上线提醒", 15., p.text))
            .child(text(label, 14., color));
        if status.phase.listening() || status.phase == Phase::Starting {
            line = line.child(self.account_button(StopAlerts, "停收并撤销", cx));
        } else if status.ticket.is_some() && active {
            line = line.child(self.account_button(RevokeAlerts, "重试撤销", cx));
        } else if !status.phase.working() && status.ticket.is_none() && active {
            line = line.child(self.account_button(ReviewAlerts, "接收提醒", cx));
        }
        panel = panel.child(line);
        if let Some(ticket) = status.ticket {
            panel = panel
                .child(text(
                    "请用同一账号重试。退出前请记下登记号，必要时联系服务器管理员清理。",
                    14.,
                    p.warning,
                ))
                .child(connection::destination(
                    &format!("登记号 {ticket} · dev"),
                    p,
                ));
        }
        if let Some(device) = status
            .device
            .filter(|_| status.phase.listening() || status.ticket.is_some())
        {
            panel = panel.child(text(format!("活动设备 {device}"), 13., p.quiet));
        }
        #[cfg(windows)]
        if status.phase.listening() {
            panel = panel.child(text(
                format!("系统通知 · {}", self.notice_status()),
                13.,
                p.quiet,
            ));
        }
        if let Phase::Stopped(why) | Phase::Failed(why) | Phase::Unconfirmed(why) = status.phase {
            let message = match why {
                Failure::Session => "请核对本机登录，必要时继续登录。",
                Failure::Denied => "服务器拒绝了这次授权，请核对账号。",
                Failure::Disabled => "这台服务器未启用应用上线提醒。",
                Failure::Network(_) => "无法连接到服务器，请检查网络。",
                Failure::Limited(_) => "服务器暂时限制了请求，请稍后重试。",
                Failure::Invalid | Failure::Reset => "未收到可确认的服务回复。",
                Failure::Cancelled => return panel,
            };
            panel = panel.child(text(message, 14., p.quiet));
        }
        panel
    }
}
