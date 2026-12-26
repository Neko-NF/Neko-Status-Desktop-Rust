//! Only navigation state, never the contents of an open view.
use super::*;

impl Desktop {
    fn may_track_page(&self) -> bool {
        (!cfg!(windows) || (self.tray && desktop_guard::monitor_ready()))
            && self.can_remember_page()
    }

    // GPUI invokes application quit observers before releasing windows. The
    // tray's session monitor may already be gone when flushing an existing choice.
    fn can_remember_page(&self) -> bool {
        if !self.persist
            || self.rehearse
            || self.save_failed
            || self.profile.saving()
            || !self.profile.saved()
            || self.profile.rules_pending()
            || self.automatic.busy()
            || (self.automatic.configured() && !self.automatic.reading_status())
            || self.picture.open()
        {
            return false;
        }
        let Ok(host) = self.host.try_borrow() else {
            return false;
        };
        let report = host.snapshot();
        !host.registration_pending
            && host.cold_start.is_none()
            && matches!(
                host.state(),
                device::State::Reading | device::State::Local | device::State::Paired { .. }
            )
            && !report.has_session
            && !report.active
            && report.start_issue.is_none()
            && !report.can_retry
    }

    pub(crate) fn restore_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Overview
            && self.prefs.reopen == Reopen::System
            && !self.automatic.configured()
            && self.may_track_page()
        {
            self.page = Page::System;
            self.return_focus = SystemInfo;
            self.keys[Back as usize].focus(w, cx);
        }
    }

    // Coalesce repeated back/forward navigation in memory. Commit at most
    // once before a settings review or when the window is actually released.
    pub(crate) fn track_page(&mut self) {
        self.pending_page = match self.page {
            Page::Overview => Some(Reopen::Overview),
            Page::System => Some(Reopen::System),
            _ => return,
        }
        .filter(|target| {
            self.prefs.reopen != Reopen::Off
                && *target != self.prefs.reopen
                && self.may_track_page()
        });
    }

    pub(crate) fn flush_page(&mut self) -> bool {
        // Only the candidate may change while the menu is reading WinCred.
        // A confirmed choice or an indeterminate result still blocks the write.
        if self.automatic.reading_status()
            || self
                .host
                .try_borrow()
                .is_ok_and(|host| host.state() == device::State::Reading)
        {
            return true;
        }
        let Some(target) = self.pending_page.take() else {
            return true;
        };
        if !self.can_remember_page() || self.prefs.reopen == Reopen::Off {
            return true;
        }
        if !self.profile.remember_page(target) {
            self.save_failed = true;
            return false;
        }
        self.prefs.reopen = target;
        true
    }

    fn save_navigation(&mut self, next: Preferences, w: &Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings
            || self.ask_close
            || self.transfer.busy()
            || !w.is_window_active()
            || !w.is_visible()
            || next == self.prefs
        {
            return;
        }
        if !self.persist || self.storage_unavailable() {
            self.prefs.layout = next.layout;
        } else if !self.profile.save(next, self.interval) {
            self.save_failed = true;
            if !self.profile.current() {
                self.host.borrow_mut().pause();
            }
        } else {
            if next.reopen != self.prefs.reopen {
                self.pending_page = None;
            }
            self.prefs = next;
            self.save_failed = false;
        }
        cx.notify();
    }

    pub(crate) fn choose_layout(&mut self, id: Intent, w: &Window, cx: &mut Context<Self>) {
        let layout = match id {
            Split => Layout::Split,
            Workbench => Layout::Workbench,
            Sidebar => Layout::Sidebar,
            _ => return,
        };
        self.save_navigation(
            Preferences {
                layout,
                ..self.prefs
            },
            w,
            cx,
        );
    }

    pub(super) fn choose_reopen(&mut self, enabled: bool, w: &Window, cx: &mut Context<Self>) {
        if !self.persist || enabled == (self.prefs.reopen != Reopen::Off) {
            return;
        }
        let reopen = if enabled {
            Reopen::Overview
        } else {
            Reopen::Off
        };
        self.save_navigation(
            Preferences {
                reopen,
                ..self.prefs
            },
            w,
            cx,
        );
    }
}
