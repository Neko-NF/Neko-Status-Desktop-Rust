//! The resident owns distinct slots for device pairing and account renewal.
//! Neither vault caches a reusable secret. Callers must clear the active identity,
//! cancel requests and drop their receipts *before* asking to forget a pairing.
use crate::protocol::{origin, valid_key};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(crate) mod account;
#[cfg(windows)]
mod win;

type Blob = Zeroizing<Vec<u8>>;
type Stamp = [u8; 32];

// A binary envelope keeps arbitrary visible ASCII keys (including quotes and
// backslashes) within the 2560-byte WinCred limit, even at the maximum lengths.
// The checksum catches accidental edits, not malicious writes by the same user.
const HEADER: &[u8] = b"NekoStatusDesktopRust\x01";

fn encode(site: &str, key: &str) -> Result<Blob, ()> {
    if origin(site).as_deref() != Some(site) || !valid_key(key) {
        return Err(());
    }
    let size = HEADER.len() + site.len() + 1 + key.len() + 32;
    if size > 2560 {
        return Err(());
    }
    let mut data = Blob::new(Vec::with_capacity(size));
    data.extend_from_slice(HEADER);
    data.extend_from_slice(site.as_bytes());
    data.push(0);
    data.extend_from_slice(key.as_bytes());
    let checksum = Sha256::digest(&*data);
    data.extend_from_slice(&checksum);
    Ok(data)
}

fn decode(blob: &[u8]) -> Option<Load> {
    let (body, checksum) = blob.split_at(blob.len().checked_sub(32)?);
    if &Sha256::digest(body)[..] != checksum {
        return None;
    }
    let text = std::str::from_utf8(body.strip_prefix(HEADER)?).ok()?;
    let (site, key) = text.split_once('\0')?;
    if origin(site).as_deref() != Some(site) || !valid_key(key) {
        return None;
    }
    Some(Load::Remembered {
        origin: site.to_owned(),
        key: key.to_owned(),
    })
}

// No Debug, serde or generic UI conversion for secret-bearing values.
pub enum Load {
    Empty,
    Remembered { origin: String, key: String },
    Locked,
}

enum State {
    Empty,
    Ready(Stamp),
    // A damaged but readable record can still be removed explicitly. An
    // inaccessible record cannot be identified safely and needs a fresh open.
    Locked(Option<Stamp>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    Interrupted,
    Storage,
    Unverified,
}

pub struct Vault {
    slot: Box<dyn Slot>,
    state: State,
}

trait Slot: Send + Sync {
    fn read(&self) -> Result<Option<Blob>, ()>;
    fn write(&mut self, blob: &mut [u8]) -> Result<(), ()>;
    fn delete(&mut self) -> Result<(), ()>;
    // Claiming a one-use renewal requires an actual deletion, unlike
    // forgetting a device for which an already empty slot is acceptable.
    fn delete_existing(&mut self) -> Result<(), ()> {
        self.delete()
    }
}

impl Vault {
    pub fn open() -> (Self, Load) {
        #[cfg(windows)]
        let slot = win::Target::new("Neko-NF/NekoStatusDesktopRust/device-v1");
        #[cfg(not(windows))]
        let slot = Unavailable;
        Self::load(slot)
    }

    fn load(slot: impl Slot + 'static) -> (Self, Load) {
        let (state, load) = match slot.read() {
            Ok(None) => (State::Empty, Load::Empty),
            Err(()) => (State::Locked(None), Load::Locked),
            Ok(Some(blob)) => {
                let stamp = Sha256::digest(&*blob).into();
                match decode(&blob) {
                    Some(load) => (State::Ready(stamp), load),
                    None => (State::Locked(Some(stamp)), Load::Locked),
                }
            }
        };
        (
            Self {
                slot: Box::new(slot),
                state,
            },
            load,
        )
    }

    /// A negative result invalidates the current grant. Never adopt new bytes
    /// during a running session, even if they would decode successfully.
    pub fn unchanged(&self) -> bool {
        match (&self.state, self.slot.read()) {
            (State::Empty, Ok(None)) => true,
            (State::Ready(expected), Ok(Some(blob))) => Sha256::digest(&*blob)[..] == *expected,
            _ => false,
        }
    }

