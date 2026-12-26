//! A click stops the old worker before any storage access. The resident
//! serializes edits for that grant, including while its window is closed.
use super::*;
use crate::vault::startup::Ticket;

const WAIT: Duration = Duration::from_secs(8);

pub(super) struct Batch {
    latest: Arc<Grant>,
    more: mpsc::Sender<Withdrawal>,
    started: Instant,
    wall: SystemTime,
}

impl Batch {
    fn timely(&self) -> bool {
        self.started.elapsed() < WAIT && self.wall.elapsed().is_ok_and(|age| age < WAIT)
    }
}

impl Ledger {
    fn fail_narrowing(&mut self) {
        self.narrowing = None;
        self.scope_unconfirmed = true;
        self.halt(Stage::ScopeFailure);
    }

    pub(super) fn expire_narrowing(&mut self) {
        if self.narrowing.as_ref().is_some_and(|batch| !batch.timely()) {
            self.fail_narrowing();
        }
    }
}

impl Sharing {
    pub(crate) fn narrowing(&self) -> bool {
        let mut data = lock(&self.state);
        data.expire_narrowing();
        data.narrowing.is_some()
    }

    pub(crate) fn scope_unconfirmed(&self) -> bool {
        lock(&self.state).scope_unconfirmed
    }

    pub(crate) fn cleared_startup(&mut self) {
        lock(&self.state).cleared_startup();
    }

    pub(crate) fn revoke(
        &mut self,
        id: uuid::Uuid,
        remove: Withdrawal,
        expected: Option<Ticket>,
    ) -> bool {
        let mut data = lock(&self.state);
        let Some(reduced) = data.narrow(id, remove) else {
            return false;
        };
        if !guard::watch(&reduced.stop, reduced.epoch) || !publish_scope(&reduced) {
            data.halt(Stage::Paused);
        }
        if let Some(batch) = &mut data.narrowing {
            // Each item strictly reduces the live scope (at most three).
            if batch.more.send(remove).is_err() {
                data.fail_narrowing();
                return false;
            }
            batch.latest = reduced;
            return true;
        }
        let (more, additional) = mpsc::channel();
        data.narrowing = Some(Batch {
            latest: reduced.clone(),
            more,
            started: Instant::now(),
            wall: SystemTime::now(),
        });
        // A second click can follow a verified write before the panel
        // displays its receipt. Only continue from this grant's version.
        let expected = data.manual_ticket.take().or(expected);
        let state = self.state.clone();
        let (pending, done) = mpsc::channel();
        if thread::Builder::new()
            .name("narrow-startup".into())
            .spawn(move || {
                let next = drain(&state, reduced, expected, remove, additional);
                drop(pending);
                if let Some(grant) = next {
                    schedule(state, grant);
                }
            })
            .is_err()
        {
            data.fail_narrowing();
            return false;
        }
        self.withdrawal_done = Some(done);
        true
    }

    pub(crate) fn finish_withdrawal(&mut self, left: Duration) {
        // Disconnect signals completion of storage work, not scheduled reports.
        if let Some(done) = self.withdrawal_done.take() {
            let _ = done.recv_timeout(left);
        }
    }
}

fn drain(
    state: &Mutex<Ledger>,
    mut grant: Arc<Grant>,
    mut expected: Option<Ticket>,
    first: Withdrawal,
    additional: mpsc::Receiver<Withdrawal>,
) -> Option<Arc<Grant>> {
    let id = grant.id;
    // The resident can time out and drop its batch while Windows is still
    // reading. Retain all explicit withdrawals, including undelivered clicks.
    let mut changes = vec![first];
    let valid = || {
        lock(state)
            .narrowing
            .as_ref()
            .is_some_and(|batch| batch.latest.id == id && batch.timely())
    };
    loop {
        {
            let mut data = lock(state);
            data.expire_narrowing();
            let Some(batch) = data.narrowing.as_ref().filter(|b| b.latest.id == id) else {
                break;
            };
            grant = batch.latest.clone();
            changes.extend(additional.try_iter());
        }
        let result = grant.reduce_startup(&changes, &mut expected, valid);
        let mut data = lock(state);
        let Some(batch) = data.narrowing.as_ref().filter(|b| b.latest.id == id) else {
            break;
        };
        if result.is_err() || !batch.timely() {
            data.fail_narrowing();
            break;
        }
        if !Arc::ptr_eq(&grant, &batch.latest) {
            continue;
        }
        data.narrowing = None;
        // Pause, expiry and session changes are terminal for this grant.
        // Completing a withdrawal never creates or reactivates a grant.
        if !data.current(&grant) {
            return None;
        }
        if grant.startup.is_none() {
            data.manual_ticket = expected;
        }
        return Some(grant);
    }
    changes.extend(additional.try_iter());
    // No ledger lock during cleanup. An intermediate approval can still
    // contain a later withdrawal, even if the first edit was a no-op.
    let ticket = match &grant.startup {
        Some(resume) => resume.ticket.lock().ok().map(|t| t.clone()),
        None => expected,
    };
    if let Some(ticket) = ticket
        && ticket.includes_withdrawn(&changes)
        && let Ok(mut vault) = grant.vault.lock()
    {
        let _ = vault.forget_startup(&ticket);
    }
    None
}

