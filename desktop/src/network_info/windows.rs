use super::{Counter, Observation, Sampler, Snapshot};
use std::{
    hash::{BuildHasher, RandomState},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr, slice,
    time::Duration,
};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Foundation::{ERROR_SUCCESS, HANDLE},
        NetworkManagement::{IpHelper::*, Ndis::*},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Registry::{HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::*,
            SystemServices::VER_NT_WORKSTATION,
            Threading::{
                ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, OpenProcessToken,
            },
            WindowsProgramming::QueryUnbiasedInterruptTime,
        },
    },
    core::w,
};

impl Sampler {
    pub fn sample(&mut self) -> Snapshot {
        let rows = adapters(&self.key);
        let mut awake = 0;
        // SAFETY: the two clocks have no caller-owned state except the local
        // output value. ALL_PROCESSOR_GROUPS returns the system-wide count.
        let (uptime, ok, cpus) = unsafe {
            (
                Duration::from_millis(GetTickCount64()),
                QueryUnbiasedInterruptTime(&mut awake) != 0,
                GetActiveProcessorCount(ALL_PROCESSOR_GROUPS),
            )
        };
        let network = self.observe(rows.filter(|_| ok).map(|rows| Observation {
            uptime,
            awake: Duration::from_millis(awake / 10_000),
            rows,
        }));
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: fully sized writable structure with its length initialized.
        let valid = unsafe { GlobalMemoryStatusEx(&mut mem) } != 0
            && mem.ullTotalPhys != 0
            && mem.ullAvailPhys <= mem.ullTotalPhys;
        Snapshot {
            os_version: os_version(),
            architecture: architecture(),
            cpu_model: self.model.get_or_init(processor_name).clone(),
            elevated: elevated(),
            logical_processors: (cpus > 0).then_some(cpus),
            uptime,
            memory_total: valid.then_some(mem.ullTotalPhys),
            memory_available: valid.then_some(mem.ullAvailPhys),
            network,
        }
    }
}

// Use the first logical processor, as the original os.cpus()[0] did.
// Only the model label is read, once per information page.
fn processor_name() -> Option<String> {
    let mut value = [0u16; 160];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: both registry names are static, terminated strings and the
    // byte count covers exactly the writable UTF-16 buffer on entry.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != ERROR_SUCCESS || !bytes.is_multiple_of(2) {
        return None;
    }
    model_label(value.get(..bytes as usize / 2)?)
}

fn model_label(raw: &[u16]) -> Option<String> {
    let label = String::from_utf16(raw.strip_suffix(&[0])?).ok()?;
    if label
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    (!label.is_empty()).then_some(label)
}

fn elevated() -> Option<bool> {
    let mut raw = ptr::null_mut();
    // SAFETY: only the current process token is queried. The owned handle
    // closes on every return path. No user or group information is requested.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 || raw.is_null() {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(raw);
        let mut value = TOKEN_ELEVATION::default();
        let mut used = 0;
        let size = size_of::<TOKEN_ELEVATION>() as u32;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut value).cast(),
            size,
            &mut used,
        ) == 0
            || used != size
        {
            return None;
        }
        Some(value.TokenIsElevated != 0)
    }
}

fn os_version() -> Option<String> {
    let mut v = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };
    // SAFETY: RtlGetVersion accepts the extended layout when the size
    // names it. Its product type distinguishes server and workstation.
    if unsafe { RtlGetVersion(ptr::from_mut(&mut v).cast()) } != 0 || v.dwBuildNumber == 0 {
        return None;
    }
    Some(version(&v))
}

fn version(v: &OSVERSIONINFOEXW) -> String {
    let (major, minor, build) = (v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber);
    if (major, minor) == (10, 0) && u32::from(v.wProductType) == VER_NT_WORKSTATION {
        let product = if build >= 22_000 { "11" } else { "10" };
        format!("Windows {product} · {build}")
    } else {
        format!("Windows {major}.{minor}.{build}")
    }
}

