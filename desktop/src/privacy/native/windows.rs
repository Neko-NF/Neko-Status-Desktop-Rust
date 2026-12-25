//! The live source is excluded from tests. Only the memory DC, bitmap and
//! pixel conversion are shared with the synthetic Windows fixture.
#[cfg(not(test))]
use super::{Attempt, Focus, Source, mosaic::Protected, seal};
use super::{HEIGHT, WIDTH};
use crate::privacy::manual;
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::HANDLE, Graphics::Gdi::*};
#[cfg(not(test))]
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, GetLastError, HWND, SetLastError},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::*,
};
use zeroize::Zeroizing;

#[cfg(not(test))]
pub(super) struct Desktop;

#[cfg(not(test))]
pub(super) struct Process(HANDLE);

#[cfg(not(test))]
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: owned non-inheritable OpenProcess handle, closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

fn valid(handle: HANDLE) -> bool {
    !handle.is_null() && handle as isize != -1
}

#[cfg(not(test))]
impl Source for Desktop {
    type Process = Process;

    fn unlocked(&self) -> bool {
        crate::desktop_guard::available()
    }

    fn foreground(&self) -> Option<Focus> {
        // SAFETY: borrowed HWND, no pointer sent to its owner. The output PID
        // is live for the call. Recheck foreground after querying ownership.
        unsafe {
            let hwnd = GetForegroundWindow();
            if !valid(hwnd) || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(hwnd, &mut pid);
            (GetForegroundWindow() == hwnd).then_some(Focus {
                hwnd: hwnd as isize,
                pid,
                tid,
            })
        }
    }

    fn open(&self, pid: u32) -> Option<Process> {
        // SAFETY: limited query only. Never inherit or reuse process handles.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        valid(handle).then(|| Process(handle))
    }

    fn path(&self, process: &Process, buffer: &mut [u16]) -> Option<usize> {
        let mut units = u32::try_from(buffer.len()).ok()?;
        // SAFETY: borrowed live handle and a writable buffer sized in UTF-16
        // units. The returned count and terminator are validated by the caller.
        let ok =
            unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut units) };
        (ok != 0).then_some(units as usize)
    }

    fn length(&self, focus: Focus) -> Option<usize> {
        // SAFETY: query a freshly rechecked external HWND. A zero result is
        // ambiguous unless the calling thread's last error was cleared first.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let len = GetWindowTextLengthW(focus.hwnd as HWND);
            if len == 0 && GetLastError() != ERROR_SUCCESS {
                return None;
            }
            len.try_into().ok()
        }
    }

    fn text(&self, focus: Focus, buffer: &mut [u16]) -> Option<usize> {
        let capacity = i32::try_from(buffer.len()).ok()?;
        // SAFETY: the rechecked foreign HWND is borrowed. The full capacity
        // includes space for a terminator, and the API retains no pointer.
        let n = unsafe { GetWindowTextW(focus.hwnd as HWND, buffer.as_mut_ptr(), capacity) };
        n.try_into().ok()
    }

    fn image(&self, check: impl Fn() -> Attempt<()>) -> Attempt<Option<Protected>> {
        // SAFETY: the guard returns this display DC on the calling thread.
        let primary = Primary(unsafe { GetDC(null_mut()) });
        let Some(target) = Thumbnail::new(primary.0) else {
            return Ok(None);
        };
        check()?;
        let copied = primary.copy_to(&target);
        check()?;
        if !copied {
            return Ok(None);
        }
        let pixels = target.read();
        check()?;
        Ok(pixels.and_then(|mut bgra| seal(&mut bgra)))
    }
}

const W: i32 = WIDTH as i32;
const H: i32 = HEIGHT as i32;

