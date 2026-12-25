//! Read-only legacy checks. Only Clear allows sharing. Recheck before each
//! sensitive step. A snapshot cannot prevent a later launch of another client.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    Clear,
    Running,
    Configured,
    Unknown,
}

pub fn check() -> Conflict {
    #[cfg(windows)]
    {
        classify(win::processes(), win::electron_mutex(), win::startup())
    }
    #[cfg(not(windows))]
    {
        Conflict::Unknown
    }
}

#[cfg(any(windows, test))]
type Probe = Result<bool, ()>;

#[cfg(any(windows, test))]
fn classify(process: Probe, mutex: Probe, launch: Probe) -> Conflict {
    match (process, mutex, launch) {
        (Ok(true), _, _) | (_, Ok(true), _) => Conflict::Running,
        (Ok(false), Ok(false), Ok(true)) => Conflict::Configured,
        (Ok(false), Ok(false), Ok(false)) => Conflict::Clear,
        _ => Conflict::Unknown,
    }
}

#[cfg(any(windows, test))]
fn legacy_image(units: &[u16]) -> Probe {
    let end = units.iter().position(|&c| c == 0).ok_or(())?;
    // Only compare complete ASCII filenames. Never collect a process inventory.
    Ok([
        "NekoStatus.exe",
        "NekoStatusDev.exe",
        "NekoPresenceAgent.exe",
        "NekoNextElectron.exe",
    ]
    .iter()
    .any(|name| {
        name.len() == end
            && name.bytes().zip(units).all(|(expected, &actual)| {
                actual <= 127 && expected.eq_ignore_ascii_case(&(actual as u8))
            })
    }))
}

#[cfg(windows)]
mod win {
    use super::{Probe, legacy_image};
    use std::ptr::null_mut;
    use windows_sys::{
        Win32::{
            Foundation::{
                CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_PATH_NOT_FOUND,
                ERROR_SUCCESS, GetLastError, INVALID_HANDLE_VALUE, SetLastError,
            },
            System::{
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                    TH32CS_SNAPPROCESS,
                },
                Registry::{
                    HKEY_CURRENT_USER, RRF_NOEXPAND, RRF_RT_ANY, RRF_SUBKEY_WOW6464KEY,
                    RegGetValueW,
                },
                Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
            },
        },
        w,
    };

    pub(super) fn processes() -> Probe {
        // SAFETY: process-only snapshot, no inherited handle, PID ignored.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Err(());
        }
        let result = (|| {
            let mut row = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            // SAFETY: valid snapshot and initialized structure of the requested size.
            if unsafe { Process32FirstW(snapshot, &mut row) } == 0 {
                return Err(());
            }
            loop {
                if legacy_image(&row.szExeFile)? {
                    return Ok(true);
                }
                // SAFETY: same live handle and buffer. Never trust a stale end-of-list
                // code from another call or inspect last error after closing.
                unsafe {
                    SetLastError(ERROR_SUCCESS);
                    if Process32NextW(snapshot, &mut row) == 0 {
                        return if GetLastError() == ERROR_NO_MORE_FILES {
                            Ok(false)
                        } else {
                            Err(())
                        };
                    }
                }
            }
        })();
        // SAFETY: one close for every successfully acquired snapshot, including errors.
        if unsafe { CloseHandle(snapshot) } == 0 {
            return Err(());
        }
        result
    }

    pub(super) fn electron_mutex() -> Probe {
        mutex_exists(r"Local\NekoDesktopNext-v2")
    }

    fn mutex_exists(name: &str) -> Probe {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: owned terminated name, non-inheritable handle. Never create,
        // wait for or claim Electron's mutex, including during an installation.
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            // SAFETY: read this thread's error immediately after OpenMutexW.
            return if unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND {
                Ok(false)
            } else {
                Err(())
            };
        }
        // SAFETY: successful OpenMutexW transferred the one handle we close here.
        (unsafe { CloseHandle(handle) } != 0)
            .then_some(true)
            .ok_or(())
    }

    pub(super) fn startup() -> Probe {
        for name in [
            w!("NekoStatusPresenceAgent"),
            w!("NekoStatusPresenceAgentDev"),
            w!("com.koirin.neko-status"),
            w!("com.koirin.neko-status.dev"),
            w!("NekoNextElectron"),
        ] {
            // SAFETY: predefined root, constant terminated names. Ask for existence
            // only, no data buffers. A disabled or malformed entry still counts.
            let code = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
                    name,
                    RRF_RT_ANY | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            match code {
                ERROR_SUCCESS => return Ok(true),
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => (),
                _ => return Err(()),
            }
        }
        Ok(false)
    }

    #[cfg(test)]
    #[test]
    fn checks_existence_without_creating_or_claiming_a_mutex() {
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name = format!(r"Local\NekoRustConflictTest-{}", uuid::Uuid::new_v4());
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        assert_eq!(mutex_exists(&name), Ok(false));
        // SAFETY: the synthetic name remains alive, default security, no ownership.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        assert!(!handle.is_null());
        let present = mutex_exists(&name);
        // SAFETY: successful CreateMutexW, close before checking the results.
        assert_ne!(unsafe { CloseHandle(handle) }, 0);
        assert_eq!(present, Ok(true));
        assert_eq!(mutex_exists(&name), Ok(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_complete_negative_probes_clear_sharing() {
        assert_eq!(classify(Ok(false), Ok(false), Ok(false)), Conflict::Clear);
        assert_eq!(classify(Ok(true), Ok(false), Ok(true)), Conflict::Running);
        assert_eq!(classify(Ok(false), Ok(true), Ok(false)), Conflict::Running);
        assert_eq!(
            classify(Ok(false), Ok(false), Ok(true)),
            Conflict::Configured
        );
        for i in 0..3 {
            let mut probes = [Ok(false); 3];
            probes[i] = Err(());
            let [process, mutex, launch] = probes;
            assert_eq!(classify(process, mutex, launch), Conflict::Unknown);
        }
        #[cfg(not(windows))]
        assert_eq!(check(), Conflict::Unknown);
    }

    #[test]
    fn both_generations_use_exact_basename_comparisons() {
        for (name, matches) in [
            ("NeKoStaTus.exe", true),
            ("NEKOSTATUSDEV.EXE", true),
            ("NekoPresenceAgent.exe", true),
            ("NekoNextElectron.exe", true),
            ("neko-desktop.exe", false),
            ("NekoStatus.exe.bak", false),
        ] {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            assert_eq!(legacy_image(&wide), Ok(matches));
            assert!(legacy_image(&wide[..wide.len() - 1]).is_err());
        }
    }
}