fn architecture() -> Option<&'static str> {
    // GetNativeSystemInfo can report the emulated architecture on ARM64.
    // IsWow64Process2 is unavailable on early Windows 10 builds.
    type Machine = unsafe extern "system" fn(HANDLE, *mut u16, *mut u16) -> i32;
    // SAFETY: kernel32 remains loaded for this process. The named export is
    // called with its documented ABI, a pseudo-handle and two live outputs.
    unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll"));
        if !module.is_null()
            && let Some(symbol) = GetProcAddress(module, c"IsWow64Process2".as_ptr().cast())
        {
            let query: Machine = std::mem::transmute(symbol);
            let (mut process, mut native) = (0, 0);
            if query(GetCurrentProcess(), &mut process, &mut native) == 0 {
                return None;
            }
            return match native {
                IMAGE_FILE_MACHINE_AMD64 => Some("x64"),
                IMAGE_FILE_MACHINE_ARM64 => Some("ARM64"),
                IMAGE_FILE_MACHINE_I386 => Some("x86"),
                IMAGE_FILE_MACHINE_ARMNT => Some("ARM"),
                _ => None,
            };
        }
        let mut info = SYSTEM_INFO::default();
        GetNativeSystemInfo(&mut info);
        match info.Anonymous.Anonymous.wProcessorArchitecture {
            PROCESSOR_ARCHITECTURE_AMD64 => Some("x64"),
            PROCESSOR_ARCHITECTURE_ARM64 => Some("ARM64"),
            PROCESSOR_ARCHITECTURE_INTEL => Some("x86"),
            PROCESSOR_ARCHITECTURE_ARM => Some("ARM"),
            _ => None,
        }
    }
}

struct Table(*mut MIB_IF_TABLE2);
impl Drop for Table {
    fn drop(&mut self) {
        // SAFETY: this guard exclusively owns one successful GetIfTable2 result.
        unsafe { FreeMibTable(self.0.cast()) }
    }
}

fn adapters(key: &RandomState) -> Option<Vec<Counter>> {
    let mut raw = ptr::null_mut();
    // SAFETY: the returned table lives until the guard drops. Read the SDK's
    // correctly aligned Table field, not the bytes just after NumEntries.
    unsafe {
        if GetIfTable2(&mut raw) != ERROR_SUCCESS || raw.is_null() {
            return None;
        }
        let table = Table(raw);
        let n = (*table.0).NumEntries as usize;
        if n > 4096 {
            return None;
        }
        if n == 0 {
            return Some(Vec::new());
        }
        let first = (&raw const (*table.0).Table).cast::<MIB_IF_ROW2>();
        counters(slice::from_raw_parts(first, n), key)
    }
}

