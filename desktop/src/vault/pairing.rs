//! New remembered devices remain unusable until the foreground accepts
//! a verified proposal. Legacy records still use their original encoding.
use super::*;
use std::sync::{Arc, RwLock};

const V2: &[u8] = b"NekoStatusDesktopRust\x02";
const NONCE: usize = 16;

fn propose(origin: &str, key: &str) -> Result<Blob, SaveError> {
    encode_record(V2, uuid::Uuid::new_v4().as_bytes(), origin, key).map_err(|_| SaveError::Storage)
}

// Only this fixed-size HKCU digest can be committed by the foreground.
// Readers can overlap status checks. Only the digest has a writer lock.
#[derive(Clone)]
pub(super) struct Marker(Arc<RwLock<Box<dyn Slot>>>);

impl Marker {
    pub(super) fn new(slot: impl Slot + 'static) -> Self {
        Self(Arc::new(RwLock::new(Box::new(slot))))
    }

    pub(super) fn authorized(&self, blob: &[u8], version: Version) -> bool {
        if !blob.starts_with(V2) {
            return true;
        }
        let Some(binding) = version.binding() else {
            return false;
        };
        self.0
            .try_read()
            .is_ok_and(|slot| matches!(slot.read(), Ok(Some(found)) if found.as_slice() == binding))
    }

    pub(super) fn decode(&self, blob: &[u8], version: Version) -> Option<Load> {
        if !self.authorized(blob, version) {
            return None;
        }
        if blob.starts_with(V2) {
            decode_record(V2, NONCE, blob)
        } else {
            decode(blob)
        }
    }

    pub(super) fn retract(&self, blob: &[u8], version: Version) {
        if blob.starts_with(V2) {
            self.withdraw(version);
        }
    }

    fn withdraw(&self, version: Version) {
        if let Some(binding) = version.binding()
            && let Ok(mut slot) = self.0.write()
            && matches!(slot.read(), Ok(Some(found)) if found.as_slice() == binding)
        {
            let _ = slot.delete();
        }
    }
}

pub(crate) struct Proposal {
    marker: Marker,
    before: Option<Blob>,
    binding: Stamp,
}

impl Proposal {
    pub(crate) fn confirm(mut self, valid: impl Fn() -> bool) -> Result<(), SaveError> {
        let mut slot = self.marker.0.try_write().map_err(|_| SaveError::Storage)?;
        if slot.read().map_err(|_| SaveError::Storage)? != self.before {
            return Err(SaveError::Changed);
        }
        if !valid() {
            return Err(SaveError::Interrupted);
        }
        let write = slot.write(&mut self.binding);
        let current = match slot.read() {
            Ok(Some(found)) if found.as_slice() == self.binding => true,
            Ok(Some(_)) => return Err(SaveError::Changed),
            Ok(None) => false,
            Err(()) => return Err(SaveError::Unverified),
        };
        let live = valid();
        if live && current && write.is_ok() {
            return Ok(());
        }
        if current && slot.delete().is_err() {
            return Err(SaveError::Unverified);
        }
        Err(if live {
            SaveError::Storage
        } else {
            SaveError::Interrupted
        })
    }
}

