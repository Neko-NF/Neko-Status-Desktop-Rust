use super::*;

impl Desktop {
    pub(crate) fn save_preferences(&mut self, cx: &mut Context<Self>) {
        if self.persist {
            self.save_result = None;
            self.save_failed = !self.profile.queue_display(self.prefs);
            if self.save_failed && !self.profile.available() {
                self.host.borrow_mut().pause();
            }
        }
        cx.notify();
    }

    pub(crate) fn submit_page(&mut self) {
        if !self.flush_page() {
            self.profile.mark_missed_page();
        }
        self.host.borrow().revisions.expedite();
    }

    pub(crate) fn watch_preferences(&mut self, cx: &mut Context<Self>) {
        if self.preference_task.is_some() || !self.profile.preferences_pending() {
            return;
        }
        let started = Instant::now();
        self.preference_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(70))
                    .await;
                let pending = weak.update(cx, |s, cx| {
                    if let Some(saved) = s.profile.finish_preferences() {
                        s.save_failed = !saved;
                        #[cfg(windows)]
                        s.finish_notice_limit();
                        if s.page == Page::Settings {
                            s.save_result = Some(saved);
                        }
                        if !saved && !s.profile.available() {
                            s.host.borrow_mut().pause();
                        }
                    }
                    if !s.profile.preferences_pending() {
                        s.preference_task = None;
                        s.slow_preferences = false;
                        cx.notify();
                        return false;
                    }
                    if !s.slow_preferences && started.elapsed() >= Duration::from_millis(500) {
                        s.slow_preferences = true;
                        cx.notify();
                    }
                    true
                });
                if !pending.unwrap_or(false) {
                    break;
                }
            }
        }));
    }
}
