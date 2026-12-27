//! Only the foreground window can publish an enrollment. It keeps a handle
//! to revoke this exact approval until the worker verifies both stores.
use super::*;
use std::sync::Arc;

pub(super) fn write(slot: &mut dyn Slot, ticket: &Ticket) -> Result<(), Error> {
    let mut binding = ticket.version.binding().ok_or(Error::Unverified)?;
    slot.write(&mut binding).map_err(|_| Error::Unverified)
}

pub(crate) struct Publication {
    approval: Box<dyn Slot>,
    ticket: Ticket,
    pending: bool,
    _edit: Arc<Edit>,
}

impl Publication {
    pub(crate) fn publish(
        &mut self,
        profile: &Profile,
        plan: Plan,
        valid: impl Fn() -> bool,
    ) -> Result<(), Error> {
        if self.pending || !valid() || self.ticket.checked_plan(profile) != Some(plan) || !valid() {
            return Err(Error::Interrupted);
        }
        // Even a failed write may have reached the registry.
        self.pending = true;
        write(&mut *self.approval, &self.ticket)?;
        valid().then_some(()).ok_or(Error::Interrupted)
    }

    pub(crate) fn finish(&mut self, observed: &Ticket, accept: impl FnOnce() -> bool) -> bool {
        if !self.pending || *observed != self.ticket || !accept() {
            return false;
        }
        self.pending = false;
        true
    }

    pub(crate) fn retract(&mut self) -> Result<(), Error> {
        if std::mem::take(&mut self.pending) {
            let removed = erase(&mut *self.approval, |bytes, _| {
                self.ticket.approved_by(bytes)
            })?;
            if !removed {
                return Err(Error::Unverified);
            }
        }
        Ok(())
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        let _ = self.retract();
    }
}

impl Vault {
    pub(crate) fn enroll_startup(
        &mut self,
        plan: Plan,
        profile: &Profile,
        valid: impl Fn() -> bool,
        offer: impl FnOnce(Publication) -> Result<(), Error>,
        deliver: impl FnOnce(Ticket) -> bool,
    ) -> Result<(), Error> {
        let choice = self.startup_choice(plan, profile)?;
        let edit = Arc::new(Edit::acquire()?);
        let ticket = self.propose(
            choice,
            || valid() && usable(profile) && valid(),
            |approval, ticket| {
                offer(Publication {
                    approval: approval.approval_handle().ok_or(Error::Unverified)?,
                    ticket: ticket.clone(),
                    pending: false,
                    _edit: edit.clone(),
                })
            },
        )?;
        if valid()
            && ticket.plan(profile) == Some(plan)
            && self.startup_current(&ticket)
            && valid()
            && deliver(ticket.clone())
        {
            return Ok(());
        }
        // The view may have closed after the last WinCred read. Keep the
        // writer gate while withdrawing both halves of an unclaimed grant.
        self.erase_startup(Some(&ticket))?;
        Err(Error::Unverified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::startup::tests::Shared;

    fn pending() -> (Shared, Publication) {
        let mut vault = Vault::fixture();
        vault
            .save("https://fixture.example", "fixture-key", || true)
            .unwrap();
        let ticket = vault.fixture_startup(Plan {
            scope: Default::default(),
            minutes: 15,
            device_id: 27,
        });
        let mut slot = Shared::default();
        write(&mut slot, &ticket).unwrap();
        let publication = Publication {
            approval: slot.approval_handle().unwrap(),
            ticket,
            pending: true,
            _edit: Arc::new(Edit::acquire().unwrap()),
        };
        (slot, publication)
    }

    #[test]
    fn losing_the_foreground_owner_removes_only_its_unverified_approval() {
        let (slot, publication) = pending();
        assert!(slot.read().unwrap().is_some());
        drop(publication);
        assert!(slot.read().unwrap().is_none());

        let (mut slot, mut publication) = pending();
        let (_, replacement) = pending();
        write(&mut slot, &replacement.ticket).unwrap();
        assert!(!publication.finish(&replacement.ticket, || unreachable!()));
        assert_eq!(publication.retract(), Err(Error::Changed));
        assert!(
            replacement
                .ticket
                .approved_by(&slot.read().unwrap().unwrap())
        );
    }

    #[test]
    fn approval_is_withdrawn_if_the_worker_no_longer_accepts_confirmation() {
        let (slot, mut publication) = pending();
        let ticket = publication.ticket.clone();
        assert!(!publication.finish(&ticket, || false));
        drop(publication);
        assert!(slot.read().unwrap().is_none());
    }

    #[test]
    fn only_the_matching_confirmation_can_disarm_rollback() {
        let (slot, mut publication) = pending();
        let ticket = publication.ticket.clone();
        assert!(publication.finish(&ticket, || true));
        assert!(!publication.finish(&ticket, || true));
        drop(publication);
        assert!(ticket.approved_by(&slot.read().unwrap().unwrap()));
    }
}