    /// Pairing never overwrites an existing identity. WinCred has no atomic
    /// compare-and-swap. Serialize in the resident and recheck around mutations.
    pub fn save(
        &mut self,
        origin: &str,
        key: &str,
        valid: impl Fn() -> bool,
    ) -> Result<(), SaveError> {
        let mut blob = encode(origin, key).map_err(|_| SaveError::Storage)?;
        let expected = Sha256::digest(&*blob).into();
        if !matches!(self.state, State::Empty) || !self.unchanged() {
            return Err(SaveError::Storage);
        }
        // The preceding CredReadW can outlive the confirmation window.
        if !valid() {
            return Err(SaveError::Interrupted);
        }
        self.slot.write(&mut blob).map_err(|_| SaveError::Storage)?;
        self.state = State::Locked(Some(expected));
        if !matches!(self.slot.read(), Ok(Some(found)) if found == blob) {
            // Caller must attempt to roll back our exact stamp even when a
            // lock or timeout coincided with failed readback.
            return Err(SaveError::Unverified);
        }
        self.state = State::Ready(expected);
        Ok(())
    }

    /// A missing slot already satisfies the request. Never delete a replacement.
    pub fn forget(&mut self) -> Result<(), ()> {
        if let State::Ready(stamp) = self.state {
            self.state = State::Locked(Some(stamp));
        }
        if let Some(blob) = self.slot.read()? {
            let State::Locked(Some(expected)) = self.state else {
                return Err(());
            };
            if Sha256::digest(&*blob)[..] != expected {
                return Err(());
            }
            self.slot.delete()?;
            if self.slot.read()?.is_some() {
                return Err(());
            }
        }
        self.state = State::Empty;
        Ok(())
    }
}

#[cfg(not(windows))]
struct Unavailable;

#[cfg(not(windows))]
impl Slot for Unavailable {
    fn read(&self) -> Result<Option<Blob>, ()> {
        Err(())
    }
    fn write(&mut self, _: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    fn delete(&mut self) -> Result<(), ()> {
        Err(())
    }
}

#[cfg(test)]
impl Slot for Option<Blob> {
    fn read(&self) -> Result<Option<Blob>, ()> {
        Ok(self.clone())
    }
    fn write(&mut self, blob: &mut [u8]) -> Result<(), ()> {
        *self = Some(Blob::new(blob.to_vec()));
        Ok(())
    }
    fn delete(&mut self) -> Result<(), ()> {
        *self = None;
        Ok(())
    }
}

#[cfg(test)]
impl Vault {
    /// The caller supplies only a UUID, never a production credential name.
    #[cfg(windows)]
    pub(crate) fn test_target(id: uuid::Uuid) -> (Self, Load) {
        let name = format!("Neko-NF/NekoStatusDesktopRust/test-{id}");
        Self::load(win::Target::new(&name))
    }

    pub fn readback_failure(deny_delete: bool) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct InterruptedSlot {
            record: Option<Blob>,
            fail: AtomicBool,
            deny_delete: bool,
        }
        impl Slot for InterruptedSlot {
            fn read(&self) -> Result<Option<Blob>, ()> {
                if self.fail.swap(false, Ordering::AcqRel) {
                    Err(())
                } else {
                    self.record.read()
                }
            }
            fn write(&mut self, blob: &mut [u8]) -> Result<(), ()> {
                self.record.write(blob)?;
                self.fail.store(true, Ordering::Release);
                Ok(())
            }
            fn delete(&mut self) -> Result<(), ()> {
                if self.deny_delete {
                    Err(())
                } else {
                    self.record.delete()
                }
            }
        }
        Self::load(InterruptedSlot {
            record: None,
            fail: AtomicBool::new(false),
            deny_delete,
        })
        .0
    }

    pub fn fixture() -> Self {
        Self::load(None).0
    }

