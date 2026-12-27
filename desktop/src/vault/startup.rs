//! The saved choice only authorizes offering a foreground countdown. The
//! resulting grant still needs a current device, settings and server binding.
//! Enrollment needs a fresh validation of this device followed by a
//! separate confirmation of the selected scope, cadence and duration.
use super::{Blob, Slot, Stamp, State, Vault, Version};
use crate::{
    preferences::{Profile, SCREENSHOT_SECONDS},
    privacy::{AppMode, Scope, Withdrawal},
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod publication;
pub(crate) use publication::Publication;

mod countdown;
pub(crate) use countdown::Countdown;

#[cfg(test)]
mod tests;

const HEADER: &[u8] = b"NekoStatusDesktopRust/Startup\x01";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub scope: Scope,
    pub minutes: u32,
    pub device_id: i32,
}

impl Plan {
    fn valid(self) -> bool {
        self.device_id > 0 && matches!(self.minutes, 15 | 30 | 60)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Busy,
    Changed,
    Interrupted,
    /// Do not promise either enablement or removal after an I/O failure.
    Unverified,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Choice {
    device: Stamp,
    settings: Stamp,
    screen_interval: Option<u32>,
    plan: Plan,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    choice: Choice,
    version: Version,
}

impl Ticket {
    pub(crate) fn includes_withdrawn(&self, changes: &[Withdrawal]) -> bool {
        let scope = self.choice.plan.scope;
        changes.iter().any(|&remove| scope.without(remove) != scope)
    }

    fn approved_by(&self, bytes: &[u8]) -> bool {
        self.version.binding().is_some_and(|value| value == bytes)
    }

    // Foreground half of a worker-verified file handoff.
    pub(crate) fn checked_plan(&self, profile: &Profile) -> Option<Plan> {
        (profile.ready_to_share() && !profile.rules_pending() && self.choice.matches(profile))
            .then_some(self.choice.plan)
    }

    pub fn plan(&self, profile: &Profile) -> Option<Plan> {
        (self.choice.matches(profile) && usable(profile)).then_some(self.choice.plan)
    }
}

fn usable(profile: &Profile) -> bool {
    profile.saved() && !profile.rules_pending() && profile.current()
}

fn settings_digest(profile: &Profile) -> Stamp {
    let mut h = Sha256::new().chain_update(profile.interval.to_le_bytes());
    for rule in &profile.rules {
        h.update((rule.len() as u64).to_le_bytes());
        h.update(rule.as_bytes());
    }
    h.finalize().into()
}

impl Choice {
    fn new(device: Stamp, plan: Plan, profile: &Profile) -> Self {
        Self {
            device,
            settings: settings_digest(profile),
            screen_interval: profile
                .prefs
                .screenshot
                .interval()
                .filter(|_| plan.scope.screen),
            plan,
        }
    }

    fn matches(&self, profile: &Profile) -> bool {
        (!self.plan.scope.any() || profile.interval < self.plan.minutes.saturating_mul(60))
            && *self == Self::new(self.device, self.plan, profile)
    }

    fn encode(self) -> Blob {
        // A fresh token prevents stale confirmations even when the same
        // scope is immediately saved again within one OS timestamp tick.
        let mut bytes = Blob::new(Vec::with_capacity(160));
        bytes.extend_from_slice(HEADER);
        bytes.extend_from_slice(Uuid::new_v4().as_bytes());
        bytes.extend_from_slice(&self.device);
        bytes.extend_from_slice(&self.settings);
        bytes.extend_from_slice(&self.plan.device_id.to_le_bytes());
        bytes.extend_from_slice(&self.screen_interval.unwrap_or(0).to_le_bytes());
        bytes.push(self.plan.minutes as u8);
        bytes.push(match self.plan.scope.app {
            AppMode::Off => 0,
            AppMode::Name => 1,
            AppMode::WithTitle => 2,
        });
        bytes.push(u8::from(self.plan.scope.screen));
        let sum = Sha256::digest(&*bytes);
        bytes.extend_from_slice(&sum);
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (body, sum) = bytes.split_at(bytes.len().checked_sub(32)?);
        if Sha256::digest(body)[..] != *sum {
            return None;
        }
        let (_, rest) = body.strip_prefix(HEADER)?.split_first_chunk::<16>()?;
        let (device, rest) = rest.split_first_chunk()?;
        let (settings, rest) = rest.split_first_chunk()?;
        let (id, rest) = rest.split_first_chunk()?;
        let (period, rest) = rest.split_first_chunk()?;
        let &[minutes, mode, screen @ 0..=1] = rest else {
            return None;
        };
        let app = match mode {
            0 => AppMode::Off,
            1 => AppMode::Name,
            2 => AppMode::WithTitle,
            _ => return None,
        };
        let screen = screen != 0;
        let screen_interval = match u32::from_le_bytes(*period) {
            0 => None,
            n if screen && SCREENSHOT_SECONDS.contains(&n) => Some(n),
            _ => return None,
        };
        let plan = Plan {
            minutes: minutes.into(),
            device_id: i32::from_le_bytes(*id),
            scope: Scope { app, screen },
        };
        plan.valid().then_some(Self {
            device: *device,
            settings: *settings,
            screen_interval,
            plan,
        })
    }
}

/// Keep the per-user device gate across a consent-relevant settings change.
/// Never call a vault writer while holding this guard, even on the same thread.
#[must_use]
pub struct Edit {
    #[cfg(all(windows, not(test)))]
    _guard: super::gate::Handle,
}

impl Edit {
    fn acquire() -> Result<Self, Error> {
        Ok(Self {
            #[cfg(all(windows, not(test)))]
            _guard: super::gate::acquire("Device").map_err(|_| Error::Busy)?,
        })
    }
}

// A failed removal may have taken effect. Require a fresh absence check.
// A known replacement must never be deleted by a stale confirmation.
fn erase(slot: &mut dyn Slot, same: impl FnOnce(&[u8], u64) -> bool) -> Result<bool, Error> {
    match slot.versioned() {
        Ok(None) => return Ok(true),
        Err(()) => return Ok(false),
        Ok(Some((bytes, written))) => {
            if !same(&bytes, written) {
                return Err(Error::Changed);
            }
        }
    }
    let _ = slot.delete();
    Ok(matches!(slot.read(), Ok(None)))
}

impl Vault {
    fn device_stamp(&self) -> Option<Stamp> {
        let State::Ready(version) = &self.state else {
            return None;
        };
        let binding = version.binding()?;
        #[cfg(windows)]
        let binding = Sha256::new()
            .chain_update(binding)
            .chain_update(super::win::installation()?)
            .finalize()
            .into();
        Some(binding)
    }

    /// Caller holds the device mutation gate. Do not adopt orphaned records
    /// when a new pairing happens to have the same key and timestamp.
    pub(super) fn clear_orphan(&mut self) -> Result<(), ()> {
        if self.slot.read()?.is_some() {
            return Err(());
        }
        self.erase_startup(None).map_err(|_| ())?;
        self.startup_slot.read()?.is_none().then_some(()).ok_or(())
    }

    // The WinCred write is only a proposal. This helper never authorizes use.
    fn candidate(&self) -> Result<Option<Ticket>, Error> {
        let Some((bytes, written)) = self.startup_slot.versioned().map_err(|_| Error::Busy)? else {
            return Ok(None);
        };
        let choice = Choice::decode(&bytes).ok_or(Error::Changed)?;
        if written == 0 || self.device_stamp() != Some(choice.device) || !self.unchanged() {
            return Err(Error::Changed);
        }
        Ok(Some(Ticket {
            choice,
            version: Version::read(&bytes, written),
        }))
    }

    // Menu refresh must not hold the device mutex during CredReadW. Keep
    // the expected version but read the live targets on the worker.
    pub(crate) fn startup_reader(
        &self,
    ) -> Result<impl FnOnce() -> Result<Option<Ticket>, Error> + Send + use<>, Error> {
        let reader = Self {
            slot: self.slot.read_handle().ok_or(Error::Busy)?,
            startup_slot: self.startup_slot.read_handle().ok_or(Error::Busy)?,
            approval: self.approval.read_handle().ok_or(Error::Busy)?,
            pairing: self.pairing.clone(),
            state: self.state,
        };
        Ok(move || reader.startup())
    }

    pub fn startup(&self) -> Result<Option<Ticket>, Error> {
        // Absence of either half is sufficient to establish that no choice
        // is enabled. A stale or interrupted proposal cannot start a grant.
        let candidate = self.candidate();
        if matches!(candidate, Ok(None)) {
            return Ok(None);
        }
        let Some(approval) = self.approval.read().map_err(|_| Error::Busy)? else {
            return Ok(None);
        };
        let ticket = candidate?.ok_or(Error::Changed)?;
        if !ticket.approved_by(&approval) {
            return Err(Error::Changed);
        }
        Ok(Some(ticket))
    }

    /// Recheck before validation, before collection and at dispatch.
    pub fn startup_current(&self, ticket: &Ticket) -> bool {
        matches!(self.startup(), Ok(Some(found)) if found == *ticket)
    }

    #[cfg(test)]
    pub(crate) fn fixture_startup(&mut self, plan: Plan) -> Ticket {
        let choice = Choice::new(self.device_stamp().unwrap(), plan, &Profile::default());
        self.create_startup(choice, || true).unwrap()
    }

    fn startup_choice(&self, plan: Plan, profile: &Profile) -> Result<Choice, Error> {
        if !plan.valid() || !usable(profile) {
            return Err(Error::Changed);
        }
        let choice = Choice::new(self.device_stamp().ok_or(Error::Changed)?, plan, profile);
        if !choice.matches(profile) {
            return Err(Error::Changed);
        }
        Ok(choice)
    }

    #[cfg(test)]
    pub fn remember_startup(
        &mut self,
        plan: Plan,
        profile: &Profile,
        valid: impl Fn() -> bool,
    ) -> Result<Ticket, Error> {
        let choice = self.startup_choice(plan, profile)?;
        let _edit = Edit::acquire()?;
        self.create_startup(choice, || valid() && usable(profile) && valid())
    }

    fn create_startup(
        &mut self,
        choice: Choice,
        valid: impl Fn() -> bool,
    ) -> Result<Ticket, Error> {
        self.propose(choice, valid, publication::write)
    }

    fn propose(
        &mut self,
        choice: Choice,
        valid: impl Fn() -> bool,
        publish: impl FnOnce(&mut dyn Slot, &Ticket) -> Result<(), Error>,
    ) -> Result<Ticket, Error> {
        let mut bytes = choice.encode();
        if self.device_stamp() != Some(choice.device)
            || self.startup()?.is_some()
            || !self.unchanged()
        {
            return Err(Error::Changed);
        }
        // Start from two empty slots. A failed narrowing can only leave the
        // original approval disabled, never re-approve an earlier proposal.
        if !erase(&mut *self.approval, |_, _| true)?
            || !erase(&mut *self.startup_slot, |_, _| true)?
        {
            return Err(Error::Unverified);
        }
        if !valid() {
            return Err(Error::Interrupted);
        }
        self.startup_slot
            .write(&mut bytes)
            .map_err(|_| Error::Unverified)?;
        let ticket = match self.candidate() {
            Ok(Some(ticket)) if ticket.version.stamp == Sha256::digest(&*bytes)[..] => ticket,
            _ => {
                let _ = erase(&mut *self.startup_slot, |found, _| {
                    found == bytes.as_slice()
                });
                return Err(Error::Unverified);
            }
        };
        // Confirm continued foreground consent after the slow WinCred call.
        // No matching registry value exists until that consent is observed.
        let failure = if !valid() {
            Error::Interrupted
        } else if !self.unchanged()
            || !matches!(self.candidate(), Ok(Some(ref found)) if found == &ticket)
            || !matches!(self.approval.read(), Ok(None))
        {
            Error::Changed
        } else if !valid() {
            Error::Interrupted
        } else if let Err(error) = publish(&mut *self.approval, &ticket) {
            error
        } else if !valid() {
            Error::Interrupted
        } else if !self.startup_current(&ticket) {
            Error::Unverified
        } else {
            return Ok(ticket);
        };
        if self.erase_startup(Some(&ticket)).is_err() {
            return Err(Error::Unverified);
        }
        Err(failure)
    }

    /// Explicitly invalidate this user's startup authorization, including
    /// malformed records, before changing the privacy settings or restoring
    /// a backup. Dropping Edit releases the gate and never restores consent.
    pub fn invalidate_startup(&mut self) -> Result<Edit, Error> {
        let edit = Edit::acquire()?;
        self.erase_startup(None)?;
        Ok(edit)
    }

    /// Keep the device gate until the settings revision is replaced. A
    /// newly enrolled choice must be reviewed before we can clear it.
    pub(crate) fn disable_for_edit(
        &mut self,
        expected: Option<&Ticket>,
        valid: impl Fn() -> bool,
    ) -> Result<Edit, Error> {
        let edit = Edit::acquire()?;
        if !valid() {
            return Err(Error::Interrupted);
        }
        if !matches!(self.state, State::Locked(_)) && !self.unchanged() {
            return Err(Error::Changed);
        }
        if let Some(current) = self.startup()?
            && expected != Some(&current)
        {
            return Err(Error::Changed);
        }
        if !valid() {
            return Err(Error::Interrupted);
        }
        self.erase_startup_while(expected, valid)?;
        Ok(edit)
    }

    pub fn forget_startup(&mut self, ticket: &Ticket) -> Result<(), Error> {
        let _edit = Edit::acquire()?;
        self.remove_startup(ticket).map(drop)
    }

    // If one store cannot be read, remove the other half only after
    // comparing it to this ticket. Never build a new plan after an
    // incomplete read: the user may already have stopped automatic sharing.
    fn remove_startup(&mut self, ticket: &Ticket) -> Result<bool, Error> {
        let active = match self.startup() {
            Ok(None) => return Ok(false),
            Ok(Some(current)) if current == *ticket => true,
            Err(Error::Busy) => false,
            _ => return Err(Error::Changed),
        };
        self.erase_startup(Some(ticket))?;
        Ok(active)
    }

    // Disable the independent commit first. If that store is read-only,
    // verified deletion of the proposal is also sufficient. Both can fail,
    // in which case callers must not claim automatic sharing is disabled.
    pub(super) fn erase_startup(&mut self, expected: Option<&Ticket>) -> Result<(), Error> {
        self.erase_startup_while(expected, || true)
    }

    fn erase_startup_while(
        &mut self,
        expected: Option<&Ticket>,
        valid: impl Fn() -> bool,
    ) -> Result<(), Error> {
        let disabled = erase(&mut *self.approval, |bytes, _| {
            expected.is_none_or(|t| t.approved_by(bytes)) && valid()
        })?;
        let removed = erase(&mut *self.startup_slot, |bytes, written| {
            expected.is_none_or(|t| t.version.matches(bytes, written)) && valid()
        })?;
        (disabled || removed).then_some(()).ok_or(Error::Unverified)
    }

    /// Stop the live grant on failure. Only the remembered subset is narrowed.
    #[cfg(test)]
    pub fn narrow_startup(&mut self, ticket: &Ticket, remove: Withdrawal) -> Result<Ticket, Error> {
        self.reduce_startup(ticket, &[remove], || true)
    }

    pub(crate) fn reduce_startup(
        &mut self,
        ticket: &Ticket,
        changes: &[Withdrawal],
        valid: impl Fn() -> bool,
    ) -> Result<Ticket, Error> {
        let _edit = Edit::acquire()?;
        if !valid() {
            return Err(Error::Interrupted);
        }
        let mut choice = ticket.choice;
        for &remove in changes {
            choice.plan.scope = choice.plan.scope.without(remove);
        }
        if choice == ticket.choice {
            return self
                .startup_current(ticket)
                .then(|| ticket.clone())
                .ok_or(Error::Changed);
        }
        if !choice.plan.scope.screen {
            choice.screen_interval = None;
        }
        if !self.remove_startup(ticket)? {
            return Err(Error::Interrupted);
        }
        let next = self.create_startup(choice, &valid)?;
        // The final WinCred read may outlast the whole batch, including
        // later clicks. Do not leave an intermediate scope approved.
        if !valid() {
            self.erase_startup(Some(&next))?;
            return Err(Error::Interrupted);
        }
        Ok(next)
    }
}
