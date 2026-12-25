//! Only known readings can enter a report. AC power and charging are distinct.
use crate::monitor::Power;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Readings {
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub screen: Option<&'static str>,
}

fn readings(power: Option<(u8, u8, u8)>, screen: Option<&'static str>) -> Readings {
    let Some((ac, flags, percent)) = power else {
        return Readings {
            screen,
            ..Default::default()
        };
    };
    let power = Power::read(ac, flags, percent);
    Readings {
        battery: power.battery,
        // SYSTEM_POWER_STATUS.BatteryFlag uses bit 3. Its 255 sentinel
        // sets every bit, including both charging and no-battery.
        charging: (flags <= 0x0f).then_some(flags & 8 != 0),
        screen,
    }
}

#[derive(Default)]
struct Display {
    generation: usize,
    active: bool,
    screen: Option<&'static str>,
}

impl Display {
    fn begin(&mut self) -> Option<usize> {
        self.screen = None;
        self.active = false;
        self.generation = self.generation.checked_add(1)?;
        self.active = true;
        Some(self.generation)
    }

    fn update(&mut self, id: usize, state: Option<u32>) {
        if self.active && self.generation == id {
            self.screen = match state {
                Some(0) => Some("off"),
                Some(1 | 2) => Some("on"), // powered or dimmed
                _ => None,
            };
        }
    }

    fn end(&mut self, id: usize) {
        if self.generation == id {
            self.active = false;
            self.screen = None;
        }
    }
}

#[cfg(all(windows, not(test)))]
pub use native::read;
#[cfg(windows)]
pub use native::watch;

