use super::*;
use crate::desktop_guard as guard;
use startup::{Error, State};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};

const TIMEOUT: Duration = Duration::from_secs(8);
static BUSY: AtomicBool = AtomicBool::new(false);

struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
enum Action {
    Check,
    Set(bool),
    Settings,
}

impl Action {
    fn run(self, current: impl Fn() -> bool) -> Reply {
        let read = || (startup::status(), None);
        match self {
            Self::Check => read(),
            Self::Settings => {
                if crate::system_link::open("ms-settings:startupapps", current) {
                    read()
                } else {
                    (
                        State::Unavailable,
                        Some("请在 Windows 设置 → 应用 → 启动中查看。"),
                    )
                }
            }
            Self::Set(enable) => match startup::set(enable, &current) {
                Ok(state) => (state, None),
                Err(Error::Unavailable) if !current() => read(),
                Err(problem) => {
                    let note = match problem {
                        Error::Other => "同名启动项已变更，未覆盖。",
                        Error::Unavailable => "请重新检查启动项，再决定是否更改。",
                        Error::Save => "无法确认更改。请检查启动项和写入权限。",
                    };
                    (startup::status(), Some(note))
                }
            },
        }
    }
}

type Reply = (State, Option<&'static str>);

#[derive(Clone)]
struct Lifetime {
    started: Instant,
    wall: SystemTime,
    cancelled: Arc<AtomicBool>,
}

impl Lifetime {
    fn timely(&self) -> bool {
        self.started.elapsed() < TIMEOUT && self.wall.elapsed().is_ok_and(|age| age < TIMEOUT)
    }
}

pub(crate) struct StartupRequest {
    action: Action,
    lifetime: Lifetime,
    rx: mpsc::Receiver<Reply>,
}

impl Drop for StartupRequest {
    fn drop(&mut self) {
        self.lifetime.cancelled.store(true, Ordering::Release);
    }
}

impl StartupRequest {
    pub(super) fn label(&self) -> &'static str {
        match self.action {
            Action::Check => "正在检查…",
            Action::Set(true) => "正在开启…",
            Action::Set(false) => "正在关闭…",
            Action::Settings => "正在打开系统设置…",
        }
    }

    fn start(action: Action, window: guard::Foreground) -> Result<Self, &'static str> {
        // A stalled system call can outlive its UI. Do not queue more writes
        // or add another thread when the window is reopened from the tray.
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err("上次操作还没结束，请稍后重新检查。");
        }
        let busy = Busy;
        let (tx, rx) = mpsc::sync_channel(1);
        let lifetime = Lifetime {
            started: Instant::now(),
            wall: SystemTime::now(),
            cancelled: Default::default(),
        };
        let worker = lifetime.clone();
        let epoch = guard::generation();
        if std::thread::Builder::new()
            .name("login-startup".into())
            .spawn(move || {
                let current = || {
                    window.local_foreground()
                        && guard::generation() == epoch
                        && !worker.cancelled.load(Ordering::Acquire)
                        && worker.timely()
                };
                let result = action.run(current);
                drop(busy);
                let _ = tx.send(result);
            })
            .is_err()
        {
            return Err("无法开始检查，请稍后重试。");
        }
        Ok(Self {
            action,
            lifetime,
            rx,
        })
    }

    fn poll(&self) -> Option<Reply> {
        if !self.lifetime.timely() {
            return Some((
                State::Unavailable,
                Some("Windows 响应较慢。请稍后重新检查启动项。"),
            ));
        }
        match self.rx.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some((State::Unavailable, Some("检查中断。请重新检查启动项。"))),
        }
    }
}

impl Desktop {
    pub(crate) fn stop_startup_edit(&self) {
        if let Some(pending) = &self.startup_request {
            pending.lifetime.cancelled.store(true, Ordering::Release);
        }
    }

    pub(crate) fn refresh_startup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.persist && !self.host.borrow().preview() {
            self.begin_startup(Action::Check, w, cx);
        }
    }

    pub(crate) fn startup_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.startup else { return };
        if self.page != Page::Settings
            || self.transfer.busy()
            || self.host.borrow().preview()
            || !w.is_window_active()
            || !w.is_visible()
            || !self.persist
        {
            return;
        }
        let action = match id {
            RefreshStartup => Action::Check,
            SystemStartup => Action::Settings,
            EnableStartup | DisableStartup
                if state.editable() && state.registered() == (id == DisableStartup) =>
            {
                Action::Set(id == EnableStartup)
            }
            _ => return,
        };
        self.begin_startup(action, w, cx);
    }

    fn begin_startup(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if self.startup_request.is_some() {
            return;
        }
        self.startup_error = None;
        self.startup = Some(State::Unavailable);
        if [EnableStartup, DisableStartup, SystemStartup]
            .iter()
            .any(|&id| self.keys[id as usize].is_focused(w))
        {
            self.keys[RefreshStartup as usize].focus(w, cx);
        }
        cx.notify();
        match StartupRequest::start(action, guard::Foreground::read(w)) {
            Ok(request) => self.startup_request = Some(request),
            Err(reason) => {
                self.startup_error = Some(reason);
                return;
            }
        }
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let wait = weak.update_in(cx, |s, w, cx| {
                    let Some(request) = &s.startup_request else {
                        return false;
                    };
                    let Some((state, note)) = request.poll() else {
                        return true;
                    };
                    s.startup_request = None;
                    s.startup = Some(state);
                    s.startup_error = note;
                    if s.page == Page::Settings
                        && !s.ask_close
                        && !s.transfer.busy()
                        && s.keys[RefreshStartup as usize].is_focused(w)
                    {
                        let focus = if state == State::Off {
                            EnableStartup
                        } else if state.registered() {
                            DisableStartup
                        } else {
                            RefreshStartup
                        };
                        s.keys[focus as usize].focus(w, cx);
                    }
                    cx.notify();
                    false
                });
                if !wait.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}
