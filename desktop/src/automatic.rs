//! A remembered preference never starts a hidden reporting session.
//! Closing, hiding or suspending consumes the cold-start opportunity.
use super::*;
use crate::{
    desktop_guard as guard,
    device::{
        State,
        automatic::{CHANGED, Check, ColdStart, Status},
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
    Removing,
    Reading(Status),
    On(Ticket, Plan),
    Unknown(&'static str),
}

impl Stored {
    fn resolve(result: Result<Option<(Ticket, Plan)>, &'static str>) -> Self {
        match result {
            Ok(Some((ticket, plan))) => Self::On(ticket, plan),
            Ok(None) => Self::Off,
            Err(reason) => Self::Unknown(reason),
        }
    }
}

struct Pending {
    cold: ColdStart,
    plan: Plan,
    visible: Rc<Cell<Option<guard::PaintedArea>>>,
    counter: Option<Countdown>,
    preflight: Option<device::preflight::Preflight>,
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
    pub(super) fn reading_status(&self) -> bool {
        matches!(self.stored, Stored::Reading(_) | Stored::Removing)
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
        self.automatic.stored = Stored::resolve(self.host.borrow().automatic(&self.profile));
    }

    // This status is advisory. Never enter a modal phase, take focus,
    // replace an active form, or consume pause/exit while waiting for it.
    pub(super) fn read_automatic(&mut self, cx: &mut Context<Self>) {
        self.read_status(false, cx);
    }

    pub(super) fn after_withdrawal(&mut self, narrowed: bool, cx: &mut Context<Self>) {
        self.read_status(!narrowed, cx);
    }

    fn startup_status(&self) -> Stored {
        let host = self.host.borrow();
        if host.state() == State::Removing {
            return Stored::Removing;
        }
        match Status::read(&host) {
            Ok(status) => Stored::Reading(status),
            Err(reason) => Stored::Unknown(reason),
        }
    }

    fn read_status(&mut self, warn_scope: bool, cx: &mut Context<Self>) {
        self.automatic.note = None;
        if !self.persist || self.rehearse || self.host.borrow().preview() {
            self.automatic.stored = Stored::Off;
            return;
        }
        self.automatic.stored = self.startup_status();
        if warn_scope {
            self.automatic.note =
                Some(("未确认下次启动的上报范围。请核对选择或关闭启动上报。", true));
        }
        if self.automatic.reading_status() {
            self.automatic.task = Some(cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(75))
                        .await;
                    let keep = weak.update(cx, |s, cx| {
                        // A new tray window can outlive the one that confirmed
                        // removal. Follow the resident's result in either window.
                        if matches!(s.automatic.stored, Stored::Removing) {
                            if s.host.borrow().state() == State::Removing {
                                return true;
                            }
                            s.automatic.stored = s.startup_status();
                            cx.notify();
                            return s.automatic.reading_status();
                        }
                        let Stored::Reading(read) = &s.automatic.stored else {
                            return false;
                        };
                        let Some(result) = read.poll(&s.host.borrow(), &s.profile) else {
                            return true;
                        };
                        s.automatic.stored = Stored::resolve(result);
                        if s.automatic.configured() {
                            s.pending_page = None;
                        } else if s.page == Page::Settings && !s.transfer.busy() && !s.ask_close {
                            s.flush_page();
                        }
                        if warn_scope && !s.automatic.configured() {
                            s.automatic.note = None;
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
        let Some(cold) = self.host.borrow_mut().cold_start.take() else {
            return;
        };
        self.refresh_automatic();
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
            preflight: None,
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
                self.read_automatic(cx);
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
            ReloadAutomatic if matches!(self.automatic.stored, Stored::Unknown(_)) => {
                self.read_automatic(cx);
            }
            ForgetStartup
                if matches!(self.automatic.stored, Stored::On(..) | Stored::Unknown(_)) =>
            {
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
