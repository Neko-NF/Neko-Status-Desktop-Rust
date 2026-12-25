use super::Error;
use sha2::{Digest, Sha256};
use std::{fmt::Write, sync::OnceLock};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

pub(super) fn instance() -> &'static str {
    static INSTANCE: OnceLock<String> = OnceLock::new();
    INSTANCE.get_or_init(|| Uuid::new_v4().to_string())
}

pub(super) struct Identity {
    pub name: String,
    pub fingerprint: String,
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.name.zeroize();
        self.fingerprint.zeroize();
    }
}

impl Identity {
    fn new(name: String, cpus: u32, bytes: u64) -> Result<Self, Error> {
        if name.is_empty() || cpus == 0 || bytes == 0 {
            return Err(Error::Identity);
        }
        let input = Zeroizing::new(format!("{name}-win32-x64-{cpus}-{bytes}"));
        let mut fingerprint = String::with_capacity(64);
        for byte in Sha256::digest(input.as_bytes()) {
            write!(fingerprint, "{byte:02x}").map_err(|_| Error::Identity)?;
        }
        Ok(Self { name, fingerprint })
    }

    #[cfg(any(test, not(windows)))]
    pub fn read() -> Result<Self, Error> {
        Self::new("Fixture".into(), 8, 17_179_869_184)
    }

    // Electron's Node os.hostname(), cpus().length, totalmem() use libuv's
    // Winsock hostname, GetSystemInfo and GlobalMemoryStatusEx on Windows.
    #[cfg(all(windows, not(test)))]
    pub fn read() -> Result<Self, Error> {
        use windows_sys::Win32::{
            Networking::WinSock::{GetHostNameW, WSACleanup, WSADATA, WSAStartup},
            System::SystemInformation::{
                GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
            },
        };
        let mut host = [0u16; 256];
        let mut system = SYSTEM_INFO::default();
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: local output buffers have the required sizes and alignment.
        // The Winsock reference is released exactly once on successful startup.
        unsafe {
            if WSAStartup(0x0202, &mut WSADATA::default()) != 0 {
                return Err(Error::Identity);
            }
            let status = GetHostNameW(host.as_mut_ptr(), host.len() as i32);
            WSACleanup();
            if status != 0 || GlobalMemoryStatusEx(&mut memory) == 0 {
                return Err(Error::Identity);
            }
            GetSystemInfo(&mut system);
        }
        let end = host.iter().position(|&ch| ch == 0).ok_or(Error::Identity)?;
        let name = String::from_utf16(&host[..end]).map_err(|_| Error::Identity)?;
        host.zeroize();
        Self::new(name, system.dwNumberOfProcessors, memory.ullTotalPhys)
    }
}
