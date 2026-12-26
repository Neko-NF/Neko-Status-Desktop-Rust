//! Called from a dedicated thread for a built-in destination only.
pub(crate) fn open(url: &'static str, current: impl FnOnce() -> bool) -> bool {
    use windows_sys::{
        Win32::{
            System::Com::*,
            UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
        },
        w,
    };
    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: url.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: A dedicated STA with no message loop. The fixed URL and verb
    // live through the synchronous handoff. No process handle is requested.
    unsafe {
        if CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        ) < 0
        {
            return false;
        }
        let ok = current() && ShellExecuteExW(&mut request) != 0;
        CoUninitialize();
        ok
    }
}