#[cfg(windows)]
mod native {
    use super::Display;
    use std::{ffi::c_void, ptr, sync::Mutex};
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::{
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
                PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
            },
            SystemServices::GUID_SESSION_DISPLAY_STATUS,
        },
        UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE},
    };

    static DISPLAY: Mutex<Display> = Mutex::new(Display {
        generation: 0,
        active: false,
        screen: None,
    });

    #[cfg(not(test))]
    pub fn read() -> super::Readings {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut p = SYSTEM_POWER_STATUS::default();
        // SAFETY: the API writes to a live, correctly sized local output.
        let power = (unsafe { GetSystemPowerStatus(&mut p) } != 0).then_some((
            p.ACLineStatus,
            p.BatteryFlag,
            p.BatteryLifePercent,
        ));
        super::readings(power, DISPLAY.lock().ok().and_then(|state| state.screen))
    }

    // SAFETY: called only with a POWERBROADCAST_SETTING from the power manager.
    // Never interpret a window message's LPARAM as a pointer here.
    unsafe fn display_value(setting: *const c_void) -> Option<u32> {
        if setting.is_null() {
            return None;
        }
        let header = setting.cast::<POWERBROADCAST_SETTING>();
        // SAFETY: read only the fixed header until DataLength is verified.
        unsafe {
            let actual = (&raw const (*header).PowerSetting).read_unaligned();
            let expected = GUID_SESSION_DISPLAY_STATUS;
            if actual.data1 != expected.data1
                || actual.data2 != expected.data2
                || actual.data3 != expected.data3
                || actual.data4 != expected.data4
                || (&raw const (*header).DataLength).read_unaligned() != size_of::<u32>() as u32
            {
                return None;
            }
            let offset = std::mem::offset_of!(POWERBROADCAST_SETTING, Data);
            Some(setting.byte_add(offset).cast::<u32>().read_unaligned())
        }
    }

    unsafe extern "system" fn notify(
        context: *const c_void,
        event: u32,
        setting: *const c_void,
    ) -> u32 {
        if event == PBT_POWERSETTINGCHANGE {
            // SAFETY: this callback is registered only for session display state.
            let value = unsafe { display_value(setting) };
            if let Ok(mut display) = DISPLAY.lock() {
                display.update(context.addr(), value);
            }
        }
        ERROR_SUCCESS
    }

    pub struct Watch {
        id: usize,
        handle: HPOWERNOTIFY,
        parameters: Option<Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>>,
    }

    /// Replace after a session change or resume. Windows delivers the current
    /// value after registration, possibly before the registration call returns.
    pub fn watch() -> Option<Watch> {
        let id = DISPLAY.lock().ok()?.begin()?;
        let mut parameters = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(notify),
            // A generation, never a dereferenceable address. Late callbacks
            // cannot refer to freed state or overwrite a newer subscription.
            Context: ptr::without_provenance_mut(id),
        });
        let mut handle = ptr::null_mut();
        // SAFETY: no display lock is held across either OS call. The boxed
        // subscription remains stable until unregistration.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &GUID_SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_CALLBACK,
                ptr::from_mut(&mut *parameters).cast(),
                &mut handle,
            )
        };
        if result != ERROR_SUCCESS || handle.is_null() {
            DISPLAY.lock().ok()?.end(id);
            return None;
        }
        Some(Watch {
            id,
            handle: handle as HPOWERNOTIFY,
            parameters: Some(parameters),
        })
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            if let Ok(mut display) = DISPLAY.lock() {
                display.end(self.id);
            }
            // SAFETY: this watch owns exactly one registration. In the event
            // of a failed unregister, keep its parameters valid until exit.
            if unsafe { PowerSettingUnregisterNotification(self.handle) } != ERROR_SUCCESS {
                std::mem::forget(self.parameters.take());
            }
        }
    }

    #[test]
    fn callback_accepts_only_the_registered_dword() {
        #[repr(C)]
        struct Message {
            guid: windows_sys::core::GUID,
            length: u32,
            data: u32,
        }
        let decode = |m: &Message| {
            // SAFETY: the test message provides the full header and a DWORD.
            unsafe { display_value(ptr::from_ref(m).cast()) }
        };
        let mut m = Message {
            guid: GUID_SESSION_DISPLAY_STATUS,
            length: 4,
            data: 2,
        };
        assert_eq!(decode(&m), Some(2));
        m.length = 1;
        assert_eq!(decode(&m), None);
        m.length = 4;
        m.guid.data4[7] ^= 1;
        assert_eq!(decode(&m), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_battery_unknown_charge_and_zero_percent_are_distinct() {
        let none = Readings::default();
        assert_eq!(readings(None, None), none);
        assert_eq!(readings(Some((1, 128, 100)), None), none);
        assert_eq!(readings(Some((1, 255, 255)), None), none);
        assert_eq!(readings(Some((1, 255, 52)), None).charging, None);
        assert_eq!(readings(Some((1, 16, 52)), None).charging, None);
        assert_eq!(readings(Some((0, 4, 0)), None).battery, Some(0));
        assert_eq!(readings(Some((1, 8, 255)), None).battery, None);
        assert_eq!(readings(None, Some("off")).screen, Some("off"));
    }

    #[test]
    fn mains_power_does_not_imply_charging() {
        for (ac, flags, percent, charging) in [
            (1, 1, 100, false),
            (1, 0, 55, false),
            (1, 8 | 2, 12, true),
            (255, 8, 50, true),
            (0, 4, 2, false),
        ] {
            let snapshot = readings(Some((ac, flags, percent)), Some("on"));
            assert_eq!(snapshot.battery, Some(percent));
            assert_eq!(snapshot.charging, Some(charging));
        }
    }

    #[test]
    fn resumed_session_waits_for_a_fresh_event_and_ignores_late_callbacks() {
        let mut display = Display::default();
        let old = display.begin().unwrap();
        display.update(old, Some(0));
        assert_eq!(display.screen, Some("off"));
        let current = display.begin().unwrap();
        display.update(old, Some(1));
        assert_eq!(display.screen, None);
        display.update(current, Some(2));
        display.end(old);
        assert_eq!(display.screen, Some("on"));
        display.update(current, Some(3));
        assert_eq!(display.screen, None);
        display.update(current, Some(1));
        assert_eq!(display.screen, Some("on"));
        display.end(current);
        display.update(current, Some(0));
        assert_eq!(display.screen, None);
    }
}
