//! Writing the explicitly requested summary never reads the old clipboard.
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GetLastError, GlobalFree, HWND, SetLastError},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
    UI::Input::KeyboardAndMouse::GetActiveWindow,
};

pub(super) fn write(owner: isize, summary: &str) -> Result<(), &'static str> {
    const FAILED: &str = "无法复制摘要，请稍后重试。";
    let owner = owner as HWND;
    let text: Vec<u16> = summary.encode_utf16().chain([0]).collect();
    // SAFETY: only the active window on this UI thread may own the clipboard.
    // We fill a new zeroed, movable block before opening or clearing anything.
    // Ownership passes to Windows only when SetClipboardData succeeds.
    unsafe {
        if owner.is_null() || owner != GetActiveWindow() {
            return Err("请回到体检窗口后重新复制。");
        }
        let bytes = std::mem::size_of_val(text.as_slice());
        let block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes);
        if block.is_null() {
            return Err(FAILED);
        }
        let dst = GlobalLock(block);
        if dst.is_null() {
            GlobalFree(block);
            return Err(FAILED);
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), dst.cast(), text.len());
        SetLastError(ERROR_SUCCESS);
        if GlobalUnlock(block) != 0 || GetLastError() != ERROR_SUCCESS || OpenClipboard(owner) == 0
        {
            GlobalFree(block);
            return Err("剪贴板暂不可用，请稍后重试。");
        }
        let sent =
            EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT.into(), block).is_null();
        let closed = CloseClipboard() != 0;
        if !sent {
            GlobalFree(block);
            return Err(FAILED);
        }
        if !closed {
            return Err("未能确认复制。请检查剪贴板后重试。");
        }
        Ok(())
    }
}
