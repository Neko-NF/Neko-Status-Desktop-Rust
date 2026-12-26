//! Device pairing, opted-in startup and account renewal use separate slots.
//! Neither vault caches a reusable secret. Callers must clear the active identity,
//! cancel requests and drop their receipts *before* asking to forget a pairing.
use crate::protocol::{origin, valid_key};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(crate) mod account;
#[cfg(all(windows, not(test)))]
mod gate;

#[cfg(all(windows, not(test)))]
pub(crate) fn settings_writer() -> Result<std::os::windows::io::OwnedHandle, ()> {
    gate::acquire("Settings")
}

pub(crate) mod pairing;
pub(crate) mod servers;
pub(crate) mod startup;
#[cfg(windows)]
mod win;

type Blob = Zeroizing<Vec<u8>>;
type Stamp = [u8; 32];

// A binary envelope keeps arbitrary visible ASCII keys (including quotes and
// backslashes) within the 2560-byte WinCred limit, even at the maximum lengths.
// The checksum catches accidental edits, not malicious writes by the same user.
const HEADER: &[u8] = b"NekoStatusDesktopRust\x01";

#[cfg(test)]
fn encode(site: &str, key: &str) -> Result<Blob, ()> {
    encode_record(HEADER, &[], site, key)
}

fn encode_record(header: &[u8], nonce: &[u8], site: &str, key: &str) -> Result<Blob, ()> {
    if origin(site).as_deref() != Some(site) || !valid_key(key) {
        return Err(());
    }
    let size = header.len() + nonce.len() + site.len() + 1 + key.len() + 32;
    if size > 2560 {
        return Err(());
    }
    let mut data = Blob::new(Vec::with_capacity(size));
    data.extend_from_slice(header);
    data.extend_from_slice(nonce);
    data.extend_from_slice(site.as_bytes());
    data.push(0);
    data.extend_from_slice(key.as_bytes());
    let checksum = Sha256::digest(&*data);
    data.extend_from_slice(&checksum);
    Ok(data)
}

fn decode(blob: &[u8]) -> Option<Load> {
    decode_record(HEADER, 0, blob)
}

fn decode_record(header: &[u8], nonce: usize, blob: &[u8]) -> Option<Load> {
    let (body, checksum) = blob.split_at(blob.len().checked_sub(32)?);
    if &Sha256::digest(body)[..] != checksum {
        return None;
    }
    let text = std::str::from_utf8(body.strip_prefix(header)?.get(nonce..)?).ok()?;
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

// LastWritten distinguishes a replacement even if it contains the same key.
// It is unknown only between a successful write and verified readback.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    stamp: Stamp,
    written: Option<u64>,
}

impl Version {
    fn read(blob: &[u8], written: u64) -> Self {
        Self {
            stamp: Sha256::digest(blob).into(),
            written: Some(written),
        }
    }

    fn binding(self) -> Option<Stamp> {
        let written = self.written.filter(|t| *t != 0)?;
        Some(
            Sha256::new()
                .chain_update(self.stamp)
                .chain_update(written.to_le_bytes())
                .finalize()
                .into(),
        )
    }

    fn matches(self, blob: &[u8], written: u64) -> bool {
        self.written.is_none_or(|t| t == written) && self.stamp == Sha256::digest(blob)[..]
    }
}

#[derive(Clone, Copy)]
enum State {
    Empty,
    Ready(Version),
    // A damaged but readable record can still be removed explicitly. An
    // inaccessible record cannot be identified safely and needs a fresh open.
    Locked(Option<Version>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    Interrupted,
    Storage,
    Unverified,
    Changed,
}

pub struct Vault {
    slot: Box<dyn Slot>,
    startup_slot: Box<dyn Slot>,
    approval: Box<dyn Slot>,
    pairing: pairing::Marker,
    state: State,
}

trait Slot: Send + Sync {
    // A second handle to the same target, never a copy of the credential.
    fn read_handle(&self) -> Option<Box<dyn Slot>> {
        None
    }
    // A separate, revocable commit handle exists only for startup approval.
    fn approval_handle(&self) -> Option<Box<dyn Slot>> {
        None
    }
    fn read(&self) -> Result<Option<Blob>, ()>;
    fn versioned(&self) -> Result<Option<(Blob, u64)>, ()> {
        self.read().map(|result| result.map(|blob| (blob, 1)))
    }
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
        let slots = (
            win::Target::new("Neko-NF/NekoStatusDesktopRust/device-v1"),
            win::Target::new("Neko-NF/NekoStatusDesktopRust/startup-v1"),
            win::Approval::current_user(),
        );
        #[cfg(not(windows))]
        let slots = (Unavailable, Unavailable, Unavailable);
        #[cfg(windows)]
        let pairing = pairing::Marker::new(win::Approval::current_user().for_device());
        #[cfg(not(windows))]
        let pairing = pairing::Marker::new(Unavailable);
        Self::with_marker(slots.0, slots.1, slots.2, pairing)
    }

    #[cfg(test)]
    fn load(slot: impl Slot + 'static) -> (Self, Load) {
        Self::with_slots(slot, None, None)
    }

