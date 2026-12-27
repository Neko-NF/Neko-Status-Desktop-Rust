use super::*;
use crate::desktop_guard as guard;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::SystemTime,
};

pub(crate) const PROJECT: &str = "https://github.com/Neko-NF/Neko-Status-Desktop-Rust";
pub(crate) const INSTALLED_APPS: &str = "ms-settings:appsfeatures";
#[cfg(windows)]
pub(crate) const NOTIFICATIONS: &str = "ms-settings:notifications";

static OPENING: AtomicBool = AtomicBool::new(false);
const MAX_WAIT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(crate) enum Handoff {
    #[default]
    Idle,
    Pending {
        _task: Task<()>,
        view: Option<Arc<()>>,
    },
    Slow,
    Inactive,
    Failed,
}

impl Handoff {
    pub(crate) fn stop_handoff(&mut self) {
        if let Self::Pending { view, .. } = self {
            view.take();
        }
    }

    pub(crate) fn pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }
}

impl Desktop {
    pub(crate) fn open_external(
        &mut self,
        url: &'static str,
        slot: fn(&mut Self) -> &mut Handoff,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if slot(self).pending() {
            return;
        }
        if OPENING.swap(true, Ordering::AcqRel) {
            *slot(self) = Handoff::Slow;
            cx.notify();
            return;
        }
        let owner = guard::Foreground::read(w);
        let epoch = guard::generation();
        let view = Arc::new(());
        let pending = Arc::downgrade(&view);
        let (send, receive) = mpsc::sync_channel(1);
        let started = Instant::now();
        let wall = SystemTime::now();
        let run = thread::Builder::new()
            .name("open-external".into())
            .spawn(move || {
                let mut active = true;
                let ok = launch(url, || {
                    active = owner.valid()
                        && pending.upgrade().is_some()
                        && epoch == guard::generation()
                        && started.elapsed() < MAX_WAIT
                        && wall.elapsed().is_ok_and(|time| time < MAX_WAIT);
                    active
                });
                OPENING.store(false, Ordering::Release);
                let _ = send.send(active.then_some(ok));
            });
        if run.is_err() {
            OPENING.store(false, Ordering::Release);
            *slot(self) = Handoff::Failed;
        } else {
            let task = cx.spawn(async move |weak, cx| {
                let status = loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    match receive.try_recv() {
                        Ok(Some(true)) => break Handoff::Idle,
                        Ok(None) => break Handoff::Inactive,
                        Err(mpsc::TryRecvError::Empty)
                            if started.elapsed() < MAX_WAIT
                                && wall.elapsed().is_ok_and(|time| time < MAX_WAIT) =>
                        {
                            continue;
                        }
                        Err(mpsc::TryRecvError::Empty) => break Handoff::Slow,
                        _ => break Handoff::Failed,
                    }
                };
                let _ = weak.update(cx, |s, cx| {
                    *slot(s) = status;
                    cx.notify();
                });
            });
            *slot(self) = Handoff::Pending {
                _task: task,
                view: Some(view),
            };
        }
        cx.notify();
    }
}

#[cfg(windows)]
fn launch(url: &'static str, current: impl FnOnce() -> bool) -> bool {
    matches!(url, PROJECT | update::WEB | INSTALLED_APPS | NOTIFICATIONS)
        && crate::system_link::open(url, current)
}

#[cfg(not(windows))]
fn launch(_: &'static str, _: impl FnOnce() -> bool) -> bool {
    false
}
