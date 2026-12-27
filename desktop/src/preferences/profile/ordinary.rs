//! One coalescing writer per resident. It owns a private copy of the
//! verified profile. Only display choices and revision receipts survive it.
use super::*;
use crate::preferences::Reopen;
use std::{
    sync::{Condvar, MutexGuard},
    time::{Duration, Instant},
};

const MERGE: Duration = Duration::from_millis(150);

// Only these fields may cross the ordinary preferences queue. All other
// fields, including the undo record, come from the confirmed revision.
fn display(request: Preferences, confirmed: Preferences) -> Preferences {
    Preferences {
        mode: request.mode,
        accent: request.accent,
        swatch: request.swatch,
        night: request.night,
        still: request.still,
        contrast: request.contrast,
        font: request.font,
        scale: request.scale,
        layout: request.layout,
        close: request.close,
        reopen: request.reopen,
        ..confirmed
    }
}

enum Change {
    Display(Preferences),
    Page(Reopen),
}

struct Receipt {
    from: Revision,
    to: Option<Revision>,
    prefs: Preferences,
    complete: bool,
}

impl Receipt {
    fn accept(self, profile: &mut Profile) -> bool {
        if let Some((_, revision)) = &mut profile.storage
            && *revision == self.from
            && let Some(to) = self.to
        {
            *revision = to;
            profile.prefs = display(self.prefs, profile.prefs);
            return self.complete;
        }
        profile.storage = None;
        false
    }
}

#[derive(Default)]
struct State {
    writing: bool,
    next: Option<Change>,
    due: Option<Instant>,
    receipt: Option<Receipt>,
}

#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<State>,
    wake: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn next(&self) -> Option<Change> {
        let mut state = self.lock();
        while let Some(left) = state
            .due
            .and_then(|due| due.checked_duration_since(Instant::now()))
        {
            state = self
                .wake
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        state.next.take()
    }

    fn write(&self, mut profile: Profile, from: Revision) {
        loop {
            let success = match self.next() {
                Some(Change::Display(prefs)) => {
                    let next = display(prefs, profile.prefs);
                    let active = Values::new(next, profile.interval, profile.rules.clone());
                    active
                        .and_then(|active| {
                            profile.write(
                                active,
                                profile.undo.clone(),
                                || true,
                                || true,
                                WriteKind::Display,
                                profile.auto_updates,
                            )
                        })
                        .is_ok()
                }
                Some(Change::Page(page)) => profile.remember_page(page),
                None => false,
            };
            let current = success || profile.current();
            let mut queue = self.lock();
            if success && queue.next.is_some() {
                continue;
            }
            queue.next = None;
            queue.writing = false;
            queue.receipt = Some(Receipt {
                from,
                to: profile.storage.map(|(_, stamp)| stamp).filter(|_| current),
                prefs: display(profile.prefs, Preferences::default()),
                complete: success,
            });
            return;
        }
    }
}

impl Revisions {
    pub(crate) fn writing_preferences(&self) -> bool {
        self.0.ordinary.lock().writing
    }

    pub(crate) fn expedite(&self) {
        let queue = &self.0.ordinary;
        queue.lock().due = None;
        queue.wake.notify_one();
    }
}

impl Profile {
    pub(crate) fn preferences_pending(&self) -> bool {
        let queue = self.revisions.0.ordinary.lock();
        queue.writing || queue.receipt.is_some()
    }

    pub(crate) fn finish_preferences(&mut self) -> Option<bool> {
        let receipt = self.revisions.0.ordinary.lock().receipt.take()?;
        Some(receipt.accept(self))
    }

    // On reopen the file was read anew. Never publish a previous window's
    // draft, even when the worker finished while no window existed.
    pub(crate) fn reopened_preferences(&self) -> Option<bool> {
        let receipt = self.revisions.0.ordinary.lock().receipt.take()?;
        Some(
            receipt.complete
                && self
                    .storage
                    .as_ref()
                    .is_some_and(|(_, stamp)| receipt.to.as_ref() == Some(stamp)),
        )
    }

    pub(crate) fn queue_display(&mut self, prefs: Preferences) -> bool {
        self.enqueue(Change::Display(display(prefs, Preferences::default())))
    }

    pub(crate) fn queue_page(&mut self, page: Reopen) -> bool {
        self.enqueue(Change::Page(page))
    }

    fn enqueue(&mut self, change: Change) -> bool {
        if !self.available() {
            return false;
        }
        let revisions = self.revisions.clone();
        let queue = &revisions.0.ordinary;
        let mut state = queue.lock();
        if let Some(receipt) = state.receipt.take() {
            receipt.accept(self);
        }
        let Some((_, from)) = self.storage.as_ref() else {
            return false;
        };
        match (change, &mut state.next) {
            (Change::Page(page), Some(Change::Display(prefs))) => prefs.reopen = page,
            (next, _) => state.next = Some(next),
        }
        state.due = Some(Instant::now() + MERGE);
        if state.writing {
            queue.wake.notify_one();
            return true;
        }
        state.writing = true;
        drop(state);
        let from = from.clone();
        let profile = self.snapshot();
        let resident = revisions.clone();
        let worker = std::thread::Builder::new()
            .name("save-preferences".into())
            .spawn(move || {
                let queue = &resident.0.ordinary;
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    queue.write(profile, from.clone());
                }));
                if outcome.is_err() {
                    let mut state = queue.lock();
                    state.writing = false;
                    state.next = None;
                    state.receipt = Some(Receipt {
                        from,
                        to: None,
                        prefs: Preferences::default(),
                        complete: false,
                    });
                }
            });
        if worker.is_err() {
            *queue.lock() = State::default();
            return false;
        }
        true
    }
}