    pub fn reopen_for_test(&self) -> (Self, Load) {
        Self::load(self.slot.read().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: &str = "https://fixture.example";

    #[test]
    fn lost_focus_during_last_read_must_prevent_the_write() {
        let mut vault = Vault::fixture();
        assert_eq!(
            vault.save(SITE, "fixture-key", || false),
            Err(SaveError::Interrupted)
        );
        assert!(matches!(vault.reopen_for_test().1, Load::Empty));
    }

    #[test]
    fn restore_exact_pair_and_never_overwrite_it() {
        let mut vault = Vault::fixture();
        let key = "\\\"".repeat(1024);
        assert!(
            vault
                .save("https://fixture.example/", &key, || true)
                .is_err()
        );
        assert!(vault.save(SITE, "invalid key", || true).is_err());
        assert!(vault.unchanged());
        vault.save(SITE, &key, || true).unwrap();
        assert!(vault.unchanged());
        assert!(vault.save(SITE, "replacement", || true).is_err());
        let (mut vault, load) = vault.reopen_for_test();
        assert!(
            matches!(load, Load::Remembered {origin, key: saved} if origin==SITE && saved==key)
        );
        vault.forget().unwrap();
        assert!(matches!(vault.reopen_for_test().1, Load::Empty));
    }

    #[test]
    fn corrupt_record_is_preserved_until_forget_and_replacement_is_never_adopted() {
        let mut bytes = encode(SITE, "fixture-key").unwrap();
        bytes[HEADER.len() + 8] ^= 1; // another syntactically valid origin
        let (mut vault, status) = Vault::load(Some(bytes));
        assert!(matches!(status, Load::Locked));
        assert!(!vault.unchanged());
        assert!(vault.save(SITE, "new-fixture", || true).is_err());
        vault.forget().unwrap();
        vault.save(SITE, "fixture-key", || true).unwrap();
        let mut other = encode(SITE, "other-fixture").unwrap();
        vault.slot.write(&mut other).unwrap();
        assert!(!vault.unchanged());
        assert!(vault.forget().is_err());
        assert!(
            matches!(vault.reopen_for_test().1, Load::Remembered {key, ..} if key=="other-fixture")
        );
    }

    #[test]
    fn failed_readback_and_unconfirmed_delete_do_not_report_success() {
        #[derive(Default)]
        struct Unreliable {
            record: Option<Blob>,
            fail_read: std::sync::atomic::AtomicBool,
            deletes: u8,
        }
        impl Slot for Unreliable {
            fn read(&self) -> Result<Option<Blob>, ()> {
                if self
                    .fail_read
                    .swap(false, std::sync::atomic::Ordering::Relaxed)
                {
                    return Err(());
                }
                self.record.read()
            }

            fn write(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
                self.record.write(bytes)?;
                *self.fail_read.get_mut() = true;
                Ok(())
            }

            fn delete(&mut self) -> Result<(), ()> {
                self.deletes += 1;
                if self.deletes == 1 {
                    Ok(())
                } else {
                    self.record.delete()
                }
            }
        }

        let (mut vault, _) = Vault::load(Unreliable::default());
        assert_eq!(
            vault.save(SITE, "fixture-key", || true),
            Err(SaveError::Unverified)
        );
        assert!(!vault.unchanged());
        assert!(vault.forget().is_err());
        assert!(!vault.unchanged());
        assert!(matches!(vault.reopen_for_test().1, Load::Remembered { .. }));
        vault.forget().unwrap();
        assert!(vault.unchanged());
        assert!(matches!(vault.reopen_for_test().1, Load::Empty));
    }

    #[cfg(not(windows))]
    #[test]
    fn missing_platform_does_not_silently_persist_or_claim_deletion() {
        let (mut vault, status) = Vault::open();
        assert!(matches!(status, Load::Locked));
        assert_eq!(
            vault.save(SITE, "fixture-key", || true),
            Err(SaveError::Storage)
        );
        assert!(!vault.unchanged());
        assert!(vault.forget().is_err());
    }
}
