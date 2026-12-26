//! Per-user commit point for a device or startup choice. The only value is a digest
//! of one randomised WinCred record and its issue time. No secret, settings,
//! device name or address is written to the registry or to a rollback file.
use super::{Blob, Slot};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_BINARY,
            REG_CREATED_NEW_KEY, REG_LINK, REG_OPTION_OPEN_LINK, RegCloseKey, RegCreateKeyExW,
            RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    },
    core::PCWSTR,
    w,
};

const SIZE: usize = 32;

#[derive(Clone)]
struct Location {
    leaf: Vec<u16>,
    pairing: bool,
}

pub(crate) struct Approval(Location);

impl Approval {
    pub(crate) fn current_user() -> Self {
        Self::new("NekoStatusDesktopRust")
    }

    #[cfg(test)]
    pub(crate) fn isolated(id: uuid::Uuid) -> Self {
        Self::new(&format!("NekoStatusDesktopRust.Test-{id}"))
    }

    fn new(leaf: &str) -> Self {
        Self(Location {
            leaf: leaf.encode_utf16().chain([0]).collect(),
            pairing: false,
        })
    }

    pub(crate) fn for_device(mut self) -> Self {
        self.0.pairing = true;
        self
    }

    fn value(&self) -> PCWSTR {
        if self.0.pairing {
            w!("PairingApproval-v1")
        } else {
            w!("StartupApproval-v1")
        }
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Key only owns successful opens, never HKEY_CURRENT_USER.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Approval {
    fn open(&self, edit: bool, create: bool) -> Result<Option<Key>, ()> {
        let mut owner: Option<Key> = None;
        for name in [w!("Software"), self.0.leaf.as_ptr()] {
            let leaf = owner.is_some();
            let parent = owner.as_ref().map_or(HKEY_CURRENT_USER, |k| k.0);
            let mut key = null_mut();
            let mut access = KEY_QUERY_VALUE | KEY_WOW64_64KEY;
            if leaf && edit {
                access |= KEY_SET_VALUE;
            }
            // SAFETY: borrow a live parent and a terminated single component.
            // Open the link itself so a redirected key cannot receive writes.
            let code =
                unsafe { RegOpenKeyExW(parent, name, REG_OPTION_OPEN_LINK, access, &mut key) };
            match code {
                ERROR_SUCCESS => owner = Some(Key(key)),
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if leaf && create => {
                    #[cfg(test)]
                    let options = windows_sys::Win32::System::Registry::REG_OPTION_VOLATILE;
                    #[cfg(not(test))]
                    let options = 0;
                    let mut disposition = 0;
                    // SAFETY: same parent and name. Only the product leaf can
                    // be created. Do not adopt a raced-in existing key.
                    let status = unsafe {
                        RegCreateKeyExW(
                            parent,
                            name,
                            0,
                            null(),
                            options,
                            access,
                            null(),
                            &mut key,
                            &mut disposition,
                        )
                    };
                    if status != ERROR_SUCCESS {
                        return Err(());
                    }
                    owner = Some(Key(key));
                    if disposition != REG_CREATED_NEW_KEY {
                        return Err(());
                    }
                }
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
                _ => return Err(()),
            }
            let mut kind = 0;
            // SAFETY: key stays open. Query only the symbolic link value type.
            let code = unsafe {
                RegQueryValueExW(
                    key,
                    w!("SymbolicLinkValue"),
                    null(),
                    &mut kind,
                    null_mut(),
                    null_mut(),
                )
            };
            match code {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => (),
                ERROR_SUCCESS if kind != REG_LINK => (),
                _ => return Err(()),
            }
        }
        Ok(owner)
    }
}

impl Slot for Approval {
    fn approval_handle(&self) -> Option<Box<dyn Slot>> {
        Some(Box::new(Self(self.0.clone())))
    }

    fn read_handle(&self) -> Option<Box<dyn Slot>> {
        Some(Box::new(Self(self.0.clone())))
    }

    fn read(&self) -> Result<Option<Blob>, ()> {
        let Some(key) = self.open(false, false)? else {
            return Ok(None);
        };
        let mut bytes = Blob::new(vec![0; SIZE]);
        let mut size = SIZE as u32;
        let mut kind = 0;
        // SAFETY: inspect bytes only when the fixed output buffer
        // received the entire value of the expected type and size.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                self.value(),
                null(),
                &mut kind,
                bytes.as_mut_ptr(),
                &mut size,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            ERROR_SUCCESS if kind == REG_BINARY && size == SIZE as u32 => Ok(Some(bytes)),
            // A malformed marker is neither approval nor confirmed absence.
            ERROR_MORE_DATA | ERROR_SUCCESS => Ok(Some(Blob::default())),
            _ => Err(()),
        }
    }

    fn write(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
        if bytes.len() != SIZE {
            return Err(());
        }
        let key = self.open(true, true)?.ok_or(())?;
        // SAFETY: one complete fixed-size value in one registry operation.
        let code = unsafe {
            RegSetValueExW(
                key.0,
                self.value(),
                0,
                REG_BINARY,
                bytes.as_ptr(),
                SIZE as u32,
            )
        };
        (code == ERROR_SUCCESS).then_some(()).ok_or(())
    }

    fn delete(&mut self) -> Result<(), ()> {
        let Some(key) = self.open(true, false)? else {
            return Ok(());
        };
        // SAFETY: remove only this product's fixed approval value.
        let code = unsafe { RegDeleteValueW(key.0, self.value()) };
        match code {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            _ => Err(()),
        }
    }
}