fn counters(rows: &[MIB_IF_ROW2], key: &RandomState) -> Option<Vec<Counter>> {
    let mut out = Vec::new();
    for row in rows {
        // MIB_IF_ROW2 flags in SDK order. Require HardwareInterface (bit 0),
        // allow either ConnectorPresent (bit 2), and reject filters, endpoints,
        // unauthenticated, disconnected, low power and paused devices.
        if row.InterfaceAndOperStatusFlags._bitfield & !0x04 != 0x01
            || row.OperStatus != IfOperStatusUp
            || row.AdminStatus != NET_IF_ADMIN_STATUS_UP
            || row.MediaConnectState != MediaConnectStateConnected
            || row.TunnelType != TUNNEL_TYPE_NONE
            || row.AccessType == NET_IF_ACCESS_LOOPBACK
            || !matches!(
                row.Type,
                IF_TYPE_ETHERNET_CSMACD
                    | IF_TYPE_IEEE80211
                    | IF_TYPE_GIGABITETHERNET
                    | IF_TYPE_FASTETHER
                    | IF_TYPE_FASTETHER_FX
                    | IF_TYPE_WWANPP
                    | IF_TYPE_WWANPP2
            )
        {
            continue;
        }
        // SAFETY: NET_LUID_LH's Value is the entire 64-bit union.
        let luid = unsafe { row.InterfaceLuid.Value };
        if luid == 0 || out.len() == 64 {
            return None;
        }
        out.push(Counter {
            tag: key.hash_one((luid, row.InterfaceIndex)),
            received: row.InOctets,
            sent: row.OutOctets,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opt in to reading local system and interface counters on Windows"]
    fn native_snapshot_has_no_rate_without_a_baseline() {
        let mut sampler = Sampler::default();
        let sample = sampler.sample();
        assert!(sample.os_version.is_some());
        assert!(sample.elevated.is_some());
        assert!(sample.logical_processors.is_some());
        assert!(sample.architecture.is_some());
        assert!(sample.memory_total.is_some() && sample.memory_available.is_some());
        assert!(sample.network.is_some_and(|n| n.rates.is_none()));
    }

    #[test]
    fn processor_model_ignores_padding_and_rejects_invalid_values() {
        let parse = |value: &str| model_label(&value.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            parse("  Example(R)   Desktop CPU  \0").as_deref(),
            Some("Example(R) Desktop CPU")
        );
        for value in [
            "missing terminator",
            "  \0",
            "two\0names\0",
            "text\u{202e}hidden\0",
        ] {
            assert!(parse(value).is_none());
        }
        assert!(model_label(&[0xd800, 0]).is_none());
    }

    #[test]
    fn only_up_physical_supported_links_enter_the_total() {
        let mut good = MIB_IF_ROW2 {
            Type: IF_TYPE_IEEE80211,
            AdminStatus: NET_IF_ADMIN_STATUS_UP,
            OperStatus: IfOperStatusUp,
            MediaConnectState: MediaConnectStateConnected,
            InOctets: 500,
            OutOctets: 100,
            InterfaceLuid: NET_LUID_LH { Value: 11 },
            ..Default::default()
        };
        good.InterfaceAndOperStatusFlags._bitfield = 5;
        let mut rows = vec![good];
        for flag in [0, 3, 9, 17, 33, 65, 129] {
            let mut filtered = good;
            filtered.InterfaceAndOperStatusFlags._bitfield = flag;
            rows.push(filtered);
        }
        rows.extend([
            MIB_IF_ROW2 {
                Type: IF_TYPE_PPP,
                ..good
            },
            MIB_IF_ROW2 {
                Type: IF_TYPE_SOFTWARE_LOOPBACK,
                ..good
            },
            MIB_IF_ROW2 {
                TunnelType: TUNNEL_TYPE_TEREDO,
                ..good
            },
            MIB_IF_ROW2 {
                OperStatus: IfOperStatusDown,
                ..good
            },
            MIB_IF_ROW2 {
                MediaConnectState: MediaConnectStateDisconnected,
                ..good
            },
            MIB_IF_ROW2 {
                AdminStatus: NET_IF_ADMIN_STATUS_DOWN,
                ..good
            },
        ]);
        let accepted = counters(&rows, &RandomState::new()).unwrap();
        assert_eq!(accepted.len(), 1);
        assert_eq!((accepted[0].received, accepted[0].sent), (500, 100));
    }

    #[test]
    fn display_build_without_claiming_server_is_windows_eleven() {
        let mut version_info = OSVERSIONINFOEXW {
            dwMajorVersion: 10,
            dwBuildNumber: 19045,
            wProductType: VER_NT_WORKSTATION as u8,
            ..Default::default()
        };
        assert_eq!(version(&version_info), "Windows 10 · 19045");
        version_info.dwBuildNumber = 22631;
        assert_eq!(version(&version_info), "Windows 11 · 22631");
        version_info.wProductType = 3;
        assert_eq!(version(&version_info), "Windows 10.0.22631");
    }
}
