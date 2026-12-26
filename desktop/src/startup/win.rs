use super::{Error, LIMIT, State, apply, approval, command};
use std::{
    fs::File,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_BINARY,
            REG_CREATED_NEW_KEY, REG_LINK, REG_OPTION_OPEN_LINK, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    },
    core::PCWSTR,
    w,
};

mod alias;

const NAME: PCWSTR = w!("NekoStatusDesktopRust");
const APPROVAL: &[PCWSTR] = &[w!("Explorer"), w!("StartupApproved"), w!("Run")];

pub(super) fn visit(action: Option<bool>, current: &impl Fn() -> bool) -> Result<State, Error> {
    let exe = std::env::current_exe().map_err(|_| Error::Unavailable)?;
    if !exe.is_absolute() {
        return Err(Error::Unavailable);
    }
    let expected = command(exe.to_str().ok_or(Error::Unavailable)?)?;
    let version = open(
        HKEY_CURRENT_USER,
        &[
            w!("Software"),
            w!("Microsoft"),
            w!("Windows"),
            w!("CurrentVersion"),
        ],
        None,
    )?
    .ok_or(Error::Unavailable)?;
    checked_item(version.0, &expected, action, current)
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: each Key owns exactly one opened handle, never a predefined root.
        unsafe { RegCloseKey(self.0) };
    }
}

// Walk one component at a time, opening registry links themselves. Only the Run
// leaf can request write access, and only an explicit enable can create it.
fn open(root: HKEY, parts: &[PCWSTR], action: Option<bool>) -> Result<Option<Key>, Error> {
    let mut parent: Option<Key> = None;
    for (index, part) in parts.iter().enumerate() {
        let leaf = index + 1 == parts.len();
        let base = parent.as_ref().map_or(root, |k| k.0);
        let mut result = null_mut();
        let mut access = KEY_QUERY_VALUE | KEY_WOW64_64KEY;
        if leaf && action.is_some() {
            access |= KEY_SET_VALUE;
        }
        // SAFETY: base stays open for the call. Each part is a static, terminated name.
        let code = unsafe { RegOpenKeyExW(base, *part, REG_OPTION_OPEN_LINK, access, &mut result) };
        match code {
            ERROR_SUCCESS => parent = Some(Key(result)),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if leaf && action == Some(true) => {
                let mut disposition = 0;
                #[cfg(test)]
                let options = windows_sys::Win32::System::Registry::REG_OPTION_VOLATILE;
                #[cfg(not(test))]
                let options = 0;
                // SAFETY: same parent and leaf, default security, two live output variables.
                let created = unsafe {
                    RegCreateKeyExW(
                        base,
                        *part,
                        0,
                        null(),
                        options,
                        access,
                        null(),
                        &mut result,
                        &mut disposition,
                    )
                };
                if created != ERROR_SUCCESS {
                    return Err(Error::Save);
                }
                parent = Some(Key(result));
                if disposition != REG_CREATED_NEW_KEY {
                    return Err(Error::Unavailable);
                }
            }
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            _ => return Err(Error::Unavailable),
        }
        let mut kind = 0;
        // SAFETY: the owner above holds result. Only query the type of the link marker.
        let link = unsafe {
            RegQueryValueExW(
                result,
                w!("SymbolicLinkValue"),
                null(),
                &mut kind,
                null_mut(),
                null_mut(),
            )
        };
        match link {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => (),
            ERROR_SUCCESS if kind != REG_LINK => (),
            _ => return Err(Error::Unavailable),
        }
    }
    Ok(parent)
}

impl Key {
    fn read(&self) -> Result<Option<(u32, Vec<u8>)>, Error> {
        let mut bytes = vec![0; LIMIT];
        let mut size = bytes.len() as u32;
        let mut kind = 0;
        // SAFETY: the key and output buffers stay live. Inspect bytes only on success.
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                NAME,
                null(),
                &mut kind,
                bytes.as_mut_ptr(),
                &mut size,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            ERROR_SUCCESS if size as usize <= bytes.len() => {
                bytes.truncate(size as usize);
                Ok(Some((kind, bytes)))
            }
            ERROR_MORE_DATA => Err(Error::Other),
            _ => Err(Error::Unavailable),
        }
    }

    fn state(&self, expected: &[u8]) -> Result<(State, Vec<File>), Error> {
        let state = match self.read() {
            Ok(None) => State::Off,
            Ok(Some((REG_SZ, data))) if data == expected => State::Registered,
            Ok(Some((REG_SZ, data))) => {
                if let Some(held) = alias::lock(expected, &data)
                    && self.read()? == Some((REG_SZ, data))
                {
                    return Ok((State::Registered, held));
                }
                State::Other
            }
            Ok(Some(_)) | Err(Error::Other) => State::Other,
            Err(error) => return Err(error),
        };
        Ok((state, Vec::new()))
    }
}

#[cfg(test)]
fn item(version: HKEY, expected: &[u8], action: Option<bool>) -> Result<State, Error> {
    checked_item(version, expected, action, &|| true)
}

fn checked_item(
    version: HKEY,
    expected: &[u8],
    action: Option<bool>,
    authorized: &impl Fn() -> bool,
) -> Result<State, Error> {
    if action.is_some() && !authorized() {
        return Err(Error::Unavailable);
    }
    let Some(run) = open(version, &[w!("Run")], action)? else {
        return Ok(State::Off);
    };
    let (current, _held) = run.state(expected)?;
    let state = apply(current, action, |enable| {
        // The file identity and registry reads may outlive the window.
        if !authorized() {
            return Err(Error::Unavailable);
        }
        // SAFETY: inspect, edit and verify the same open key and fixed name.
        // The exact REG_SZ command is bounded and includes its UTF-16 terminator.
        let code = unsafe {
            if enable {
                RegSetValueExW(
                    run.0,
                    NAME,
                    0,
                    REG_SZ,
                    expected.as_ptr(),
                    expected.len() as u32,
                )
            } else {
                RegDeleteValueW(run.0, NAME)
            }
        };
        if code != ERROR_SUCCESS {
            return Err(Error::Save);
        }
        match run.read() {
            Ok(Some((REG_SZ, data))) if enable && data == expected => Ok(State::Registered),
            Ok(None) if !enable => Ok(State::Off),
            _ => Err(Error::Save),
        }
    })?;
    if !state.registered() {
        return Ok(state);
    }
    let hint = match open(version, APPROVAL, None) {
        Ok(Some(key)) => key.read(),
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    };
    Ok(match hint {
        Ok(None) => State::Registered,
        Ok(Some((REG_BINARY, data))) => approval(&data),
        _ => State::Unconfirmed,
    })
}

#[cfg(test)]
mod tests;
