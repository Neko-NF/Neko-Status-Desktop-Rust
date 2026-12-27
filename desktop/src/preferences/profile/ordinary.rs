//! One coalescing writer per resident. It owns a private copy of the
//! verified profile. Only display choices, explicit notification restrictions
//! and revision receipts cross the queue. Enabling notifications cannot.
use super::*;
use crate::preferences::{Notifications, Reopen};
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
    Restrict(Notifications),
}

struct Receipt {
    from: Revision,
    to: Option<Revision>,
    prefs: Preferences,
    restriction: Option<Notifications>,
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
            if let Some(choice) = self.restriction {
                profile.prefs.notifications = choice;
            }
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
    restriction: Option<Notifications>,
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
        if let Some(choice) = state.restriction.take() {
            return Some(Change::Restrict(choice));
        }
        state.next.take()
    }

    fn write(&self, mut profile: Profile, from: Revision) {
        let mut complete = true;
        let mut installed = None;
        loop {
            let next = self.next();
            let limiting = matches!(next, Some(Change::Restrict(_)));
            let success = match next {
                Some(Change::Restrict(choice)) => {
                    let ok = profile.save_limit(choice);
                    if ok {
                        installed = Some(choice);
                    }
                    ok
                }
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
            if !limiting || !current {
                complete &= success;
            }
            let mut queue = self.lock();
            // Another preference failing must not discard a queued opt-out
            // if the original file can still be confirmed.
            if current && (queue.restriction.is_some() || (limiting && queue.next.is_some())) {
                continue;
            }
            if success && queue.next.is_some() {
                continue;
            }
            queue.restriction = None;
            queue.next = None;
            queue.writing = false;
            queue.receipt = Some(Receipt {
                from,
                to: profile.storage.map(|(_, stamp)| stamp).filter(|_| current),
                prefs: display(profile.prefs, Preferences::default()),
                restriction: installed,
                complete,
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

    fn save_limit(&mut self, choice: Notifications) -> bool {
        if choice.allowed() || choice != choice.reviewed(self.prefs.notifications, false) {
            return false;
        }
        let prefs = Preferences {
            notifications: choice,
            ..self.prefs
        };
        Values::new(prefs, self.interval, self.rules.clone())
            .and_then(|next| {
                self.write(
                    next,
                    self.undo.clone(),
                    || true,
                    || true,
                    WriteKind::Display,
                    self.auto_updates,
                )
            })
            .is_ok()
    }

    #[cfg(windows)]
    pub(crate) fn requested_limit(&self) -> Option<Notifications> {
        *self
            .revisions
            .0
            .requested_limit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(windows)]
    pub(crate) fn queue_limit(&mut self, choice: Notifications) -> bool {
        if choice.allowed() || choice != choice.reviewed(self.prefs.notifications, false) {
            return false;
        }
        self.set_notices_muted(true);
        *self
            .revisions
            .0
            .requested_limit
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(choice);
        self.enqueue(Change::Restrict(choice))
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
            (Change::Restrict(choice), _) => state.restriction = Some(choice),
            (Change::Page(page), Some(Change::Display(prefs))) => prefs.reopen = page,
            (next, _) => state.next = Some(next),
        }
        state.due = Some(Instant::now() + MERGE);
        if state.restriction.is_some() {
            state.due = None;
        }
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
                    state.restriction = None;
                    state.receipt = Some(Receipt {
                        from,
                        to: None,
                        prefs: Preferences::default(),
                        restriction: None,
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
