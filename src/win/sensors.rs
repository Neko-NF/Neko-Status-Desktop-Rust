use crate::monitor::{History, Power, Times};
use windows_sys::Win32::{
    Foundation::{FILETIME, HWND},
    System::{Power::*, SystemInformation::*, Threading::*},
    UI::WindowsAndMessaging::{WM_APP, WM_POWERBROADCAST},
};

#[path = "cpu_groups.rs"]
mod cpu_groups;

pub const CPU_READY: u32 = WM_APP + 0x60;

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

pub fn now() -> u64 {
    // SAFETY: argument-free, monotonic system counter.
    unsafe { GetTickCount64() }
}

fn times(processors: u32) -> Option<Times> {
    let (mut idle, mut kernel, mut user) = Default::default();
    // SAFETY: all three FILETIMEs are live, nonoverlapping outputs.
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0).then(|| Times {
        idle: ticks(idle),
        kernel: ticks(kernel),
        user: ticks(user),
        processors,
    })
}

pub fn sample(h: &mut History, sink: HWND, message: u32) -> bool {
    let times = if message == CPU_READY {
        let Some(times) = cpu_groups::finish(h) else {
            return false;
        };
        times
    } else {
        if message == WM_POWERBROADCAST {
            cpu_groups::interrupt();
            h.reset_cpu();
        }
        // SAFETY: ALL_PROCESSOR_GROUPS requests the machine-wide active count.
        let processors = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        if processors > 64 {
            if cpu_groups::start(sink, processors) {
                return false;
            }
            None
        } else {
            cpu_groups::interrupt();
            (processors > 0).then(|| times(processors)).flatten()
        }
    };
    // SAFETY: each API receives a local, correctly sized output; use readings only on success.
    unsafe {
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
    true
}
