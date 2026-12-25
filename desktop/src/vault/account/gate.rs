//! CRED_PERSIST_LOCAL_MACHINE is visible across logon sessions of one
//! Windows user, whereas the resident single-instance guard is per session.
//! A transient kernel object serializes cooperating writers across sessions.
//! WinCred still cannot compare-and-swap against unrelated applications.
use super::AccountError;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, SetLastError,
    },
    Security::{
        GetLengthSid, GetTokenInformation, IsValidSid, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken},
};

pub(super) struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: created only for an owned, successfully opened handle.
        unsafe { CloseHandle(self.0) };
    }
}

// No usernames in object names. Never use a shared fallback if the process
// token cannot be queried or the object cannot be created.
fn user_lock_name() -> Option<Vec<u16>> {
    #[repr(C)]
    struct Buffer {
        token: TOKEN_USER,
        sid_space: [u8; SECURITY_MAX_SID_SIZE as usize],
    }

    let mut raw = null_mut();
    // SAFETY: the pseudo-handle is valid for the current process and raw
    // receives the owned token handle only on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return None;
    }
    let token = Handle(raw);
    let mut buf = Buffer {
        token: TOKEN_USER::default(),
        sid_space: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let mut used = 0;
    // SAFETY: the output area is aligned as TOKEN_USER, with room for the
    // variable-length SID. Both output pointers stay valid across the call.
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            (&raw mut buf).cast(),
            size_of::<Buffer>() as u32,
            &mut used,
        )
    } == 0
        || used as usize > size_of::<Buffer>()
    {
        return None;
    }
    let sid = buf.token.User.Sid;
    let at = (sid as usize).checked_sub((&raw const buf) as usize)?;
    if at < size_of::<TOKEN_USER>() || at.checked_add(8)? > used as usize {
        return None;
    }
    // SAFETY: a successful TokenUser query supplies a SID inside buf.
    if unsafe { IsValidSid(sid) } == 0 {
        return None;
    }
    // SAFETY: the SID was validated and buf has not moved.
    let n = unsafe { GetLengthSid(sid) } as usize;
    if n == 0 || at.checked_add(n)? > used as usize {
        return None;
    }
    // SAFETY: the byte range was checked against the returned buffer size.
    let key = Sha256::digest(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), n) });
    let mut name = String::from("Global\\NekoDesktop.Account.v1.");
    for byte in key {
        write!(&mut name, "{byte:02x}").ok()?;
    }
    Some(name.encode_utf16().chain([0]).collect())
}

pub(super) fn acquire() -> Result<Handle, AccountError> {
    let name = user_lock_name().ok_or(AccountError::Busy)?;
    // SAFETY: name is terminated and lives through the call. We use the
    // object's lifetime, not thread ownership: contention never blocks.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let raw = CreateMutexW(null(), 0, name.as_ptr());
        if raw.is_null() {
            return Err(AccountError::Busy);
        }
        let handle = Handle(raw);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(AccountError::Busy);
        }
        Ok(handle)
    }
}
