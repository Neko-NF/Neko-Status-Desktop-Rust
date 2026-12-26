use super::*;
use crate::{preferences::ScreenshotTiming, vault::Slot};
use std::{
    cell::Cell,
    sync::{Arc, Mutex},
};

const SITE: &str = "https://fixture.example";
const KEY: &str = "synthetic-device";

fn paired() -> Vault {
    let mut vault = Vault::fixture();
    vault.save(SITE, KEY, || true).unwrap();
    vault
}

fn plan() -> Plan {
    Plan {
        scope: Scope {
            app: AppMode::WithTitle,
            screen: true,
        },
        minutes: 30,
        device_id: 7,
    }
}

fn choice(vault: &Vault) -> Choice {
    Choice::new(vault.device_stamp().unwrap(), plan(), &Profile::default())
}

#[test]
fn an_optional_scope_needs_room_for_the_second_report() {
    let mut p = Profile::default();
    let mut selected = plan();
    let stamp = [0; 32];
    for duration in [15, 30, 60] {
        selected.minutes = duration;
        p.interval = duration * 60;
        assert!(!Choice::new(stamp, selected, &p).matches(&p));
        let basic = Plan {
            scope: Scope::default(),
            ..selected
        };
        assert!(Choice::new(stamp, basic, &p).matches(&p));
        p.interval -= 1;
        assert!(Choice::new(stamp, selected, &p).matches(&p));
    }
}

#[test]
fn no_implicit_restore_from_pairing_or_missing_settings() {
    let mut vault = paired();
    assert!(vault.startup().unwrap().is_none());
    assert!(matches!(
        vault.remember_startup(plan(), &Profile::default(), || true),
        Err(Error::Changed)
    ));
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    assert!(ticket.plan(&Profile::default()).is_none());
    let mut local = Vault::fixture();
    assert!(matches!(
        local.create_startup(ticket.choice, || true),
        Err(Error::Changed)
    ));
}

#[test]
fn round_trip_is_strict_and_excludes_plaintext_identifiers_and_rules() {
    let vault = paired();
    let mut p = Profile::default();
    p.rules.push("Reader.exe".into());
    p.prefs.screenshot = ScreenshotTiming {
        timed: true,
        seconds: 45,
    };
    for app in [AppMode::Off, AppMode::Name, AppMode::WithTitle] {
        for screen in [false, true] {
            let mut plan = plan();
            plan.scope = Scope { app, screen };
            let choice = Choice::new(vault.device_stamp().unwrap(), plan, &p);
            let bytes = choice.encode();
            for word in [SITE, KEY, "Reader.exe"] {
                assert!(
                    !bytes
                        .windows(word.len())
                        .any(|part| part == word.as_bytes())
                );
            }
            assert!(Choice::decode(&bytes) == Some(choice));
            for end in 0..bytes.len() {
                assert!(Choice::decode(&bytes[..end]).is_none());
            }
            let mut corrupt = bytes.clone();
            corrupt[HEADER.len() + 18] ^= 1;
            assert!(Choice::decode(&corrupt).is_none());
            p.prefs.screenshot.seconds += 1;
            assert_eq!(choice.matches(&p), !screen);
            p.prefs.screenshot.seconds -= 1;
            p.interval += 1;
            assert!(!choice.matches(&p));
            p.interval -= 1;
            p.rules.clear();
            assert!(!choice.matches(&p));
            p.rules.push("Reader.exe".into());
        }
    }
    let mut value = choice(&vault);
    for minutes in [0, 1, 14, 16, 90, 255] {
        value.plan.minutes = minutes;
        assert!(Choice::decode(&value.encode()).is_none());
    }
    value.plan = plan();
    for n in [-1, 0] {
        value.plan.device_id = n;
        assert!(Choice::decode(&value.encode()).is_none());
    }
    value.plan = plan();
    value.screen_interval = Some(9);
    assert!(Choice::decode(&value.encode()).is_none());
    value.screen_interval = Some(15);
    value.plan.scope.screen = false;
    assert!(Choice::decode(&value.encode()).is_none());
}

