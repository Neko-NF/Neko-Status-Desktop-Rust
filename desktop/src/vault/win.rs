//! One non-roaming Generic credential in the current Windows user's set.
//! No enumeration, service name, account name, fingerprint or key in metadata.
//! https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw
use super::{Blob, Slot};
use std::ptr;
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredDeleteW, CredFree, CredReadW, CredWriteW,
    },
};
use zeroize::Zeroize;

pub(super) struct Target(Vec<u16>);

impl Target {
    pub(super) fn new(name: &str) -> Self {
        Self(name.encode_utf16().chain([0]).collect())
    }
}

// CredReadW returns a single allocation, including the embedded blob.
struct Buffer(ptr::NonNull<CREDENTIALW>);

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: constructed only for a successful read, no other owner.
        unsafe { CredFree(self.0.as_ptr().cast()) };
    }
}

impl Slot for Target {
    fn read(&self) -> Result<Option<Blob>, ()> {
        let mut result = ptr::null_mut();
        // SAFETY: Target owns the terminated name and the output pointer is writable.
        if unsafe { CredReadW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0, &mut result) } == 0 {
            // SAFETY: no intervening Win32 calls on this thread.
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(())
            };
        }
        let buffer = Buffer(ptr::NonNull::new(result).ok_or(())?);
        // SAFETY: WinCred returned a CREDENTIALW that remains valid until Buffer drops.
        let record = unsafe { buffer.0.as_ref() };
        let size = record.CredentialBlobSize;
        if size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            return Err(());
        }
        // A zero-byte record is damaged, not absent. It may carry a null pointer.
        let bytes = if size == 0 {
            &mut [][..]
        } else {
            let start = ptr::NonNull::new(record.CredentialBlob).ok_or(())?;
            // SAFETY: successful CredReadW gives us exclusive ownership of all
            // size bytes in this separate part of the allocation, until CredFree.
            unsafe { std::slice::from_raw_parts_mut(start.as_ptr(), size as usize) }
        };
        let blob = Blob::new(bytes.to_vec());
        bytes.zeroize();
        if record.Type != CRED_TYPE_GENERIC || record.Persist != CRED_PERSIST_LOCAL_MACHINE {
            return Err(());
        }
        Ok(Some(blob))
    }

    fn write(&mut self, blob: &mut [u8]) -> Result<(), ()> {
        if blob.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize || blob.is_empty() {
            return Err(());
        }
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: self.0.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: both buffers are owned, suitably sized and live until the
        // synchronous WinCred call returns. No data is passed as a username.
        (unsafe { CredWriteW(&credential, 0) } != 0)
            .then_some(())
            .ok_or(())
    }

    fn delete(&mut self) -> Result<(), ()> {
        self.erase().map(drop)
    }

    fn delete_existing(&mut self) -> Result<(), ()> {
        self.erase()?.then_some(()).ok_or(())
    }
}

impl Target {
    fn erase(&mut self) -> Result<bool, ()> {
        // SAFETY: terminated, owned name is valid throughout the call.
        if unsafe { CredDeleteW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            Ok(true)
        } else if unsafe { GetLastError() } == ERROR_NOT_FOUND {
            Ok(false)
        } else {
            Err(())
        }
    }
}

#[cfg(test)]
#[test]
fn round_trip_isolated_wincred_slot() {
    use super::{Load, Vault};

    // Only ever open the random test slot, with best-effort cleanup on panic.
    struct Cleanup(Target);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.delete();
        }
    }

    let name = format!(
        "Neko-NF/NekoStatusDesktopRust/test-{}",
        uuid::Uuid::new_v4()
    );
    let (mut vault, status) = Vault::load(Target::new(&name));
    assert!(matches!(status, Load::Empty));
    let _cleanup = Cleanup(Target::new(&name));
    let site = "https://fixture.example";
    let synthetic = "x".repeat(2048);
    vault.save(site, &synthetic, || true).unwrap();
    assert!(vault.unchanged());
    drop(vault);
    let (mut vault, status) = Vault::load(Target::new(&name));
    assert!(matches!(status, Load::Remembered {origin, key} if origin == site && key == synthetic));
    vault.forget().unwrap();
    assert!(matches!(Vault::load(Target::new(&name)).1, Load::Empty));
}
