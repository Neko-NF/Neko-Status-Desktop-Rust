//! GPUI's generic Windows prompt follows shortcuts and has no extension
//! filter. Keep this limited shell request on its own STA and message loop.
use super::{Picked, Request, UNAVAILABLE};
use crate::privacy::program;
use std::{
    cell::RefCell,
    sync::{Arc, atomic::Ordering},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::{Com::*, Threading::GetCurrentThreadId},
        UI::{
            Shell::{Common::COMDLG_FILTERSPEC, *},
            WindowsAndMessaging::*,
        },
    },
    core::{HRESULT, Result, w},
};
use zeroize::{Zeroize, Zeroizing};

const CANCEL: HRESULT = HRESULT::from_win32(ERROR_CANCELLED.0);
const INVALID: &str = "请选择本机上的 .exe 程序，或手动填写程序文件名。";

fn local(letter: u8) -> bool {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    };
    let root = [letter.into(), b':'.into(), b'\\'.into(), 0u16];
    // SAFETY: only a NUL-terminated drive root, never a selected path or UNC.
    matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    )
}

pub(super) fn focused(request: &Request) -> bool {
    let owner = HWND(request.owner.handle() as _);
    let mut pid = 0;
    // SAFETY: handle queries only. An unrelated window, even within this
    // process, must not prolong the draft while the shell owns the focus.
    unsafe {
        if !IsWindowVisible(owner).as_bool()
            || IsIconic(owner).as_bool()
            || GetWindowThreadProcessId(owner, Some(&mut pid)) == 0
            || pid != std::process::id()
        {
            return false;
        }
        let active = GetForegroundWindow();
        if active != owner {
            if active.is_invalid() {
                return request.transferring();
            }
            let worker = request.worker.load(Ordering::Acquire);
            if worker == 0
                || GetWindowThreadProcessId(active, Some(&mut pid)) != worker
                || pid != std::process::id()
            {
                return false;
            }
            if !IsWindowVisible(active).as_bool() {
                return request.transferring();
            }
            if GetAncestor(active, GA_ROOTOWNER) != owner {
                return false;
            }
        }
    }
    request.handoff.store(0, Ordering::Release);
    true
}

thread_local! {
    static MODAL: RefCell<Option<(Arc<Request>, IFileOpenDialog)>> = const { RefCell::new(None) };
}

// Runs only in the STA. Release the borrow before Close can dispatch messages.
unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    let close = MODAL.with(|slot| {
        let slot = slot.borrow();
        let (op, dialog) = slot.as_ref()?;
        if op.focused() {
            return None;
        }
        op.stop.store(true, Ordering::Release);
        Some(dialog.clone())
    });
    if let Some(dialog) = close {
        // SAFETY: this apartment owns the live dialog and its timer.
        let _ = unsafe { dialog.Close(CANCEL) };
    }
}

pub(super) fn select(request: &Arc<Request>) -> Picked {
    if !request.current() || !request.owner.valid() {
        return Ok(None);
    }
    // SAFETY: a dedicated worker owns COM until all shell objects are gone.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|_| UNAVAILABLE)?;
        request
            .worker
            .store(GetCurrentThreadId(), Ordering::Release);
        let result = show(request);
        CoUninitialize();
        match result {
            Ok(name) => name,
            Err(error) if error.code() == CANCEL => Ok(None),
            Err(_) => Err(UNAVAILABLE),
        }
    }
}

fn show(request: &Arc<Request>) -> Result<Picked> {
    // SAFETY: the apartment, timer and owner remain bound to this request.
    // All strings supplied to the shell are static and NUL-terminated.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FILEMUSTEXIST
                | FOS_PATHMUSTEXIST
                | FOS_FORCEFILESYSTEM
                | FOS_NODEREFERENCELINKS
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT
                | FOS_NOTESTFILECREATE,
        )?;
        dialog.SetTitle(w!("选择要加入隐私规则的 EXE"))?;
        dialog.SetOkButtonLabel(w!("添加到名单"))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("程序 (*.exe)"),
            pszSpec: w!("*.exe"),
        }])?;
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_ProgramFiles, KF_FLAG_DONT_VERIFY, None)?;
        dialog.SetFolder(&folder)?;
        if !request.current() || !request.owner.valid() {
            return Ok(Ok(None));
        }
        let timer = SetTimer(None, 0, 100, Some(tick));
        if timer == 0 {
            return Ok(Err(UNAVAILABLE));
        }
        MODAL.with(|slot| slot.replace(Some((request.clone(), dialog.clone()))));
        let result = dialog.Show(Some(HWND(request.owner.handle() as _)));
        MODAL.with(|slot| slot.take());
        let _ = KillTimer(None, timer);
        result?;
        if !request.focused() {
            return Ok(Ok(None));
        }
        let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        // SIGDN_FILESYSPATH returns a caller-owned, CoTaskMem-allocated PWSTR.
        // Wipe both representations before returning just the validated name.
        if raw.is_null() {
            return Ok(Err(INVALID));
        }
        let units = std::slice::from_raw_parts_mut(raw.0, raw.len());
        let path = (units.len() <= 32_767)
            .then(|| {
                let mut path = Zeroizing::new(String::with_capacity(units.len() * 3));
                for scalar in char::decode_utf16(units.iter().copied()) {
                    path.push(scalar.ok()?);
                }
                Some(path)
            })
            .flatten();
        units.zeroize();
        CoTaskMemFree(Some(raw.0.cast()));
        let name = path.and_then(|path| {
            program::selected(&path, local).map(|name| Zeroizing::new(name.to_owned()))
        });
        Ok(name.map(Some).ok_or(INVALID))
    }
}