#[test]
fn previous_ticket_cannot_replace_or_remove_an_identical_new_choice() {
    let mut vault = paired();
    let first = vault.create_startup(choice(&vault), || true).unwrap();
    assert!(matches!(
        vault.create_startup(choice(&vault), || true),
        Err(Error::Changed)
    ));
    vault.forget_startup(&first).unwrap();
    let next = vault.create_startup(choice(&vault), || true).unwrap();
    assert!(!vault.startup_current(&first));
    assert_eq!(vault.forget_startup(&first), Err(Error::Changed));
    assert!(matches!(
        vault.narrow_startup(&first, Withdrawal::Screen),
        Err(Error::Changed)
    ));
    assert!(vault.startup_current(&next));
}

#[test]
fn repeated_and_unrelated_withdrawals_never_broaden_or_rewrite() {
    let mut vault = paired();
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    let names = vault.narrow_startup(&ticket, Withdrawal::Title).unwrap();
    assert!(!vault.startup_current(&ticket));
    assert_eq!(names.choice.plan.scope.app, AppMode::Name);
    let _unchanged = vault.narrow_startup(&names, Withdrawal::Title).unwrap();
    assert!(vault.startup_current(&names));
    let screen = vault.narrow_startup(&names, Withdrawal::App).unwrap();
    let base = vault.narrow_startup(&screen, Withdrawal::Screen).unwrap();
    assert_eq!(base.choice.plan.scope, Scope::default());
    assert!(base.choice.screen_interval.is_none());
    assert!(vault.startup_current(&base));
    vault.forget_startup(&base).unwrap();
    assert!(vault.unchanged());
}

#[derive(Clone, Default)]
pub(super) struct Shared(Arc<Mutex<Storage>>);
#[derive(Default)]
struct Storage {
    blob: Option<Blob>,
    revision: u64,
    refuse_write: bool,
    refuse_delete: bool,
    fail_readback: bool,
    unreadable: bool,
    refuse_read: bool,
}

impl Slot for Shared {
    fn approval_handle(&self) -> Option<Box<dyn Slot>> {
        self.read_handle()
    }

    fn read_handle(&self) -> Option<Box<dyn Slot>> {
        Some(Box::new(self.clone()))
    }

    fn read(&self) -> Result<Option<Blob>, ()> {
        self.versioned().map(|row| row.map(|(b, _)| b))
    }
    fn versioned(&self) -> Result<Option<(Blob, u64)>, ()> {
        let mut s = self.0.lock().unwrap();
        if s.refuse_read || std::mem::take(&mut s.unreadable) {
            return Err(());
        }
        Ok(s.blob.clone().map(|b| (b, s.revision)))
    }
    fn write(&mut self, blob: &mut [u8]) -> Result<(), ()> {
        let mut s = self.0.lock().unwrap();
        if s.refuse_write {
            return Err(());
        }
        s.revision += 1;
        s.unreadable = s.fail_readback;
        s.blob.write(blob)
    }
    fn delete(&mut self) -> Result<(), ()> {
        let mut s = self.0.lock().unwrap();
        if s.refuse_delete {
            return Err(());
        }
        s.blob.delete()
    }
}

#[test]
fn menu_observes_live_revocation_and_never_adopts_another_device() {
    let mut device = Shared::default();
    let mut original = Vault::with_slots(device.clone(), Shared::default(), Shared::default()).0;
    original.save(SITE, KEY, || true).unwrap();
    let observe = original.startup_reader().unwrap();
    let ticket = original.create_startup(choice(&original), || true).unwrap();
    assert!(observe().unwrap().as_ref() == Some(&ticket));
    let observe = original.startup_reader().unwrap();
    original.forget_startup(&ticket).unwrap();
    assert!(observe().unwrap().is_none());
    original.create_startup(choice(&original), || true).unwrap();
    let observe = original.startup_reader().unwrap();
    device.write(&mut device.read().unwrap().unwrap()).unwrap();
    assert!(matches!(observe(), Err(Error::Changed)));
}

