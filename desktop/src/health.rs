//! Service health combines the resident's latest observations with one explicit
//! local read. Network tests keep their own consent, target and cooldown.
#[cfg(windows)]
mod clipboard;
mod results;
mod view;

use super::*;
use gpui::FutureExt;
use preferences::{FileStatus, SettingsSource};
use results::Line;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

const TIMEOUT: Duration = Duration::from_secs(8);
static READING: AtomicBool = AtomicBool::new(false);

struct Reader;

impl Reader {
    fn acquire() -> Option<Self> {
        READING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    local: Option<Inspection>,
    delayed: Option<&'static str>,
    task: Option<Task<()>>,
    copied: Option<Result<(), &'static str>>,
}

struct Inspection {
    source: SettingsSource,
    file: FileStatus,
    legacy: conflict::Conflict,
    #[cfg(windows)]
    startup: startup::Registration,
}

impl Desktop {
    fn local_available(&self) -> bool {
        self.persist && !self.rehearse && !self.host.borrow().preview()
    }

    pub(super) fn health_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_visible() || !w.is_window_active() || self.ask_close {
            return;
        }
        match id {
            ServiceHealth if self.page == Page::Notices => {
                self.page = Page::Health;
                self.keys[Back as usize].focus(w, cx);
                self.check_local(w, cx);
            }
            HealthPrivacy if self.page == Page::Notices => return self.act(Privacy, w, cx),
            _ if self.page != Page::Health => return,
            HealthPrivacy => return self.act(Privacy, w, cx),
            HealthSettings => return self.act(RecoverSettings, w, cx),
            RefreshHealth if self.health.task.is_none() && self.local_available() => {
                self.keys[RefreshHealth as usize].focus(w, cx);
                self.check_local(w, cx);
            }
            CopyHealth if self.local_available() => {
                self.keys[CopyHealth as usize].focus(w, cx);
                let summary = self.results().summary();
                #[cfg(windows)]
                let copied =
                    clipboard::write(desktop_guard::Foreground::read(w).handle(), &summary);
                #[cfg(not(windows))]
                let copied = {
                    drop(summary);
                    Err("当前环境无法使用剪贴板。")
                };
                self.health.copied = Some(copied);
            }
            _ => return,
        }
        cx.notify();
    }

    fn check_local(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.health = Panel::default();
        if !self.local_available() {
            return;
        }
        let Some(reader) = Reader::acquire() else {
            self.health.delayed = Some("上次检测还没结束，请稍后重新检测。");
            return;
        };
        let started = Instant::now();
        let wall = SystemTime::now();
        let source = self.profile.settings_source();
        let epoch = desktop_guard::generation();
        let work = cx.background_executor().spawn(async move {
            // A timeout releases the UI, not a system call already in progress.
            let _reader = reader;
            Inspection {
                file: source.inspect(),
                legacy: conflict::check(),
                source,
                #[cfg(windows)]
                startup: startup::status(),
            }
        });
        let work = work.with_timeout(TIMEOUT, cx.background_executor());
        self.health.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.page != Page::Health {
                    return;
                }
                s.health.task = None;
                if w.is_visible()
                    && w.is_window_active()
                    && !s.ask_close
                    && epoch == desktop_guard::generation()
                {
                    let Some(result) = result.ok().filter(|_| {
                        started.elapsed() < TIMEOUT && wall.elapsed().is_ok_and(|age| age < TIMEOUT)
                    }) else {
                        s.health.delayed = Some("检测超时，请稍后重新检测。");
                        cx.notify();
                        return;
                    };
                    // A local appearance edit may already have replaced this
                    // revision. Never invalidate a live grant on a stale read.
                    if result.source.matches(&s.profile)
                        && matches!(result.file, FileStatus::Changed | FileStatus::Unreadable)
                    {
                        #[cfg(windows)]
                        if s.prefs.notifications.allowed() {
                            resident::notifications::hold();
                        }
                        if s.host.borrow().snapshot().active {
                            s.host.borrow_mut().pause();
                        }
                    }
                    s.health.local = Some(result);
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    #[test]
    fn a_slow_local_check_does_not_queue_more_reads_after_reopening() {
        let held = Reader::acquire().unwrap();
        assert!(Reader::acquire().is_none());
        drop(held);
        assert!(Reader::acquire().is_some());
    }
}
