//! One non-roaming Generic credential in the current Windows user's set.
//! No enumeration, service name, account name, fingerprint or key in metadata.
//! https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw
use super::{Blob, Slot};
mod approval;
pub(super) use approval::Approval;
use std::ptr;
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredDeleteW, CredFree, CredReadW, CredWriteW,
    },
};
use zeroize::Zeroize;

/// This marker separates consenting installations that share WinCred and
/// settings. It is not a publisher signature or an integrity guarantee.
pub(super) fn installation() -> Option<super::Stamp> {
    use sha2::{Digest, Sha256};
    use std::{fs::File, os::windows::io::AsRawHandle, sync::OnceLock};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    static INSTALLATION: OnceLock<Option<super::Stamp>> = OnceLock::new();
    *INSTALLATION.get_or_init(|| {
        let path = std::env::current_exe().ok()?;
        let file = File::open(&path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: query only. The owned file and stack buffer outlive the call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.nNumberOfLinks != 1
            || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        {
            return None;
        }
        let mut stamp = Sha256::new()
            .chain_update(env!("CARGO_PKG_VERSION").as_bytes())
            .chain_update([0])
            .chain_update(path.as_os_str().as_encoded_bytes());
        for part in [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            info.ftCreationTime.dwHighDateTime,
            info.ftCreationTime.dwLowDateTime,
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime,
            info.nFileSizeHigh,
            info.nFileSizeLow,
        ] {
            stamp.update(part.to_le_bytes());
        }
        Some(stamp.finalize().into())
    })
}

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
    fn read_handle(&self) -> Option<Box<dyn Slot>> {
        Some(Box::new(Self(self.0.clone())))
    }

    fn read(&self) -> Result<Option<Blob>, ()> {
        self.versioned().map(|row| row.map(|(blob, _)| blob))
    }

    fn versioned(&self) -> Result<Option<(Blob, u64)>, ()> {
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
        let written = record.LastWritten;
        let time = (u64::from(written.dwHighDateTime) << 32) | u64::from(written.dwLowDateTime);
        Ok(Some((blob, time)))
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