#[test]
fn restart_another_session_revocation_and_external_same_key_replacement() {
    let device = Shared::default();
    let startup = Shared::default();
    let approval = Shared::default();
    let open = || Vault::with_slots(device.clone(), startup.clone(), approval.clone()).0;
    let mut original = open();
    original.save(SITE, KEY, || true).unwrap();
    let old = original.create_startup(choice(&original), || true).unwrap();
    let mut other = open();
    let current = other.startup().unwrap().unwrap();
    assert!(other.startup_current(&old));
    other.forget_startup(&current).unwrap();
    assert!(!original.startup_current(&old));
    let ticket = original.create_startup(choice(&original), || true).unwrap();
    device.0.lock().unwrap().revision += 1;
    assert!(!original.unchanged());
    assert!(!original.startup_current(&ticket));
    assert!(original.forget().is_err());
    assert!(matches!(open().startup(), Err(Error::Changed)));
    assert!(open().unchanged());
}

#[test]
fn orphan_never_survives_repair_even_with_identical_storage_timestamp() {
    let mut vault = paired();
    let startup = Shared::default();
    vault.startup_slot = Box::new(startup.clone());
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    startup.0.lock().unwrap().refuse_delete = true;
    vault.forget().unwrap();
    assert!(!vault.startup_current(&ticket));
    assert!(vault.save(SITE, KEY, || true).is_err());
    startup.0.lock().unwrap().refuse_delete = false;
    vault.save(SITE, KEY, || true).unwrap();
    assert!(vault.startup().unwrap().is_none());
    assert!(!vault.startup_current(&ticket));
}

#[test]
fn cancellation_and_lost_readback_remove_only_our_own_write() {
    let mut vault = paired();
    let mut startup = Shared::default();
    vault.startup_slot = Box::new(startup.clone());
    for during_readback in [false, true] {
        let valid = Cell::new(during_readback);
        assert!(matches!(
            vault.create_startup(choice(&vault), || valid.replace(false)),
            Err(Error::Interrupted)
        ));
        assert!(vault.startup().unwrap().is_none());
    }
    startup.0.lock().unwrap().fail_readback = true;
    assert!(matches!(
        vault.create_startup(choice(&vault), || true),
        Err(Error::Unverified)
    ));
    assert!(vault.startup().unwrap().is_none());
    startup.0.lock().unwrap().fail_readback = false;
    let alternate = choice(&vault).encode();
    let external = Cell::new(false);
    let result = vault.create_startup(choice(&vault), || {
        if external.replace(true) {
            startup.clone().write(&mut alternate.clone()).unwrap();
            return false;
        }
        true
    });
    assert!(matches!(result, Err(Error::Unverified)));
    assert!(startup.read().unwrap() == Some(alternate));
    startup.delete().unwrap();
}

#[test]
fn failed_narrowing_cannot_reinstate_a_deleted_broader_choice() {
    let mut vault = paired();
    let startup = Shared::default();
    vault.startup_slot = Box::new(startup.clone());
    let old = vault.create_startup(choice(&vault), || true).unwrap();
    startup.0.lock().unwrap().refuse_write = true;
    assert!(matches!(
        vault.narrow_startup(&old, Withdrawal::Title),
        Err(Error::Unverified)
    ));
    assert!(vault.startup().unwrap().is_none());
    assert!(!vault.startup_current(&old));
}

#[cfg(windows)]
#[test]
fn windows_isolated_slots_detect_another_readers_revocation_and_repair() {
    use crate::vault::{Load, win::Target};
    struct Cleanup([Target; 2]);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for slot in &mut self.0 {
                let _ = slot.delete();
            }
        }
    }
    let name = format!("Neko-NF/NekoStatusDesktopRust/test-{}", Uuid::new_v4());
    let startup = format!("{name}-startup");
    let id = Uuid::new_v4();
    let open = || {
        Vault::with_slots(
            Target::new(&name),
            Target::new(&startup),
            crate::vault::win::Approval::isolated(id),
        )
    };
    let (mut first, load) = open();
    assert!(matches!(load, Load::Empty));
    assert!(first.startup().unwrap().is_none());
    let _cleanup = Cleanup([Target::new(&name), Target::new(&startup)]);
    first.save(SITE, KEY, || true).unwrap();
    let ticket = first.create_startup(choice(&first), || true).unwrap();
    let (mut second, load) = open();
    assert!(matches!(load, Load::Remembered { .. }));
    assert!(second.startup().unwrap().as_ref() == Some(&ticket));
    let narrower = second.narrow_startup(&ticket, Withdrawal::Title).unwrap();
    assert!(!first.startup_current(&ticket));
    assert_eq!(first.forget_startup(&ticket), Err(Error::Changed));
    assert!(first.startup_current(&narrower));
    second.forget().unwrap();
    assert!(!first.startup_current(&narrower));
    second.save(SITE, KEY, || true).unwrap();
    assert!(second.startup().unwrap().is_none());
    second.forget().unwrap();
}

