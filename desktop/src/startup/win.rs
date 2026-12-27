use super::{Change, Error, LIMIT, Launch, Registration, State, apply, approval, command, encode};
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

pub(super) fn visit(
    action: Option<Change>,
    current: &impl Fn() -> bool,
) -> Result<Registration, Error> {
    let exe = std::env::current_exe().map_err(|_| Error::Unavailable)?;
    if !exe.is_absolute() {
        return Err(Error::Unavailable);
    }
    let commands = Commands::new(exe.to_str().ok_or(Error::Unavailable)?)?;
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
    registration(version.0, &commands, action, current)
}

struct Commands {
    tray: Vec<u8>,
    window: Vec<u8>,
}

impl Commands {
    fn new(path: &str) -> Result<Self, Error> {
        Ok(Self {
            tray: command(path)?,
            window: encode(path, "--foreground")?,
        })
    }

    fn get(&self, launch: Launch) -> &[u8] {
        match launch {
            Launch::Tray => &self.tray,
            Launch::Window => &self.window,
        }
    }

    fn recognize(&self, bytes: &[u8]) -> Option<(Launch, Vec<File>)> {
        if bytes == self.tray.as_slice() {
            return Some((Launch::Tray, Vec::new()));
        }
        if bytes == self.window.as_slice() {
            return Some((Launch::Window, Vec::new()));
        }
        alias::lock(&self.tray, bytes)
    }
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
}

#[cfg(test)]
fn checked_item(
    version: HKEY,
    expected: &[u8],
    action: Option<bool>,
    authorized: &impl Fn() -> bool,
) -> Result<State, Error> {
    let (path, mode) = alias::program(expected).ok_or(Error::Unavailable)?;
    let change = action.map(|enable| Change {
        before: (!enable).then_some(mode),
        after: enable.then_some(mode),
    });
    registration(version, &Commands::new(&path)?, change, authorized).map(|entry| entry.state)
}

#[cfg(test)]
fn item(version: HKEY, expected: &[u8], action: Option<bool>) -> Result<State, Error> {
    checked_item(version, expected, action, &|| true)
}

fn registration(
    version: HKEY,
    commands: &Commands,
    action: Option<Change>,
    authorized: &impl Fn() -> bool,
) -> Result<Registration, Error> {
    if action.is_some() && !authorized() {
        return Err(Error::Unavailable);
    }
    let create = action.map(|edit| edit.before.is_none() && edit.after.is_some());
    let Some(run) = open(version, &[w!("Run")], create)? else {
        if action.is_some_and(|edit| edit.after.is_some()) {
            return Err(Error::Other);
        }
        return Ok(Registration {
            state: State::Off,
            launch: None,
        });
    };
    let original = match run.read() {
        Ok(value) => value,
        Err(Error::Other) if action.is_none() => {
            return Ok(Registration {
                state: State::Other,
                launch: None,
            });
        }
        Err(error) => return Err(error),
    };
    let (current, launch, _held) = match &original {
        None => (State::Off, None, Vec::new()),
        Some((REG_SZ, bytes)) => {
            if let Some((mode, held)) = commands.recognize(bytes)
                && run.read()? == original
            {
                (State::Registered, Some(mode), held)
            } else {
                (State::Other, None, Vec::new())
            }
        }
        _ => (State::Other, None, Vec::new()),
    };
    let desired = action.map_or(launch, |edit| edit.after);
    if action.is_some_and(|edit| edit.before != launch && edit.after != launch) {
        return Err(Error::Other);
    }
    let write = |enable| {
        if run.read()? != original {
            return Err(Error::Other);
        }
        if !authorized() {
            return Err(Error::Unavailable);
        }
        let expected = desired.map(|mode| commands.get(mode));
        // SAFETY: inspect, edit and verify the same open key and fixed name.
        // Both REG_SZ commands include the terminator and fit the Run limit.
        let code = unsafe {
            if let Some(bytes) = expected {
                RegSetValueExW(run.0, NAME, 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32)
            } else {
                RegDeleteValueW(run.0, NAME)
            }
        };
        if code != ERROR_SUCCESS {
            return Err(Error::Save);
        }
        match run.read() {
            Ok(Some((REG_SZ, data))) if enable && expected == Some(data.as_slice()) => {
                Ok(State::Registered)
            }
            Ok(None) if !enable => Ok(State::Off),
            _ => Err(Error::Save),
        }
    };
    let state = if launch.is_some() && desired.is_some() && launch != desired {
        write(true)?
    } else {
        apply(current, action.map(|edit| edit.after.is_some()), write)?
    };
    if !state.registered() {
        return Ok(Registration {
            state,
            launch: None,
        });
    }
    let hint = match open(version, APPROVAL, None) {
        Ok(Some(key)) => key.read(),
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    };
    let state = match hint {
        Ok(None) => State::Registered,
        Ok(Some((REG_BINARY, data))) => approval(&data),
        _ => State::Unconfirmed,
    };
    Ok(Registration {
        state,
        launch: desired,
    })
}

#[cfg(test)]
mod tests;
