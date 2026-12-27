//! One-use account renewals are separate from device credentials. Opening
//! the slot never logs in. Only a confirmed deletion may release the secret.
use super::{Blob, Slot, Stamp};
use crate::protocol::account::Renewal;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

const HEADER: &[u8] = b"NekoStatusDesktopRust/Account\x01";
const MAX_BLOB: usize = 2560;

pub enum AccountLoad {
    Empty,
    Remembered {
        origin: String,
        uid: i32,
        expires: i64,
    },
    Locked,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AccountError {
    /// No mutation, or a cancelled save was verified rolled back.
    Interrupted,
    /// Could not obtain exclusive mutation access. Nothing was changed.
    Busy,
    /// Unreadable, changed, absent, or a replacement for another login.
    Locked,
    /// The old value was removed before cancellation. Sign in again.
    Removed,
    /// A mutation or its readback failed. Never reuse the affected token.
    Unverified,
}

enum State {
    Empty,
    Ready(Stamp),
    Taken { account: Stamp, consumed: Stamp },
    Locked,
}

pub struct AccountVault {
    slot: Box<dyn Slot>,
    state: State,
}

fn stamp(bytes: &[u8]) -> Stamp {
    Sha256::digest(bytes).into()
}

// An account can rotate its own credential, not switch origin, UID or
// client identity in the middle of an operation.
fn binding(r: &Renewal) -> Stamp {
    Sha256::new()
        .chain_update(r.uid().to_le_bytes())
        .chain_update(r.instance().as_bytes())
        .chain_update(r.origin().as_bytes())
        .finalize()
        .into()
}

fn encode(r: &Renewal) -> Result<Blob, AccountError> {
    // Renewal::restore validates all fields. Allocate once to avoid leaving
    // discarded copies of the secret on a resize.
    let len = HEADER.len() + 4 + 16 + 8 + r.origin().len() + 1 + r.token().len() + 32;
    if len > MAX_BLOB {
        return Err(AccountError::Locked);
    }
    let mut bytes = Blob::new(Vec::with_capacity(len));
    bytes.extend_from_slice(HEADER);
    bytes.extend_from_slice(&r.uid().to_le_bytes());
    bytes.extend_from_slice(r.instance().as_bytes());
    bytes.extend_from_slice(&r.expires().to_le_bytes());
    bytes.extend_from_slice(r.origin().as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(r.token().as_bytes());
    let checksum = stamp(&bytes);
    bytes.extend_from_slice(&checksum);
    Ok(bytes)
}

// The checksum detects accidental changes. Other processes running as the
// same Windows user are not a separate security boundary.
fn decode(blob: &[u8]) -> Option<Renewal> {
    if blob.len() > MAX_BLOB {
        return None;
    }
    let (body, checksum) = blob.split_at(blob.len().checked_sub(32)?);
    if stamp(body) != checksum {
        return None;
    }
    let (uid, data) = body.strip_prefix(HEADER)?.split_first_chunk()?;
    let (instance, data) = data.split_first_chunk()?;
    let (expires, text) = data.split_first_chunk()?;
    let (site, secret) = std::str::from_utf8(text).ok()?.split_once('\0')?;
    Renewal::restore(
        site,
        i32::from_le_bytes(*uid),
        Uuid::from_bytes(*instance),
        i64::from_le_bytes(*expires),
        Zeroizing::new(secret.to_owned()),
    )
}

pub(crate) struct Witness(Stamp);

impl Witness {
    pub(crate) fn current(&self) -> bool {
        #[cfg(windows)]
        let slot = super::win::Target::new("Neko-NF/NekoStatusDesktopRust/account-v1");
        #[cfg(not(windows))]
        let slot = super::Unavailable;
        matches!(slot.read(), Ok(Some(blob)) if stamp(&blob) == self.0)
    }
}

impl AccountVault {
    pub(crate) fn witness(&self) -> Option<Witness> {
        match &self.state {
            State::Ready(expected) => Some(Witness(*expected)),
            _ => None,
        }
    }

    pub fn open() -> (Self, AccountLoad) {
        #[cfg(windows)]
        let slot = super::win::Target::new("Neko-NF/NekoStatusDesktopRust/account-v1");
        #[cfg(not(windows))]
        let slot = super::Unavailable;
        Self::load(slot)
    }

    fn load(slot: impl Slot + 'static) -> (Self, AccountLoad) {
        let (state, status) = match slot.read() {
            Ok(None) => (State::Empty, AccountLoad::Empty),
            Ok(Some(blob)) if let Some(r) = decode(&blob) => (
                State::Ready(stamp(&blob)),
                AccountLoad::Remembered {
                    origin: r.origin().to_owned(),
                    uid: r.uid(),
                    expires: r.expires(),
                },
            ),
            _ => (State::Locked, AccountLoad::Locked),
        };
        (
            Self {
                slot: Box::new(slot),
                state,
            },
            status,
        )
    }

    /// Used on the worker before dispatching an existing bearer and again
    /// before accepting its response. Never release a changed record.
    pub fn unchanged(&self) -> bool {
        matches!(&self.state, State::Ready(expected)
            if matches!(self.slot.read(), Ok(Some(found)) if stamp(&found) == *expected))
    }

    /// Destructive read for a confirmed refresh, sign-out or local removal.
    /// A cancellation after deletion must never put a possibly used value back.
    pub fn take_while(
        &mut self,
        valid: impl Fn() -> bool,
        current: impl Fn() -> bool,
    ) -> Result<Renewal, AccountError> {
        let State::Ready(expected) = self.state else {
            return Err(AccountError::Locked);
        };
        if !valid() {
            return Err(AccountError::Interrupted);
        }
        #[cfg(all(windows, not(test)))]
        let _guard = super::gate::acquire("Account").map_err(|_| AccountError::Busy)?;
        let Some(blob) = self.current()? else {
            self.state = State::Locked;
            return Err(AccountError::Locked);
        };
        if stamp(&blob) != expected {
            self.state = State::Locked;
            return Err(AccountError::Locked);
        }
        let r = decode(&blob).ok_or(AccountError::Locked)?;
        if !valid() {
            return Err(AccountError::Interrupted);
        }
        if !self.unchanged() {
            self.state = State::Locked;
            return Err(AccountError::Locked);
        }
        // The final identity check can itself outlive cancellation. Check
        // the stop flag and clocks without another blocking desktop query.
        if !current() {
            return Err(AccountError::Interrupted);
        }
        self.state = State::Locked;
        self.erase()?;
        if !valid() {
            return Err(AccountError::Removed);
        }
        self.state = State::Taken {
            account: binding(&r),
            consumed: stamp(r.token().as_bytes()),
        };
        Ok(r)
    }

    fn current(&mut self) -> Result<Option<Blob>, AccountError> {
        self.slot.read().map_err(|_| {
            self.state = State::Locked;
            AccountError::Busy
        })
    }

    fn erase(&mut self) -> Result<(), AccountError> {
        self.slot
            .delete_existing()
            .map_err(|_| AccountError::Unverified)?;
        match self.slot.read() {
            Ok(None) => Ok(()),
            _ => Err(AccountError::Unverified),
        }
    }

    /// Save only after explicit consent. Drop the caller's copy immediately
    /// on success. A new login after a rotation must open a fresh empty vault.
    pub fn save_while(
        &mut self,
        r: &Renewal,
        valid: impl Fn() -> bool,
        current: impl Fn() -> bool,
    ) -> Result<(), AccountError> {
        match self.state {
            State::Empty => {}
            State::Taken { account, consumed }
                if account == binding(r) && consumed != stamp(r.token().as_bytes()) => {}
            _ => return Err(AccountError::Locked),
        }
        if !valid() {
            return Err(AccountError::Interrupted);
        }
        let mut bytes = encode(r)?;
        let expected = stamp(&bytes);
        #[cfg(all(windows, not(test)))]
        let _guard = super::gate::acquire("Account").map_err(|_| AccountError::Busy)?;
        if self.current()?.is_some() {
            self.state = State::Locked;
            return Err(AccountError::Locked);
        }
        if !valid() {
            return Err(AccountError::Interrupted);
        }
        if self.current()?.is_some() {
            self.state = State::Locked;
            return Err(AccountError::Locked);
        }
        if !current() {
            return Err(AccountError::Interrupted);
        }
        self.state = State::Locked;
        self.slot
            .write(&mut bytes)
            .map_err(|_| AccountError::Unverified)?;
        if !matches!(self.slot.read(), Ok(Some(found)) if stamp(&found) == expected) {
            return Err(AccountError::Unverified);
        }
        if !valid() {
            // The cancellation check can itself block. Revalidate our exact
            // write before cleanup rather than deleting an external change.
            if !matches!(self.slot.read(), Ok(Some(found)) if stamp(&found) == expected) {
                return Err(AccountError::Unverified);
            }
            self.erase()?;
            return Err(AccountError::Interrupted);
        }
        self.state = State::Ready(expected);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