    #[cfg(test)]
    fn with_slots(
        slot: impl Slot + 'static,
        startup: impl Slot + 'static,
        approval: impl Slot + 'static,
    ) -> (Self, Load) {
        Self::with_marker(slot, startup, approval, pairing::Marker::new(None))
    }

    fn with_marker(
        slot: impl Slot + 'static,
        startup: impl Slot + 'static,
        approval: impl Slot + 'static,
        pairing: pairing::Marker,
    ) -> (Self, Load) {
        let (state, load) = match slot.versioned() {
            Ok(None) => (State::Empty, Load::Empty),
            Err(()) => (State::Locked(None), Load::Locked),
            Ok(Some((blob, written))) => {
                let stamp = Version::read(&blob, written);
                match pairing.decode(&blob, stamp) {
                    Some(load) => (State::Ready(stamp), load),
                    None => (State::Locked(Some(stamp)), Load::Locked),
                }
            }
        };
        (
            Self {
                slot: Box::new(slot),
                startup_slot: Box::new(startup),
                approval: Box::new(approval),
                pairing,
                state,
            },
            load,
        )
    }

    pub(crate) fn unavailable(&self) -> bool {
        matches!(self.state, State::Locked(None))
    }

    /// A negative result invalidates the current grant. Never adopt new bytes
    /// during a running session, even if they would decode successfully.
    pub fn unchanged(&self) -> bool {
        match (&self.state, self.slot.versioned()) {
            (State::Empty, Ok(None)) => true,
            (State::Ready(expected), Ok(Some((blob, written)))) => {
                expected.matches(&blob, written) && self.pairing.authorized(&blob, *expected)
            }
            _ => false,
        }
    }

    /// Pairing never overwrites an existing identity. WinCred has no atomic
    /// compare-and-swap. Serialize in the resident and recheck around mutations.
    #[cfg(test)]
    pub fn save(
        &mut self,
        origin: &str,
        key: &str,
        valid: impl Fn() -> bool,
    ) -> Result<(), SaveError> {
        self.store(encode(origin, key).map_err(|_| SaveError::Storage)?, valid)
    }

    fn store(&mut self, mut blob: Blob, valid: impl Fn() -> bool) -> Result<(), SaveError> {
        let expected = Version {
            stamp: Sha256::digest(&*blob).into(),
            written: None,
        };
        if !matches!(self.state, State::Empty) || !self.unchanged() {
            return Err(SaveError::Storage);
        }
        // Never revive a stale choice after re-pairing, even when both key
        // bytes and the OS timestamp are identical.
        if self
            .startup_slot
            .read()
            .map_err(|_| SaveError::Storage)?
            .is_some()
        {
            if !valid() {
                return Err(SaveError::Interrupted);
            }
            self.clear_orphan().map_err(|_| SaveError::Storage)?;
        }
        if !self.unchanged() {
            return Err(SaveError::Storage);
        }
        // The preceding CredReadW can outlive the confirmation window.
        if !valid() {
            return Err(SaveError::Interrupted);
        }
        // Even a failed write can leave a record. A follow-up may only
        // remove this exact proposal, never another pairing.
        self.state = State::Locked(Some(expected));
        self.slot
            .write(&mut blob)
            .map_err(|_| SaveError::Unverified)?;
        match self.slot.versioned() {
            Ok(Some((found, written))) if found == blob => {
                self.state = State::Ready(Version::read(&found, written));
                Ok(())
            }
            // Caller must attempt to roll back our exact stamp even when a
            // lock or timeout coincided with failed readback.
            _ => Err(SaveError::Unverified),
        }
    }

    /// A missing slot already satisfies the request. Never delete a replacement.
    pub fn forget(&mut self) -> Result<(), ()> {
        #[cfg(all(windows, not(test)))]
        let _guard = gate::acquire("Device")?;
        self.forget_in_gate(true)
    }

    fn forget_in_gate(&mut self, clear_related: bool) -> Result<(), ()> {
        if let State::Ready(stamp) = self.state {
            self.state = State::Locked(Some(stamp));
        }
        if let Some((blob, written)) = self.slot.versioned()? {
            let State::Locked(Some(expected)) = self.state else {
                return Err(());
            };
            if !expected.matches(&blob, written) {
                return Err(());
            }
            // Revoking the approval can still succeed when the device slot
            // is read-only. Never clear a different pairing's startup choice.
            if clear_related {
                let _ = self.erase_startup(None);
            }
            self.pairing.retract(&blob, Version::read(&blob, written));
            if let Some((current, timestamp)) = self.slot.versioned()? {
                if timestamp != written || current != blob {
                    return Err(());
                }
                let _ = self.slot.delete();
                if self.slot.read()?.is_some() {
                    return Err(());
                }
            }
        }
        self.state = State::Empty;
        // Missing devices cannot restore any scope. A startup-slot fault
        // must not turn successful device removal into a failed removal.
        if clear_related {
            let _ = self.clear_orphan();
        }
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
        Self::with_marker(
            win::Target::new(&name),
            None,
            None,
            pairing::Marker::new(win::Approval::isolated(id).for_device()),
        )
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
        Self::with_marker(self.slot.read().unwrap(), None, None, self.pairing.clone())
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