#[derive(Default)]
struct Pair {
    device: Shared,
    startup: Shared,
    approval: Shared,
}

impl Pair {
    fn open(&self) -> Vault {
        Vault::with_slots(
            self.device.clone(),
            self.startup.clone(),
            self.approval.clone(),
        )
        .0
    }
    fn pair(&self) -> Vault {
        let mut vault = self.open();
        vault.save(SITE, KEY, || true).unwrap();
        vault
    }
}

#[test]
fn removal_revokes_the_approval_even_if_the_device_slot_cannot_be_deleted() {
    for block_proposal in [false, true] {
        let slots = Pair::default();
        let mut v = slots.pair();
        let ticket = v.create_startup(choice(&v), || true).unwrap();
        assert!(slots.open().startup_current(&ticket));
        slots.device.0.lock().unwrap().refuse_delete = true;
        slots.startup.0.lock().unwrap().refuse_delete = block_proposal;
        assert!(v.forget().is_err());
        assert!(slots.device.read().unwrap().is_some());
        assert!(slots.approval.read().unwrap().is_none());
        assert!(slots.open().startup().unwrap().is_none());
        slots.device.0.lock().unwrap().refuse_delete = false;
        v.forget().unwrap();
        assert!(slots.device.read().unwrap().is_none());
    }
}

#[test]
fn a_late_forget_cannot_cancel_a_new_pairings_choice() {
    let slots = Pair::default();
    let mut stale = slots.pair();
    slots.open().forget().unwrap();
    let mut fresh = slots.pair();
    let ticket = fresh.create_startup(choice(&fresh), || true).unwrap();
    assert!(stale.forget().is_err());
    assert!(slots.open().startup_current(&ticket));
}

#[test]
fn a_proposal_alone_never_enables_automatic_sharing() {
    let slots = Pair::default();
    let mut v = slots.pair();
    slots.startup.0.lock().unwrap().refuse_delete = true;
    let alive = Cell::new(true);
    let result = v.create_startup(choice(&v), || {
        assert!(slots.open().startup().unwrap().is_none());
        alive.replace(false)
    });
    assert!(matches!(result, Err(Error::Interrupted)));
    assert!(slots.startup.read().unwrap().is_some());
    assert!(slots.approval.read().unwrap().is_none());
    assert!(slots.open().startup().unwrap().is_none());
    slots.startup.0.lock().unwrap().refuse_delete = false;
    let next = v.create_startup(choice(&v), || true).unwrap();
    assert!(slots.open().startup_current(&next));
}

#[test]
fn lost_consent_or_replaced_device_during_commit_never_returns_a_live_ticket() {
    for change in [false, true] {
        for during in [1, 2, 3] {
            let slots = Pair::default();
            let mut v = slots.pair();
            let n = Cell::new(0);
            let result = v.create_startup(choice(&v), || {
                let i = n.replace(n.get() + 1);
                if i != during {
                    return true;
                }
                if change {
                    slots.device.0.lock().unwrap().revision += 1;
                }
                change
            });
            assert!(result.is_err());
            assert!(slots.open().startup().unwrap().is_none());
        }
    }
}

