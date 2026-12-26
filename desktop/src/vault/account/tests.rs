use super::*;
use std::{
    cell::Cell,
    sync::{Arc, Mutex},
};

impl AccountVault {
    fn take(&mut self, valid: impl Fn() -> bool) -> Result<Renewal, AccountError> {
        self.take_while(valid, || true)
    }

    fn save(&mut self, r: &Renewal, valid: impl Fn() -> bool) -> Result<(), AccountError> {
        self.save_while(r, valid, || true)
    }
}

const SITE: &str = "https://fixture.example";
const FIRST: &str = "first-synthetic-renewal";

fn credential(site: &str, uid: i32, instance: Uuid, secret: &str) -> Renewal {
    Renewal::restore(
        site,
        uid,
        instance,
        1_900_000_000,
        Zeroizing::new(secret.into()),
    )
    .unwrap()
}

fn item(instance: Uuid, secret: &str) -> Renewal {
    credential(SITE, 7, instance, secret)
}

#[test]
fn independent_envelopes_and_one_use_rotation() {
    let instance = Uuid::new_v4();
    let first = item(instance, FIRST);
    let mut empty = AccountVault::load(None).0;
    empty.save(&first, || true).unwrap();
    let data = empty.slot.read().unwrap().unwrap();
    assert!(crate::vault::decode(&data).is_none());
    assert!(decode(&crate::vault::encode(SITE, FIRST).unwrap()).is_none());
    let (mut vault, loaded) = AccountVault::load(Some(data));
    assert!(
        matches!(loaded,AccountLoad::Remembered{origin,uid:7,expires:1_900_000_000} if origin==SITE)
    );
    let taken = vault.take(|| true).unwrap();
    assert_eq!(taken.instance(), instance);
    assert!(taken.token() == FIRST);
    assert!(vault.slot.read().unwrap().is_none());
    assert!(vault.take(|| true).is_err());
    for invalid in [
        taken,
        item(Uuid::new_v4(), "next"),
        credential("https://elsewhere.example", 7, instance, "next"),
        credential(SITE, 8, instance, "next"),
    ] {
        assert_eq!(vault.save(&invalid, || true), Err(AccountError::Locked));
    }
    vault.save(&item(instance, "next"), || true).unwrap();
    assert!(vault.take(|| true).unwrap().token() == "next");
}

#[test]
fn max_size_and_invalid_fields_fail_closed() {
    let long = format!("https://{}", "x".repeat(247));
    let r = credential(&long, i32::MAX, Uuid::new_v4(), &"X".repeat(2048));
    let data = encode(&r).unwrap();
    assert!(data.len() <= MAX_BLOB);
    assert!(decode(&data).is_some_and(|v| v.token() == r.token() && v.origin() == long));
    for n in [0, 1, 31, 32, HEADER.len() + 32, data.len() - 1] {
        assert!(decode(&data[..n]).is_none());
    }
    assert!(decode(&[0u8; MAX_BLOB + 1]).is_none());
    let header = HEADER.len();
    let n = data.len() - 32;
    for range in [
        0..1,
        header..header + 4,
        header + 4..header + 20,
        header + 20..header + 28,
        header + 28..header + 32,
        n - 1..n,
    ] {
        let mut corrupt = data.clone();
        corrupt[range].fill(0);
        assert!(decode(&corrupt).is_none());
        let check = stamp(&corrupt[..n]);
        corrupt[n..].copy_from_slice(&check);
        assert!(decode(&corrupt).is_none());
        let (mut vault, load) = AccountVault::load(Some(corrupt.clone()));
        assert!(matches!(load, AccountLoad::Locked));
        assert!(vault.save(&r, || true).is_err());
        assert!(vault.take(|| true).is_err());
        assert!(vault.slot.read().unwrap().unwrap() == corrupt);
    }
}

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<Record>>);

#[derive(Default)]
struct Record {
    bytes: Option<Blob>,
    deny: bool,
    corrupt_after_write: bool,
    deny_after_delete: bool,
    ignore_delete: bool,
}

impl Slot for Memory {
    fn read(&self) -> Result<Option<Blob>, ()> {
        let state = self.0.lock().unwrap();
        if state.deny {
            Err(())
        } else {
            Ok(state.bytes.clone())
        }
    }
    fn write(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
        let mut state = self.0.lock().unwrap();
        let mut copy = Blob::new(bytes.to_vec());
        if state.corrupt_after_write {
            copy[0] ^= 1;
        }
        state.bytes = Some(copy);
        Ok(())
    }
    fn delete(&mut self) -> Result<(), ()> {
        let mut state = self.0.lock().unwrap();
        if !state.ignore_delete {
            state.bytes = None;
        }
        state.deny = state.deny_after_delete;
        Ok(())
    }
}

#[test]
fn changed_or_unreadable_slot_is_never_adopted_overwritten_or_removed() {
    let mut memory = Memory::default();
    let r = item(Uuid::new_v4(), FIRST);
    let mut writer = AccountVault::load(memory.clone()).0;
    let mut stale_empty = AccountVault::load(memory.clone()).0;
    writer.save(&r, || true).unwrap();
    assert_eq!(stale_empty.save(&r, || true), Err(AccountError::Locked));
    let mut stale_ready = AccountVault::load(memory.clone()).0;
    assert!(writer.take(|| true).is_ok());
    assert!(stale_ready.take(|| true).is_err());
    let mut first = AccountVault::load(memory.clone()).0;
    first.save(&r, || true).unwrap();
    let mut other = encode(&item(Uuid::new_v4(), "other")).unwrap();
    memory.write(&mut other).unwrap();
    assert!(first.take(|| true).is_err());
    memory.0.lock().unwrap().deny = true;
    let (mut locked, status) = AccountVault::load(memory.clone());
    assert!(matches!(status, AccountLoad::Locked));
    memory.0.lock().unwrap().deny = false;
    assert!(locked.take(|| true).is_err());
    assert!(locked.save(&r, || true).is_err());
    assert!(memory.read().unwrap().unwrap() == other);
}

