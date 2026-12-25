//! Service health combines the resident's latest observations with one explicit
//! local read. Network tests keep their own consent, target and cooldown.
#[cfg(windows)]
mod clipboard;
mod results;
mod view;

use super::*;
use preferences::{FileStatus, SettingsSource};
use results::Line;

#[derive(Default)]
pub(super) struct Panel {
    local: Option<Inspection>,
    task: Option<Task<()>>,
    copied: Option<Result<(), &'static str>>,
}

struct Inspection {
    source: SettingsSource,
    file: FileStatus,
    legacy: conflict::Conflict,
    #[cfg(windows)]
    startup: startup::State,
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
        let source = self.profile.settings_source();
        let epoch = desktop_guard::generation();
        let work = cx.background_executor().spawn(async move {
            Inspection {
                file: source.inspect(),
                legacy: conflict::check(),
                source,
                #[cfg(windows)]
                startup: startup::status(),
            }
        });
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
                    // A local appearance edit may already have replaced this
                    // revision. Never invalidate a live grant on a stale read.
                    if result.source.matches(&s.profile)
                        && matches!(result.file, FileStatus::Changed | FileStatus::Unreadable)
                        && s.host.borrow().snapshot().active
                    {
                        s.host.borrow_mut().pause();
                    }
                    s.health.local = Some(result);
                }
                cx.notify();
            });
        }));
    }
}
