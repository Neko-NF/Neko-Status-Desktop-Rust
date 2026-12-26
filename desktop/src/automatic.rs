//! A remembered preference never starts a hidden reporting session.
//! Closing, hiding or suspending consumes the cold-start opportunity.
use super::*;
use crate::{
    desktop_guard as guard,
    device::{
        State,
        automatic::{CHANGED, Check, ColdStart, Saving, Status},
    },
    privacy::Scope,
    vault::startup::{Countdown, Edit, Plan, Ticket},
};
use std::{cell::Cell, rc::Rc};
mod monitor;
mod restore;
mod view;

#[derive(Default)]
enum Stored {
    #[default]
    Off,
    Removing,
    Closing,
    Narrowing,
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
    Confirm(Check, Plan, Option<Instant>),
    Saving(Saving),
    Countdown(Pending),
}

#[derive(Default)]
pub(super) struct Panel {
    stored: Stored,
    phase: Phase,
    visible: Rc<Cell<Option<guard::PaintedArea>>>,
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
            Phase::Saving(_) => 4,
        }
    }
    pub(super) fn ticket(&self) -> Option<Ticket> {
        match &self.stored {
            Stored::On(ticket, _) => Some(ticket.clone()),
            _ => None,
        }
    }

    pub(super) fn reading_status(&self) -> bool {
        matches!(
            self.stored,
            Stored::Reading(_) | Stored::Removing | Stored::Closing | Stored::Narrowing
        )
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
    // This status is advisory. Never enter a modal phase, take focus,
    // replace an active form, or consume pause/exit while waiting for it.
    pub(super) fn read_automatic(&mut self, cx: &mut Context<Self>) {
        self.read_status(false, cx);
    }

    pub(super) fn after_withdrawal(&mut self, narrowed: bool, cx: &mut Context<Self>) {
        if self.host.borrow().sync_startup_menu() && narrowed {
            // A new batch may start before this view hears that the previous
            // one finished. Only accepted reductions (at most three per
            // grant) can start a watcher, which outlives the window.
            let resident = Rc::downgrade(&self.host);
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(125))
                        .await;
                    if !resident
                        .upgrade()
                        .is_some_and(|host| host.borrow().sync_startup_menu())
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        self.read_status(!narrowed, cx);
    }

    fn startup_status(&self) -> Stored {
        let host = self.host.borrow();
        if host.state() == State::Removing {
            return Stored::Removing;
        }
        if host.closing_startup() {
            return Stored::Closing;
        }
        if host.narrowing_startup() {
            return Stored::Narrowing;
        }
        if host.scope_unconfirmed() && host.credentials_busy() {
            return Stored::Unknown("未能确认下次启动的上报范围。请稍后重新读取或清除授权。");
        }
        match Status::read(&host) {
            Ok(status) => Stored::Reading(status),
            Err(reason) => Stored::Unknown(reason),
        }
    }

    fn read_status(&mut self, warn_scope: bool, cx: &mut Context<Self>) {
        self.automatic.note = None;
        if !self.persist
            || self.rehearse
            || self.host.borrow().preview()
            || self.host.borrow().awaiting_pairing()
        {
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
                        if matches!(s.automatic.stored, Stored::Closing) {
                            let Some(result) = s.host.borrow_mut().poll_startup_close() else {
                                return true;
                            };
                            s.automatic.stored = match result {
                                Ok(()) => s.startup_status(),
                                Err(reason) => Stored::Unknown(reason),
                            };
                            cx.notify();
                            return s.automatic.reading_status();
                        }
                        // A new tray window can outlive the one that confirmed
                        // removal. Follow the resident's result in either window.
                        if matches!(s.automatic.stored, Stored::Removing | Stored::Narrowing) {
                            if s.host.borrow().state() == State::Removing
                                || s.host.borrow().narrowing_startup()
                            {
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
                        let check_close = s.host.borrow().startup_close_unconfirmed;
                        s.automatic.stored = Stored::resolve(result);
                        if matches!(s.automatic.stored, Stored::Off) {
                            s.host.borrow_mut().cleared_startup();
                        }
                        if s.automatic.configured() {
                            s.pending_page = None;
                        } else if s.page == Page::Settings && !s.transfer.busy() && !s.ask_close {
                            s.flush_page();
                        }
                        if check_close {
                            s.automatic.note = match s.automatic.stored {
                                Stored::Off => Some(("启动上报已关闭。", false)),
                                Stored::On(..) => Some(("启动上报仍开启。请重新核对。", true)),
                                _ => None,
                            };
                        } else if warn_scope && !s.automatic.configured() {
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
        match self.host.borrow().state() {
            State::Reading => return Err("正在核对设备配对，请稍后再试。"),
            State::ReadFailed(_) => return Err("尚未读到配对信息。请在概览重新读取后再试。"),
            _ => (),
        }
        if self.host.borrow().closing_startup() {
            return Err("正在关闭启动上报。完成后请重试。");
        }
        if self.host.borrow().narrowing_startup() {
            return Err("正在更新启动上报范围。完成后请重试。");
        }
        let edit = self.host.borrow().invalidate_automatic();
        match &edit {
            Ok(_) => {
                self.host.borrow_mut().cleared_startup();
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
        match &mut self.automatic.phase {
            Phase::Idle => (),
            Phase::Saving(save) => {
                if let Err(reason) = save.cancel() {
                    self.host.borrow_mut().unconfirmed_close();
                    self.automatic.stored = Stored::Unknown(reason);
                    self.automatic.end(reason, true);
                } else {
                    self.automatic.end("已取消，未记住新的授权。", false);
                }
            }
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
                let result = self
                    .host
                    .borrow_mut()
                    .forget_automatic(self.automatic.ticket());
                self.automatic.note = None;
                match result {
                    Ok(()) => self.read_automatic(cx),
                    Err(reason) => self.automatic.stored = Stored::Unknown(reason),
                }
            }
            SaveStartup => {
                let Phase::Confirm(_, _, Some(since)) = &self.automatic.phase else {
                    return;
                };
                if since.elapsed() < Duration::from_millis(800) || !self.tray {
                    return;
                }
                let Phase::Confirm(check, plan, _) = std::mem::take(&mut self.automatic.phase)
                else {
                    return;
                };
                let window = guard::Foreground::read(w);
                // The confirmation is still on screen until the next paint.
                // The panel resets this area on every render.
                let pending = self
                    .automatic
                    .visible
                    .get()
                    .ok_or("请完整显示授权内容后重新确认。")
                    .and_then(|area| {
                        Saving::begin(
                            &self.host.borrow(),
                            check,
                            plan,
                            &self.profile,
                            window,
                            area,
                        )
                    });
                match pending {
                    Ok(save) => {
                        self.automatic.phase = Phase::Saving(save);
                        self.keys[CancelStartup as usize].focus(w, cx);
                        cx.notify();
                        return;
                    }
                    Err(reason) => self.automatic.end(reason, true),
                }
            }
            _ => return,
        }
        self.keys[Privacy as usize].focus(w, cx);
        cx.notify();
    }
}