#[cfg(not(test))]
pub(super) fn clear(
    check: &dyn Fn() -> Attempt<[i32; 2]>,
    epoch: u64,
    current: &dyn Fn() -> bool,
) -> Attempt<Option<manual::Frame>> {
    let source = check()?;
    let Some(size) = manual::fit(source) else {
        return Ok(None);
    };
    // SAFETY: the DC is released on this thread before encoding. Only the
    // primary rectangle just checked by the screen guard may be copied.
    let primary = Primary(unsafe { GetDC(null_mut()) });
    let Some(target) = Thumbnail::new_sized(primary.0, size) else {
        return Ok(None);
    };
    check()?;
    let copied = primary.copy_checked(&target, source);
    drop(primary);
    check()?;
    if !copied {
        return Ok(None);
    }
    let pixels = target.read();
    check()?;
    let frame = pixels.and_then(|bgra| manual::encode(size, bgra, epoch, current));
    check()?;
    Ok(frame)
}

#[cfg(not(test))]
struct Primary(HDC);

#[cfg(not(test))]
impl Drop for Primary {
    fn drop(&mut self) {
        if valid(self.0) {
            // SAFETY: paired with GetDC(NULL) on this thread.
            unsafe { ReleaseDC(null_mut(), self.0) };
        }
    }
}

#[cfg(not(test))]
impl Primary {
    fn copy_to(&self, target: &Thumbnail) -> bool {
        self.copy_checked(target, Self::size())
    }

    fn size() -> [i32; 2] {
        // SAFETY: query-only calls for the primary display.
        unsafe { [GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] }
    }

    fn copy_checked(&self, target: &Thumbnail, [w, h]: [i32; 2]) -> bool {
        Self::size() == [w, h] && target.copy_from(self.0, w, h) && Self::size() == [w, h]
    }
}

#[derive(Default)]
struct Thumbnail {
    size: [i32; 2],
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
}

impl Thumbnail {
    fn new(source: HDC) -> Option<Self> {
        Self::new_sized(source, [W, H])
    }

    fn new_sized(source: HDC, size: [i32; 2]) -> Option<Self> {
        if !valid(source) || manual::fit(size)? != size {
            return None;
        }
        // SAFETY: borrow a live source DC. Each acquired handle is owned by
        // the guard before the next fallible step. Only a small bitmap is allocated.
        unsafe {
            let mut t = Self {
                size,
                dc: CreateCompatibleDC(source),
                ..Self::default()
            };
            if !valid(t.dc) {
                return None;
            }
            t.bitmap = CreateCompatibleBitmap(source, size[0], size[1]);
            if !valid(t.bitmap) {
                return None;
            }
            t.original = SelectObject(t.dc, t.bitmap);
            if !valid(t.original)
                || SetStretchBltMode(t.dc, HALFTONE) == 0
                || SetBrushOrgEx(t.dc, 0, 0, null_mut()) == 0
            {
                return None;
            }
            Some(t)
        }
    }

    fn copy_from(&self, source: HDC, width: i32, height: i32) -> bool {
        let [w, h] = self.size;
        // SAFETY: both DCs are live on this thread. The destination bitmap
        // has exactly w by h pixels, regardless of the source dimensions.
        width >= w
            && height >= h
            && unsafe { StretchBlt(self.dc, 0, 0, w, h, source, 0, 0, width, height, SRCCOPY) != 0 }
    }

    fn read(mut self) -> Option<Zeroizing<Vec<u8>>> {
        let [w, h] = self.size;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = Zeroizing::new(vec![0u8; (w * h * 4) as usize]);
        // SAFETY: GetDIBits requires a deselected bitmap. Top-down 32-bit
        // BI_RGB has no color table and a DWORD-aligned stride of w * 4.
        unsafe {
            if SelectObject(self.dc, self.original) != self.bitmap {
                return None;
            }
            self.original = null_mut();
            let lines = GetDIBits(
                self.dc,
                self.bitmap,
                0,
                h as u32,
                bgra.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            );
            (lines == h).then_some(bgra)
        }
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: restore the original selection before deleting the memory
        // DC, then the owned bitmap.
        unsafe {
            if valid(self.original) {
                SelectObject(self.dc, self.original);
            }
            if valid(self.dc) {
                DeleteDC(self.dc);
            }
            if valid(self.bitmap) {
                DeleteObject(self.bitmap);
            }
        }
    }
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
