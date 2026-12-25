//! Screenshots ride a validated report. Nothing here wakes the scheduler,
//! queues an image, retries a failed upload or grants collection by itself.
use super::{
    Arc, Consent, Duration, Grant, Inclusion, Instant, Mutex, SCREENSHOT_SECONDS, Scope, privacy,
};
use std::sync::{MutexGuard, TryLockError};

impl Consent {
    pub(crate) fn valid_timing(&self) -> bool {
        self.screen_interval
            .is_none_or(|seconds| self.scope.screen && SCREENSHOT_SECONDS.contains(&seconds))
    }
}

pub(super) struct ScreenTimer {
    seconds: u32,
    last: Mutex<Option<Instant>>,
}

impl ScreenTimer {
    pub(super) fn new(seconds: u32) -> Arc<Self> {
        Arc::new(Self {
            seconds,
            last: Mutex::default(),
        })
    }

    // Only a capture attempt uses this lock. Never wait here: withdrawing
    // another permission may start a reduced worker while the old OS call
    // is still unwinding. Pause, expiry, UI and the ledger never lock it.
    fn begin(&self, at: Instant) -> Result<MutexGuard<'_, Option<Instant>>, &'static str> {
        let last = self.last.try_lock().map_err(|reason| match reason {
            TryLockError::WouldBlock => "上次截图尚未结束",
            TryLockError::Poisoned(_) => "截图暂不可用",
        })?;
        if last.is_some_and(|previous| {
            at.saturating_duration_since(previous) < Duration::from_secs(u64::from(self.seconds))
        }) {
            return Err("未到截图时间");
        }
        Ok(last)
    }
}

impl Grant {
    pub(super) fn screen_interval(&self) -> Option<u32> {
        self.screen_timer.as_ref().map(|timer| timer.seconds)
    }

    pub(super) fn collect(
        &self,
        retry: bool,
        current: impl Fn() -> bool,
    ) -> Option<(privacy::Attachment, Inclusion)> {
        if self.first_automatic() {
            let why = "启动首轮仅发状态";
            return current().then(|| {
                (
                    privacy::Attachment::default(),
                    Inclusion {
                        app_reason: (self.scope.app != privacy::AppMode::Off).then_some(why),
                        screen_reason: self.scope.screen.then_some(why),
                        ..Default::default()
                    },
                )
            });
        }
        let collect = |scope| {
            privacy::collect(scope, retry, &self.rules, &current, || {
                self.remembered_current() && current()
            })
        };
        // The first report after connection trouble has no optional data
        // and does not postpone or consume the next timed attempt.
        let Some(timer) = self
            .screen_timer
            .as_ref()
            .filter(|_| self.scope.screen && !retry)
        else {
            return collect(self.scope);
        };
        match timer.begin(Instant::now()) {
            Ok(mut last) => {
                // A withdrawn worker may still reach this point after
                // validation. Do not let it postpone the replacement.
                if !current() {
                    return None;
                }
                let attempt = collect(self.scope);
                // Count exclusions and failures too. Measure after collection:
                // slow owner checks must not make actual captures closer.
                // Consent is given while our own window is foreground.
                // A pre-copy refusal for that window can wait until the
                // next ordinary report without using up a long interval.
                if !attempt
                    .as_ref()
                    .is_some_and(|(_, sent)| sent.waiting_for_hide)
                {
                    *last = Some(Instant::now());
                }
                attempt
            }
            Err(reason) => {
                let scope = Scope {
                    screen: false,
                    ..self.scope
                };
                let (extra, mut included) = collect(scope)?;
                included.screen_reason = Some(reason);
                Some((extra, included))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_due_reports_can_reserve_even_across_a_long_gap() {
        let timer = ScreenTimer::new(45);
        let first = Instant::now();
        let at = |seconds| first + Duration::from_secs(seconds);
        let mut slot = timer.begin(first).unwrap();
        assert!(timer.begin(at(60)).is_err());
        *slot = Some(at(2)); // slow foreground check or failed capture
        drop(slot);
        for early in [first, at(30), at(47) - Duration::from_nanos(1)] {
            assert!(timer.begin(early).is_err());
        }
        assert!(timer.begin(at(47)).is_ok());
        *timer.begin(at(600)).unwrap() = Some(at(600));
        assert!(timer.begin(at(601)).is_err());
        *timer.begin(at(645)).unwrap() = Some(at(645));
        assert!(timer.begin(at(675)).is_err());
        let longest = ScreenTimer::new(u32::MAX);
        *longest.begin(first).unwrap() = Some(first);
        assert!(longest.begin(at(86400)).is_err());
    }
}
