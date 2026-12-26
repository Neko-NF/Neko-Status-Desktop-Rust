//! A click stops the old worker before any storage access. The resident
//! serializes edits for that grant, including while its window is closed.
use super::*;
use crate::vault::startup::Ticket;

const WAIT: Duration = Duration::from_secs(8);

pub(super) struct Batch {
    latest: Arc<Grant>,
    changes: Vec<Withdrawal>,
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
            batch.changes.push(remove);
            batch.latest = reduced;
            return true;
        }
        data.narrowing = Some(Batch {
            latest: reduced,
            changes: vec![remove],
            started: Instant::now(),
            wall: SystemTime::now(),
        });
        // A second click can follow a verified write before the panel
        // displays its receipt. Only continue from this grant's version.
        let expected = data.manual_ticket.take().or(expected);
        let state = self.state.clone();
        if thread::Builder::new()
            .name("narrow-startup".into())
            .spawn(move || drain(state, id, expected))
            .is_err()
        {
            data.fail_narrowing();
            return false;
        }
        true
    }
}

fn drain(state: Arc<Mutex<Ledger>>, id: uuid::Uuid, mut expected: Option<Ticket>) {
    let valid = || {
        lock(&state)
            .narrowing
            .as_ref()
            .is_some_and(|batch| batch.latest.id == id && batch.timely())
    };
    loop {
        let (grant, changes) = {
            let mut data = lock(&state);
            data.expire_narrowing();
            let Some(batch) = data.narrowing.as_mut().filter(|b| b.latest.id == id) else {
                return;
            };
            (batch.latest.clone(), std::mem::take(&mut batch.changes))
        };
        let result = grant.reduce_startup(&changes, &mut expected, valid);
        let mut data = lock(&state);
        let Some(batch) = data.narrowing.as_ref().filter(|b| b.latest.id == id) else {
            return;
        };
        if result.is_err() || !batch.timely() {
            data.fail_narrowing();
            return;
        }
        if !batch.changes.is_empty() {
            continue;
        }
        data.narrowing = None;
        // Pause, expiry and session changes are terminal for this grant.
        // Completing a withdrawal never creates or reactivates a grant.
        if !data.current(&grant) {
            return;
        }
        if grant.startup.is_none() {
            data.manual_ticket = expected;
        }
        drop(data);
        schedule(state, grant);
        return;
    }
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