impl Grant {
    fn reduce_startup(
        &self,
        changes: &[Withdrawal],
        expected: &mut Option<Ticket>,
        valid: impl Fn() -> bool,
    ) -> Result<(), ()> {
        let mut vault = self.vault.lock().map_err(|_| ())?;
        if !valid() {
            return Err(());
        }
        if let Some(resume) = &self.startup {
            let mut ticket = resume.ticket.lock().map_err(|_| ())?;
            *ticket = vault
                .reduce_startup(&ticket, changes, valid)
                .map_err(|_| ())?;
        } else if let Some(ticket) = expected {
            *ticket = vault
                .reduce_startup(ticket, changes, valid)
                .map_err(|_| ())?;
        } else if !matches!(vault.startup(), Ok(None)) {
            // A manual grant must never rewrite an unseen or newer choice.
            return Err(());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy::AppMode;

    #[test]
    fn a_late_second_click_still_withdraws_the_matching_intermediate_choice() {
        for (automatic, another, screen) in [
            (true, false, true),
            (false, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            let mut grant = Arc::try_unwrap(super::super::tests::automatic())
                .ok()
                .unwrap();
            let mut vault = grant.vault.lock().unwrap();
            let old = vault.startup().unwrap().unwrap();
            let first = vault.narrow_startup(&old, Withdrawal::Title).unwrap();
            let ticket = if automatic {
                *grant.startup.as_ref().unwrap().ticket.lock().unwrap() = first.clone();
                None
            } else {
                grant.startup = None;
                Some(first.clone())
            };
            let replacement = if another {
                vault.forget_startup(&first).unwrap();
                Some(vault.fixture_startup(crate::vault::startup::Plan {
                    device_id: 81,
                    scope: Scope {
                        app: AppMode::Name,
                        screen: true,
                    },
                    minutes: 15,
                }))
            } else {
                None
            };
            let shared = grant.vault.clone();
            drop(vault);
            // The UI has timed out and discarded the batch. The worker
            // returns from its first read with another intent still queued.
            let (more, received) = mpsc::channel();
            if screen {
                more.send(Withdrawal::Screen).unwrap();
            }
            drop(more);
            let ledger = Mutex::new(Ledger::default());
            assert!(
                drain(
                    &ledger,
                    Arc::new(grant),
                    ticket,
                    Withdrawal::Title,
                    received
                )
                .is_none()
            );
            let vault = shared.lock().unwrap();
            assert!(vault.unchanged());
            match replacement {
                Some(new) => assert!(vault.startup_current(&new)),
                None if !screen => assert!(vault.startup_current(&first)),
                None => assert!(vault.startup().unwrap().is_none()),
            }
        }
    }

    #[test]
    fn exit_allows_an_in_progress_withdrawal_to_finish_without_restarting_reports() {
        let grant = super::super::tests::automatic();
        let mut sharing = Sharing::default();
        let vault = grant.vault.lock().unwrap();
        let first = vault.startup().unwrap().unwrap();
        assert!(lock(&sharing.state).begin(grant.clone()));
        assert!(sharing.revoke(grant.id, Withdrawal::Screen, None));
        sharing.pause();
        assert!(vault.startup_current(&first));
        drop(vault);
        sharing.finish_withdrawal(EXIT_WAIT);
        assert!(!sharing.narrowing() && !sharing.active());
        let vault = grant.vault.lock().unwrap();
        let final_choice = vault.startup().unwrap().unwrap();
        assert!(!final_choice.includes_withdrawn(&[Withdrawal::Screen]));
        assert!(final_choice.includes_withdrawn(&[Withdrawal::Title]));
    }
}