#[test]
fn withdrawal_deactivates_even_with_one_read_only_store() {
    for locked in [true, false] {
        for narrow in [true, false] {
            let slots = Pair::default();
            let mut v = slots.pair();
            let ticket = v.create_startup(choice(&v), || true).unwrap();
            slots.startup.0.lock().unwrap().refuse_delete = locked;
            slots.approval.0.lock().unwrap().refuse_delete = !locked;
            if narrow {
                assert!(matches!(
                    v.narrow_startup(&ticket, Withdrawal::Title),
                    Err(Error::Unverified)
                ));
            } else {
                v.forget_startup(&ticket).unwrap();
            }
            assert!(!v.startup_current(&ticket));
            assert!(slots.open().startup().unwrap().is_none());
            assert!(slots.open().unchanged());
        }
    }
}

#[test]
fn two_read_only_stores_require_an_explicit_retry() {
    let slots = Pair::default();
    let mut v = slots.pair();
    let ticket = v.create_startup(choice(&v), || true).unwrap();
    slots.startup.0.lock().unwrap().refuse_delete = true;
    slots.approval.0.lock().unwrap().refuse_delete = true;
    assert_eq!(v.forget_startup(&ticket), Err(Error::Unverified));
    assert!(matches!(v.invalidate_startup(), Err(Error::Unverified)));
    assert!(slots.open().startup_current(&ticket));
    slots.approval.0.lock().unwrap().refuse_delete = false;
    let _edit = v.invalidate_startup().unwrap();
    assert!(slots.open().startup().unwrap().is_none());
}

#[test]
fn explicit_reset_only_removes_the_broken_startup_credential() {
    for corrupt in [0, 1, 2] {
        let slots = Pair::default();
        let mut v = slots.pair();
        let ticket = v.create_startup(choice(&v), || true).unwrap();
        match corrupt {
            0 => slots.startup.0.lock().unwrap().blob.as_mut().unwrap()[1] ^= 1,
            1 => slots
                .approval
                .0
                .lock()
                .unwrap()
                .blob
                .as_mut()
                .unwrap()
                .clear(),
            _ => slots.startup.0.lock().unwrap().revision += 1,
        }
        assert!(matches!(slots.open().startup(), Err(Error::Changed)));
        assert_eq!(v.forget_startup(&ticket), Err(Error::Changed));
        {
            let _edit = v.invalidate_startup().unwrap();
            assert!(slots.open().startup().unwrap().is_none());
        }
        assert!(v.unchanged());
        let next = v.create_startup(choice(&v), || true).unwrap();
        assert!(slots.open().startup_current(&next));
    }
}

#[test]
fn absent_approval_or_proposal_does_not_block_a_settings_edit() {
    for marker in [false, true] {
        let slots = Pair::default();
        let mut v = slots.pair();
        let storage = if marker {
            &slots.approval
        } else {
            &slots.startup
        };
        storage.0.lock().unwrap().unreadable = true;
        assert!(v.startup().unwrap().is_none());
        storage.0.lock().unwrap().unreadable = true;
        let _edit = v.invalidate_startup().unwrap();
        assert!(v.unchanged());
    }
}

#[test]
fn readback_and_write_errors_never_confirm_an_unverified_approval() {
    for readback in [false, true] {
        let slots = Pair::default();
        let mut v = slots.pair();
        {
            let mut store = slots.approval.0.lock().unwrap();
            store.fail_readback = readback;
            store.refuse_write = !readback;
        }
        assert!(matches!(
            v.create_startup(choice(&v), || true),
            Err(Error::Unverified)
        ));
        assert!(slots.open().startup().unwrap().is_none());
    }
}

#[test]
fn unreadable_half_does_not_prevent_revocation_of_the_exact_other_half() {
    for block_approval in [false, true] {
        for narrow in [false, true] {
            let slots = Pair::default();
            let mut v = slots.pair();
            let ticket = v.create_startup(choice(&v), || true).unwrap();
            let denied = if block_approval {
                &slots.approval
            } else {
                &slots.startup
            };
            denied.0.lock().unwrap().refuse_read = true;
            assert!(matches!(v.startup(), Err(Error::Busy)));
            if narrow {
                assert!(matches!(
                    v.narrow_startup(&ticket, Withdrawal::Screen),
                    Err(Error::Interrupted)
                ));
            } else {
                v.forget_startup(&ticket).unwrap();
            }
            denied.0.lock().unwrap().refuse_read = false;
            assert!(slots.open().startup().unwrap().is_none());
            assert!(matches!(
                v.narrow_startup(&ticket, Withdrawal::Screen),
                Err(Error::Interrupted)
            ));
            assert!(slots.open().startup().unwrap().is_none());
        }
    }
}

