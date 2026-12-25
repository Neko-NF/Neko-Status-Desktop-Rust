use super::{Book, Change::*, LIMIT, Problem::*, *};
use std::sync::{Arc, Mutex};

const LOCAL: &str = "http://127.0.0.1:36172";
const SECOND: &str = "https://second.example";

#[derive(Default, Clone)]
struct Shared(Arc<Mutex<Option<Blob>>>);

impl Slot for Shared {
    fn read(&self) -> Result<Option<Blob>, ()> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn write(&mut self, data: &mut [u8]) -> Result<(), ()> {
        *self.0.lock().unwrap() = Some(Blob::new(data.to_vec()));
        Ok(())
    }
    fn delete(&mut self) -> Result<(), ()> {
        self.0.lock().unwrap().take();
        Ok(())
    }
}

#[test]
fn only_explicit_changes_survive_reopen() {
    let slot = Shared::default();
    let mut book = Book::load(slot.clone()).unwrap();
    assert!(book.sites().unwrap().is_empty());
    for site in [
        "http://localhost.example",
        "https://alice@example.org",
        "https://example.org?token=1",
        "https://example.org/path",
        "https://SECOND.example:443/",
    ] {
        assert_eq!(book.preview(&Save(None, site.into())), Err(Invalid));
    }
    let add = Save(None, LOCAL.into());
    assert_eq!(book.preview(&add).unwrap(), [LOCAL]);
    assert_eq!(book.apply(&add, || false), Err(Interrupted));
    assert!(slot.read().unwrap().is_none());
    book.apply(&add, || true).unwrap();
    assert_eq!(book.preview(&add), Err(Duplicate));
    book.apply(&Save(None, SECOND.into()), || true).unwrap();
    assert_eq!(book.preview(&Save(Some(0), SECOND.into())), Err(Duplicate));
    assert_eq!(book.preview(&Save(Some(1), SECOND.into())), Err(Same));
    let mut reopened = Book::load(slot.clone()).unwrap();
    assert_eq!(reopened.choose(0).unwrap(), LOCAL);
    reopened
        .apply(&Save(Some(0), "http://[::1]".into()), || true)
        .unwrap();
    assert_eq!(reopened.sites().unwrap(), ["http://[::1]", SECOND]);
    reopened.apply(&Remove(0), || true).unwrap();
    assert_eq!(Book::load(slot.clone()).unwrap().sites().unwrap(), [SECOND]);
    reopened.apply(&Remove(0), || true).unwrap();
    assert!(slot.read().unwrap().is_none());
}

#[test]
fn stale_selections_and_edits_cannot_restore_removed_addresses() {
    let slot = Shared::default();
    let mut original = Book::load(slot.clone()).unwrap();
    let mut current = Book::load(slot.clone()).unwrap();
    current.apply(&Save(None, LOCAL.into()), || true).unwrap();
    assert_eq!(
        original.apply(&Save(None, SECOND.into()), || true),
        Err(Changed)
    );
    let mut editor = Book::load(slot.clone()).unwrap();
    current.apply(&Remove(0), || true).unwrap();
    assert_eq!(editor.choose(0), Err(Changed));
    assert_eq!(
        editor.apply(&Save(Some(0), SECOND.into()), || true),
        Err(Changed)
    );
    assert!(slot.read().unwrap().is_none());
    // Same address and LastWritten after recreation, different record.
    current.apply(&Save(None, LOCAL.into()), || true).unwrap();
    assert_eq!(editor.apply(&Remove(0), || true), Err(Changed));
    assert_eq!(Book::load(slot).unwrap().choose(0).unwrap(), LOCAL);
}

#[test]
fn invalid_records_are_never_suggested_or_overwritten() {
    let mut damaged = encode(&[LOCAL.into()]);
    damaged[0] ^= 1;
    let mut slot = Shared::default();
    for mut blob in [
        damaged,
        encode(&[LOCAL.into(), LOCAL.into()]),
        encode(&["https://example.org?sample".into()]),
        super::super::encode(SECOND, "test-only").unwrap(),
        Blob::new(Vec::new()),
    ] {
        slot.write(&mut blob).unwrap();
        let mut book = Book::load(slot.clone()).unwrap();
        assert!(book.sites().is_none());
        assert_eq!(book.apply(&Save(None, LOCAL.into()), || true), Err(Changed));
        assert_eq!(slot.read().unwrap().unwrap(), blob);
        book.apply(&ClearDamaged, || true).unwrap();
        assert!(slot.read().unwrap().is_none());
    }
    let mut book = Book::load(slot.clone()).unwrap();
    book.apply(&Save(None, SECOND.into()), || true).unwrap();
    assert_eq!(book.apply(&ClearDamaged, || true), Err(Changed));
    assert_eq!(book.choose(0).unwrap(), SECOND);
}

#[test]
fn full_list_fits_wincred_without_eviction() {
    let slot = Shared::default();
    let mut book = Book::load(slot.clone()).unwrap();
    for i in 0..LIMIT {
        let site = format!("https://{i}{}.example", "a".repeat(238));
        assert_eq!(site.len(), 255);
        book.apply(&Save(None, site), || true).unwrap();
    }
    assert_eq!(book.apply(&Save(None, SECOND.into()), || true), Err(Full));
    assert!(slot.read().unwrap().unwrap().len() <= 2560);
    assert_eq!(Book::load(slot).unwrap().sites().unwrap().len(), LIMIT);
}

#[test]
fn unsuccessful_readback_never_confirms_save_or_removal() {
    struct Stuck(Option<Blob>);
    impl Slot for Stuck {
        fn read(&self) -> Result<Option<Blob>, ()> {
            Ok(self.0.clone())
        }
        fn write(&mut self, _: &mut [u8]) -> Result<(), ()> {
            Ok(())
        }
        fn delete(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }
    let mut book = Book::load(Stuck(Some(encode(&[LOCAL.into()])))).unwrap();
    assert_eq!(
        book.apply(&Save(None, SECOND.into()), || true),
        Err(Unconfirmed)
    );
    assert_eq!(book.apply(&Remove(0), || true), Err(Unconfirmed));
    assert_eq!(book.sites().unwrap(), [LOCAL]);
}