impl Vault {
    // The worker owns the device writer gate until the UI has accepted
    // or the exact unclaimed proposal has been rolled back.
    pub(crate) fn remember(
        &mut self,
        origin: &str,
        key: &str,
        valid: impl Fn() -> bool,
        offer: impl FnOnce(Proposal) -> Result<(), SaveError>,
    ) -> Result<(), SaveError> {
        let bytes = propose(origin, key)?;
        #[cfg(all(windows, not(test)))]
        let _guard = gate::acquire("Device").map_err(|_| SaveError::Storage)?;
        let before = self
            .pairing
            .0
            .try_read()
            .map_err(|_| SaveError::Storage)?
            .read()
            .map_err(|_| SaveError::Storage)?;
        let result = match self.store(bytes, &valid) {
            Ok(()) => match self.state {
                State::Ready(version) if valid() => version
                    .binding()
                    .ok_or(SaveError::Storage)
                    .and_then(|binding| {
                        offer(Proposal {
                            marker: self.pairing.clone(),
                            before,
                            binding,
                        })
                    }),
                _ => Err(SaveError::Interrupted),
            },
            Err(SaveError::Storage) if !self.unchanged() => return Err(SaveError::Changed),
            Err(SaveError::Unverified) => Err(SaveError::Storage),
            Err(error) => return Err(error),
        };
        let Err(error) = result else {
            return Ok(());
        };
        // The registry write may have succeeded even if its readback or
        // acknowledgment failed. Revoke this exact digest before the next
        // WinCred call, which may itself hang or fail.
        if let State::Ready(version) = self.state {
            self.pairing.withdraw(version);
        }
        if self.forget_in_gate(false).is_err() {
            return Err(SaveError::Unverified);
        }
        Err(match error {
            SaveError::Unverified => SaveError::Storage,
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::startup::Plan;
    use std::sync::Mutex;

    const SITE: &str = "https://fixture.invalid";
    const KEY: &str = "synthetic-device";

    #[test]
    fn proposal_and_approval_must_both_be_current() {
        let mut vault = Vault::fixture();
        vault
            .remember(SITE, KEY, || true, |offer| offer.confirm(|| true))
            .unwrap();
        let blob = vault.slot.read().unwrap().unwrap();
        let marker = vault.pairing.clone();
        assert!(decode(&blob).is_none());
        assert!(matches!(vault.reopen_for_test().1, Load::Remembered { .. }));
        assert!(matches!(Vault::load(Some(blob.clone())).1, Load::Locked));
        let other = propose(SITE, KEY).unwrap();
        assert!(marker.decode(&other, Version::read(&other, 1)).is_none());
        assert!(marker.decode(&blob, Version::read(&blob, 2)).is_none());
        assert!(marker.decode(&blob, Version::read(&blob, 0)).is_none());

        let ticket = vault.fixture_startup(Plan {
            scope: Default::default(),
            minutes: 15,
            device_id: 7,
        });
        assert!(vault.startup_current(&ticket));
        let reading = marker.0.read().unwrap();
        assert!(vault.unchanged());
        assert!(vault.startup_current(&ticket));
        drop(reading);
        let mut held = marker.0.write().unwrap();
        assert!(!vault.unchanged());
        assert!(!vault.startup_current(&ticket));
        held.delete().unwrap();
        drop(held);
        assert!(!vault.unchanged());
        assert!(matches!(vault.reopen_for_test().1, Load::Locked));
        vault.forget().unwrap();
        assert!(matches!(vault.reopen_for_test().1, Load::Empty));
    }

    #[test]
    fn abandoned_or_denied_approval_never_restores_a_proposal() {
        for fail_after_write in [false, true] {
            let mut vault = Vault::fixture();
            let once = std::cell::Cell::new(fail_after_write);
            let result = vault.remember(
                SITE,
                KEY,
                || true,
                |offer| offer.confirm(|| once.replace(false)),
            );
            assert_eq!(result, Err(SaveError::Interrupted));
            assert!(vault.pairing.0.read().unwrap().read().unwrap().is_none());
            assert!(matches!(vault.reopen_for_test().1, Load::Empty));
        }
        let mut vault = Vault::readback_failure(true);
        assert_eq!(
            vault.remember(SITE, KEY, || true, |_| panic!("unverified proposal")),
            Err(SaveError::Unverified)
        );
        assert!(matches!(vault.reopen_for_test().1, Load::Locked));
    }

    #[test]
    fn lost_approval_readback_with_an_unreadable_device_still_retracts_the_digest() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct Fault {
            data: Option<Blob>,
            next: Arc<AtomicBool>,
            after_write: bool,
        }
        impl Slot for Fault {
            fn read(&self) -> Result<Option<Blob>, ()> {
                if self.next.swap(false, Ordering::AcqRel) {
                    Err(())
                } else {
                    self.data.read()
                }
            }
            fn write(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
                self.next.store(self.after_write, Ordering::Release);
                self.data.write(bytes)
            }
            fn delete(&mut self) -> Result<(), ()> {
                self.data.delete()
            }
        }
        let blocked = Arc::new(AtomicBool::new(false));
        let device = Fault {
            data: None,
            next: blocked.clone(),
            after_write: false,
        };
        let marker = Marker::new(Fault {
            data: None,
            next: Arc::default(),
            after_write: true,
        });
        let (mut vault, _) = Vault::with_marker(device, None, None, marker.clone());
        let result = vault.remember(
            SITE,
            KEY,
            || true,
            |proposal| {
                blocked.store(true, Ordering::Release);
                let result = proposal.confirm(|| true);
                assert_eq!(result, Err(SaveError::Unverified));
                result
            },
        );
        assert_eq!(result, Err(SaveError::Unverified));
        assert!(marker.0.read().unwrap().read().unwrap().is_none());
        assert!(matches!(vault.reopen_for_test().1, Load::Locked));
        vault.forget().unwrap();
        assert!(matches!(vault.reopen_for_test().1, Load::Empty));
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Option<Blob>>>);

    impl Slot for Shared {
        fn read(&self) -> Result<Option<Blob>, ()> {
            self.0.lock().unwrap().read()
        }
        fn write(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
            self.0.lock().unwrap().write(bytes)
        }
        fn delete(&mut self) -> Result<(), ()> {
            self.0.lock().unwrap().delete()
        }
    }

    #[test]
    fn stale_confirmation_cannot_replace_or_remove_another_pairing() {
        let device = Shared::default();
        let mut startup = Shared::default();
        let marker = Shared::default();
        let (mut vault, _) = Vault::with_marker(
            device.clone(),
            startup.clone(),
            None,
            Marker::new(marker.clone()),
        );
        let result = vault.remember(
            SITE,
            KEY,
            || true,
            |offer| {
                let (mut other, _) =
                    Vault::with_marker(None, None, None, Marker::new(marker.clone()));
                other
                    .remember(SITE, KEY, || true, |p| p.confirm(|| true))
                    .unwrap();
                *device.0.lock().unwrap() = other.slot.read().unwrap();
                startup.write(&mut [7; 32]).unwrap();
                assert_eq!(offer.confirm(|| true), Err(SaveError::Changed));
                Err(SaveError::Interrupted)
            },
        );
        assert_eq!(result, Err(SaveError::Unverified));
        assert!(vault.forget().is_err());
        assert!(matches!(vault.reopen_for_test().1, Load::Remembered { .. }));
        assert_eq!(startup.read().unwrap().unwrap().as_slice(), &[7; 32]);
        assert_eq!(marker.read().unwrap().unwrap().len(), 32);
    }
}