#[test]
fn a_stale_user_action_cannot_erase_a_replacement_during_an_incomplete_read() {
    for block_approval in [false, true] {
        let slots = Pair::default();
        let mut v = slots.pair();
        let old = v.create_startup(choice(&v), || true).unwrap();
        v.forget_startup(&old).unwrap();
        let new = v.create_startup(choice(&v), || true).unwrap();
        let denied = if block_approval {
            &slots.approval
        } else {
            &slots.startup
        };
        denied.0.lock().unwrap().refuse_read = true;
        assert_eq!(v.forget_startup(&old), Err(Error::Changed));
        denied.0.lock().unwrap().refuse_read = false;
        assert!(slots.open().startup_current(&new));
    }
}

#[test]
fn an_expired_withdrawal_must_not_republish_the_remaining_choices() {
    let mut vault = paired();
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    let calls = std::cell::Cell::new(0);
    let result = vault.reduce_startup(&ticket, &[Withdrawal::Title], || {
        calls.set(calls.get() + 1);
        calls.get() <= 2
    });
    assert!(matches!(result, Err(Error::Interrupted)));
    assert!(vault.startup().unwrap().is_none());
    assert!(vault.unchanged());
}

#[test]
fn a_timeout_during_final_readback_withdraws_the_intermediate_scope() {
    let slots = Pair::default();
    let mut v = slots.pair();
    let ticket = v.create_startup(choice(&v), || true).unwrap();
    let published = Cell::new(false);
    let result = v.reduce_startup(&ticket, &[Withdrawal::Title], || {
        if let Some(bytes) = slots.approval.read().unwrap()
            && !ticket.approved_by(&bytes)
        {
            return !published.replace(true);
        }
        true
    });
    assert!(published.get());
    assert!(matches!(result, Err(Error::Interrupted)));
    assert!(slots.open().startup().unwrap().is_none());
    assert!(v.unchanged());
}

#[test]
fn settings_edits_never_clear_a_new_choice_or_one_abandoned_before_delete() {
    let slots = Pair::default();
    let mut vault = slots.pair();
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    let first = Cell::new(true);
    assert!(matches!(
        vault.disable_for_edit(Some(&ticket), || first.replace(false)),
        Err(Error::Interrupted)
    ));
    assert!(slots.open().startup_current(&ticket));
    vault.forget_startup(&ticket).unwrap();
    let latest = vault.create_startup(choice(&vault), || true).unwrap();
    for expected in [None, Some(&ticket)] {
        assert!(matches!(
            vault.disable_for_edit(expected, || true),
            Err(Error::Changed)
        ));
        assert!(slots.open().startup_current(&latest));
    }
    slots.startup.0.lock().unwrap().refuse_delete = true;
    slots.approval.0.lock().unwrap().refuse_delete = true;
    assert!(matches!(
        vault.disable_for_edit(Some(&latest), || true),
        Err(Error::Unverified)
    ));
    assert!(slots.open().startup_current(&latest));
    slots.approval.0.lock().unwrap().refuse_delete = false;
    drop(vault.disable_for_edit(Some(&latest), || true).unwrap());
    assert!(slots.open().startup().unwrap().is_none());
    assert!(slots.open().unchanged());
}

#[test]
fn interrupted_edit_does_not_submit_another_delete_after_the_first() {
    let slots = Pair::default();
    let mut vault = slots.pair();
    let ticket = vault.create_startup(choice(&vault), || true).unwrap();
    let live = || slots.approval.0.lock().unwrap().blob.is_some();
    assert!(vault.disable_for_edit(Some(&ticket), live).is_err());
    assert!(slots.approval.0.lock().unwrap().blob.is_none());
    assert!(slots.startup.0.lock().unwrap().blob.is_some());
    assert!(slots.open().startup().unwrap().is_none());
    drop(vault.disable_for_edit(None, || true).unwrap());
    assert!(slots.startup.0.lock().unwrap().blob.is_none());
}
