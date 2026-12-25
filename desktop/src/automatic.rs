//! A remembered preference never starts a hidden reporting session.
//! Closing, hiding or suspending consumes the cold-start opportunity.
use super::*;
use crate::{
    desktop_guard as guard,
    device::{
        State,
        automatic::{CHANGED, Check, ColdStart},
    },
    privacy::Scope,
    vault::startup::{Countdown, Edit, Plan, Ticket},
};
use std::{cell::Cell, rc::Rc};
mod monitor;
mod view;

#[derive(Default)]
enum Stored {
    #[default]
    Off,
    On(Ticket, Plan),
    Unknown(&'static str),
}

struct Pending {
    cold: ColdStart,
    plan: Plan,
    visible: Rc<Cell<Option<guard::PaintedArea>>>,
    counter: Option<Countdown>,
    left: u32,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Checking(Check, Scope, u32),
    Confirm(Check, Plan, Instant),
    Countdown(Pending),
}

#[derive(Default)]
pub(super) struct Panel {
    stored: Stored,
    phase: Phase,
    task: Option<Task<()>>,
    note: Option<(&'static str, bool)>,
}

impl Panel {
    pub fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }
    pub fn scroll_step(&self) -> usize {
        match self.phase {
            Phase::Idle => 0,
            Phase::Checking(..) => 1,
            Phase::Confirm(..) => 2,
            Phase::Countdown(_) => 3,
        }
    }
    pub fn configured(&self) -> bool {
        !matches!(self.stored, Stored::Off)
    }
    fn end(&mut self, message: &'static str, warning: bool) {
        self.phase = Phase::Idle;
        self.note = Some((message, warning));
    }
}

impl Desktop {
    pub(super) fn refresh_automatic(&mut self) {
        self.automatic.note = None;
        if !self.persist || self.rehearse || self.host.borrow().preview() {
            self.automatic.stored = Stored::Off;
            return;
        }
        self.automatic.stored = match self.host.borrow().automatic(&self.profile) {
            Ok(Some((ticket, plan))) => Stored::On(ticket, plan),
            Ok(None) => Stored::Off,
            Err(reason) => Stored::Unknown(reason),
        };
    }

    pub(super) fn after_withdrawal(&mut self, narrowed: bool) {
        self.refresh_automatic();
        if !narrowed && self.automatic.configured() {
            self.automatic
                .end("未确认下次启动的上报范围。请核对选择或关闭启动上报。", true);
        }
    }

    pub(super) fn can_choose_startup(&self) -> bool {
        self.persist
            && !self.rehearse
            && self.tray
            && !self.ask_close
            && !self.automatic.busy()
            && !self.automatic.configured()
            && !self.storage_unavailable()
            && !self.save_failed
            && !self.profile.rules_pending()
            && guard::monitor_ready()
            && self.host.borrow().state() == (State::Paired { remembered: true })
            && !self.host.borrow().snapshot().active
            && self.host.borrow().snapshot().start_issue.is_none()
    }

    pub(super) fn invalidate_automatic(&mut self) -> Result<Option<Edit>, &'static str> {
        if !self.persist || self.host.borrow().preview() {
            return Ok(None);
        }
        let edit = self.host.borrow().invalidate_automatic();
        match &edit {
            Ok(_) => {
                if self.automatic.configured() {
                    self.automatic
                        .end("启动上报已关闭。核对本机设置后可重新授权。", false);
                }
                self.automatic.stored = Stored::Off;
            }
            Err(reason) => {
                self.automatic.stored = Stored::Unknown(reason);
                self.automatic.end(reason, true);
            }
        }
        edit
    }

    pub(super) fn prepare_automatic(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.refresh_automatic();
        let Some(cold) = self.host.borrow_mut().cold_start.take() else {
            return;
        };
        self.page = Page::Privacy;
        let Stored::On(ticket, plan) = &self.automatic.stored else {
            self.automatic.end(CHANGED, true);
            return;
        };
        if *ticket != cold.ticket || !cold.fresh() || !self.tray || !guard::monitor_ready() {
            self.automatic
                .end("本次未启动上报。请核对托盘和设备状态。", true);
            return;
        }
        self.automatic.phase = Phase::Countdown(Pending {
            cold,
            plan: *plan,
            visible: Default::default(),
            counter: None,
            left: 15,
        });
        self.keys[CancelStartup as usize].focus(w, cx);
        self.watch_automatic(w, cx);
    }

    pub(super) fn check_automatic(
        &mut self,
        scope: Scope,
        minutes: u32,
        epoch: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_choose_startup() || !matches!(minutes, 15 | 30 | 60) {
            self.automatic.end(CHANGED, true);
            cx.notify();
            return;
        }
        let result =
            self.host
                .borrow()
                .check_automatic(&self.profile, guard::Foreground::read(w), epoch);
        match result {
            Ok(check) => {
                self.automatic.phase = Phase::Checking(check, scope, minutes);
                self.keys[CancelStartup as usize].focus(w, cx);
                self.watch_automatic(w, cx);
            }
            Err(reason) => {
                self.refresh_automatic();
                self.automatic.end(reason, true);
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_automatic(&mut self) {
        match self.automatic.phase {
            Phase::Idle => (),
            Phase::Countdown(_) => self
                .automatic
                .end("本次已取消。下次启动时仍会先显示倒计时。", false),
            _ => self.automatic.end("已取消，未记住新的授权。", false),
        }
    }

    pub(super) fn automatic_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Privacy || self.ask_close || !w.is_window_active() || !w.is_visible()
        {
            return;
        }
        match id {
            CancelStartup if self.automatic.busy() => self.cancel_automatic(),
            ForgetStartup if self.automatic.configured() => {
                self.automatic.phase = Phase::Idle;
                let ticket = match &self.automatic.stored {
                    Stored::On(t, _) => Some(t),
                    _ => None,
                };
                let result = self.host.borrow_mut().forget_automatic(ticket);
                self.refresh_automatic();
                match result {
                    Ok(()) if !self.automatic.configured() => {
                        self.automatic.end("启动上报已关闭。设备配对不变。", false)
                    }
                    _ => self.automatic.end(device::automatic::UNKNOWN, true),
                }
            }
            SaveStartup => {
                let Phase::Confirm(check, plan, since) = &self.automatic.phase else {
                    return;
                };
                if since.elapsed() < Duration::from_millis(800) || !self.tray {
                    return;
                }
                let result = self.host.borrow().save_automatic(
                    check,
                    plan.device_id,
                    plan.minutes,
                    plan.scope,
                    &self.profile,
                    guard::Foreground::read(w),
                );
                self.refresh_automatic();
                match result {
                    Ok(()) if matches!(self.automatic.stored, Stored::On(..)) => self
                        .automatic
                        .end("已记住。下次启动上报前有 15 秒可以取消。", false),
                    Err(reason) => self.automatic.end(reason, true),
                    _ => self.automatic.end(CHANGED, true),
                }
            }
            _ => return,
        }
        self.keys[Privacy as usize].focus(w, cx);
        cx.notify();
    }
}
