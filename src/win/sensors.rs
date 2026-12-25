use crate::monitor::{History, Power, Times};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{Power::*, SystemInformation::*, Threading::*},
};

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

pub fn now() -> u64 {
    // SAFETY: argument-free, monotonic system counter.
    unsafe { GetTickCount64() }
}

pub fn sample(h: &mut History) {
    // SAFETY: each API receives a local, correctly sized output; use readings only on success.
    unsafe {
        let (mut idle, mut kernel, mut user) = Default::default();
        let processors = GetActiveProcessorCount(u16::MAX);
        // GetSystemTimes only counts one group on machines with >64 logical CPUs.
        let times = ((1..=64).contains(&processors)
            && GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0)
            .then(|| Times {
                idle: ticks(idle),
                kernel: ticks(kernel),
                user: ticks(user),
                processors,
            });
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let memory =
            (GlobalMemoryStatusEx(&mut mem) != 0).then_some((mem.ullTotalPhys, mem.ullAvailPhys));
        let mut p = SYSTEM_POWER_STATUS::default();
        let power = (GetSystemPowerStatus(&mut p) != 0)
            .then(|| Power::read(p.ACLineStatus, p.BatteryFlag, p.BatteryLifePercent));
        let mut local = Default::default();
        GetLocalTime(&mut local);
        h.observe(
            now(),
            format!(
                "{:02}:{:02}:{:02}",
                local.wHour, local.wMinute, local.wSecond
            ),
            times,
            memory,
            power,
        );
    }
}
