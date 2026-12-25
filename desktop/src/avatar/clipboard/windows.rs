use super::{CHANGED, Error, Instant, MAX_FILE, Paste, Source, UNSUPPORTED};
use windows_sys::{
    Win32::{
        Foundation::HGLOBAL,
        System::{
            DataExchange::{
                CloseClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
            },
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::CF_DIB,
        },
    },
    w,
};
use zeroize::Zeroizing;

const BUSY: &str = "无法读取剪贴板。请再按一次 Ctrl+V，或选择图片。";

struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: created only after OpenClipboard succeeds on this thread.
        unsafe {
            CloseClipboard();
        }
    }
}

struct Locked(HGLOBAL);
impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: the open clipboard still owns this handle. Never free it.
        unsafe {
            GlobalUnlock(self.0);
        }
    }
}

impl Paste {
    // Invoked directly by the picker's Ctrl+V handler, never on focus or render.
    pub(crate) fn requested() -> Result<Self, &'static str> {
        // SAFETY: this query does not access any clipboard data.
        let serial = unsafe { GetClipboardSequenceNumber() };
        if serial == 0 {
            return Err(BUSY);
        }
        Ok(Self {
            serial,
            at: Instant::now(),
        })
    }

    pub(crate) fn read(self, active: &dyn Fn() -> bool) -> Result<Source, &'static str> {
        let (dib, bytes) = self.copy_image(active)?;
        if !active() {
            return Err(CHANGED);
        }
        Self::decode(dib, &bytes)
    }

    fn copy_image(
        &self,
        active: &dyn Fn() -> bool,
    ) -> Result<(bool, Zeroizing<Vec<u8>>), &'static str> {
        // SAFETY: all access is synchronous on one worker. The data handle
        // and lock are scoped inside Clipboard. No clipboard writes occur.
        unsafe {
            let current = || active() && self.current(GetClipboardSequenceNumber());
            if !current() {
                return Err(CHANGED);
            }
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err(BUSY);
            }
            let _clipboard = Clipboard;
            let dib = u32::from(CF_DIB);
            let format = [
                w!("PNG"),
                w!("image/png"),
                w!("JFIF"),
                w!("GIF"),
                w!("WebP"),
            ]
            .into_iter()
            .map(|name| RegisterClipboardFormatW(name))
            .chain([dib])
            .find(|&id| id != 0 && IsClipboardFormatAvailable(id) != 0)
            .ok_or(UNSUPPORTED)?;
            if !current() {
                return Err(CHANGED);
            }
            let data = GetClipboardData(format);
            if data.is_null() {
                return Err(BUSY);
            }
            // Delayed rendering can invalidate a previously selected item.
            if !current() {
                return Err(CHANGED);
            }
            let len = GlobalSize(data);
            if len == 0 {
                return Err(UNSUPPORTED);
            }
            if len as u64 > MAX_FILE {
                return Err(Error::TooLarge.message());
            }
            let ptr = GlobalLock(data);
            if ptr.is_null() {
                return Err(BUSY);
            }
            let _locked = Locked(data);
            // SAFETY: GlobalSize determines the readable extent. Copy once
            // while locked, then release both guards before decoding.
            let raw = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
            Ok((format == dib, Zeroizing::new(raw.to_vec())))
        }
    }
}