#[test]
fn never_release_a_token_until_deletion_is_confirmed() {
    let memory = Memory::default();
    let mut writer = AccountVault::load(memory.clone()).0;
    writer.save(&item(Uuid::new_v4(), FIRST), || true).unwrap();
    memory.0.lock().unwrap().ignore_delete = true;
    assert!(matches!(
        writer.take(|| true),
        Err(AccountError::Unverified)
    ));
    assert!(memory.read().unwrap().is_some());
    let mut retry = AccountVault::load(memory.clone()).0;
    memory.0.lock().unwrap().ignore_delete = false;
    memory.0.lock().unwrap().deny_after_delete = true;
    assert!(matches!(retry.take(|| true), Err(AccountError::Unverified)));
    memory.0.lock().unwrap().deny = false;
    assert!(memory.read().unwrap().is_none());
    assert!(retry.take(|| true).is_err());
}

fn allow_checks(n: usize) -> impl Fn() -> bool {
    let count = Cell::new(0);
    move || {
        count.set(count.get() + 1);
        count.get() <= n
    }
}

#[test]
fn interrupted_saves_and_takes_do_not_resurrect_credentials() {
    let r = item(Uuid::new_v4(), FIRST);
    let memory = Memory::default();
    for checks in 0..=2 {
        let mut writer = AccountVault::load(memory.clone()).0;
        assert_eq!(
            writer.save(&r, allow_checks(checks)),
            Err(AccountError::Interrupted)
        );
        assert!(memory.read().unwrap().is_none());
    }
    let mut vault = AccountVault::load(memory.clone()).0;
    vault.save(&r, || true).unwrap();
    for checks in 0..=1 {
        assert!(matches!(
            vault.take(allow_checks(checks)),
            Err(AccountError::Interrupted)
        ));
        assert!(memory.read().unwrap().is_some());
    }
    assert!(matches!(
        vault.take(allow_checks(2)),
        Err(AccountError::Removed)
    ));
    assert!(memory.read().unwrap().is_none());
    assert!(vault.save(&r, || true).is_err());
    memory.0.lock().unwrap().corrupt_after_write = true;
    let mut writer = AccountVault::load(memory.clone()).0;
    assert_eq!(writer.save(&r, || true), Err(AccountError::Unverified));
    assert!(memory.read().unwrap().is_some());
    assert!(writer.take(|| true).is_err());
}

#[test]
fn cancellation_cleanup_cannot_erase_an_external_replacement() {
    let r = item(Uuid::new_v4(), FIRST);
    let memory = Memory::default();
    let mut writer = AccountVault::load(memory.clone()).0;
    let other = encode(&item(Uuid::new_v4(), "replacement")).unwrap();
    let checks = allow_checks(2);
    let result = writer.save(&r, || {
        if checks() {
            return true;
        }
        memory.0.lock().unwrap().bytes = Some(other.clone());
        false
    });
    assert_eq!(result, Err(AccountError::Unverified));
    assert!(memory.read().unwrap().unwrap() == other);
}

#[test]
fn recheck_identity_after_desktop_validation_before_mutating_the_slot() {
    let memory = Memory::default();
    let original = item(Uuid::new_v4(), FIRST);
    let other = encode(&item(Uuid::new_v4(), "different")).unwrap();
    let replace_during_check = || {
        let checks = allow_checks(1);
        let memory = memory.clone();
        let other = other.clone();
        move || {
            if !checks() {
                memory.0.lock().unwrap().bytes = Some(other.clone());
            }
            true
        }
    };
    let mut writer = AccountVault::load(memory.clone()).0;
    assert_eq!(
        writer.save(&original, replace_during_check()),
        Err(AccountError::Locked)
    );
    assert!(memory.read().unwrap().unwrap() == other);
    memory.0.lock().unwrap().bytes = Some(encode(&original).unwrap());
    let mut reader = AccountVault::load(memory.clone()).0;
    assert!(reader.unchanged());
    assert!(matches!(
        reader.take(replace_during_check()),
        Err(AccountError::Locked)
    ));
    assert!(!reader.unchanged());
    assert!(memory.read().unwrap().unwrap() == other);
}

#[test]
fn stop_during_last_identity_read_prevents_a_write_or_delete() {
    let r = item(Uuid::new_v4(), FIRST);
    let memory = Memory::default();
    let mut vault = AccountVault::load(memory.clone()).0;
    assert_eq!(
        vault.save_while(&r, || true, || false),
        Err(AccountError::Interrupted)
    );
    assert!(memory.read().unwrap().is_none());
    vault.save(&r, || true).unwrap();
    assert!(matches!(
        vault.take_while(|| true, || false),
        Err(AccountError::Interrupted)
    ));
    assert!(vault.unchanged());
    assert!(vault.take(|| true).is_ok());
}
