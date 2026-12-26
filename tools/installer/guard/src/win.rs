//! Keep the MSI handle borrowed. All checks run as the current user.
//! The guard never opens keys for writing, starts a process or reads credentials.
use super::inventory::{LIMIT, UPGRADE};
use super::{Result, ensure};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{ApplicationInstallationAndServicing::*, Registry::*, Threading::*},
        UI::Shell::*,
    },
    core::w,
};

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
pub(super) fn decode(chars: &[u16]) -> Result<String> {
    ensure(!chars.contains(&0), "安装信息格式错误。请重新获取安装包。")?;
    String::from_utf16(chars).map_err(|_| "无法识别安装信息。请重新获取安装包。".into())
}
pub(super) fn value(session: MSIHANDLE, name: &str, folder: bool) -> Result<String> {
    let mut buf = [0u16; 4096];
    let mut n = buf.len() as u32;
    let field = wide(name);
    // SAFETY: MSI writes at most the requested UTF-16 buffer length.
    let status = unsafe {
        if folder {
            MsiGetTargetPathW(session, field.as_ptr(), buf.as_mut_ptr(), &mut n)
        } else {
            MsiGetPropertyW(session, field.as_ptr(), buf.as_mut_ptr(), &mut n)
        }
    };
    ensure(
        status == ERROR_SUCCESS && n < buf.len() as u32,
        "无法读取安装信息。请重新获取安装包。",
    )?;
    decode(&buf[..n as usize])
}
pub(super) fn system_directory(kind: u32) -> Result<PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: SHGetFolderPathW requires a MAX_PATH buffer.
    ensure(
        unsafe { SHGetFolderPathW(null_mut(), kind as i32, null_mut(), 0, buf.as_mut_ptr()) } == 0,
        "无法打开当前账户的应用目录。",
    )?;
    let path = PathBuf::from(decode(
        &buf[..buf
            .iter()
            .position(|ch| *ch == 0)
            .ok_or("当前账户的应用目录过长。")?],
    )?);
    ensure(path.is_absolute(), "无法确认当前账户的应用目录。")?;
    Ok(path)
}
pub(super) fn exists(path: &Path, file: bool) -> Result<bool> {
    let ancestors: Vec<_> = path.ancestors().collect();
    for part in ancestors.iter().rev() {
        let meta = match fs::symlink_metadata(part) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err("无法读取安装目录。请检查文件权限。".into()),
            Ok(meta) => meta,
        };
        ensure(
            meta.file_attributes() & 0x400 == 0,
            "安装目录包含链接。请先核对文件位置。",
        )?;
        if file && *part == path {
            ensure(
                meta.is_file() && meta.len() > 0 && meta.len() <= LIMIT,
                "原文件异常。请先检查并备份。",
            )?;
        } else {
            ensure(meta.is_dir(), "无法使用安装目录。请检查目录类型。")?;
        }
    }
    Ok(true)
}
pub(super) struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
impl Key {
    pub(super) fn open(path: &str) -> Result<Option<Self>> {
        // Walk each component explicitly, never following registry links.
        let mut owner: Option<Self> = None;
        for name in path.split('\\') {
            let root = owner.as_ref().map_or(HKEY_CURRENT_USER, |key| key.0);
            let mut handle = null_mut();
            // SAFETY: root is held until the child key is opened.
            let status = unsafe {
                RegOpenKeyExW(
                    root,
                    wide(name).as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    KEY_QUERY_VALUE | KEY_WOW64_64KEY | KEY_ENUMERATE_SUB_KEYS,
                    &mut handle,
                )
            };
            if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                return Ok(None);
            }
            ensure(
                status == ERROR_SUCCESS,
                "无法读取当前账户的安装信息。请检查权限。",
            )?;
            let key = Key(handle);
            ensure(
                key.string("SymbolicLinkValue")?.is_none(),
                "安装信息指向其他位置，请先核对。",
            )?;
            owner = Some(key);
        }
        Ok(owner)
    }
    pub(super) fn string(&self, name: &str) -> Result<Option<String>> {
        let mut buf = [0u16; 4096];
        let mut n = size_of_val(&buf) as u32;
        let mut kind = 0;
        // SAFETY: size is in bytes. Read the buffer only on complete success.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut n,
            )
        };
        if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        let length = n as usize / 2;
        ensure(
            status == ERROR_SUCCESS
                && kind == REG_SZ
                && n % 2 == 0
                && length > 0
                && length <= buf.len()
                && buf[length - 1] == 0,
            "当前账户的安装信息格式异常。请先核对。",
        )?;
        Ok(Some(decode(&buf[..length - 1])?))
    }
    pub(super) fn field(&self, name: &str) -> Result<String> {
        self.string(name)?
            .ok_or_else(|| "无法确认文件归属。请先核对原安装。".into())
    }
}
struct Msi(MSIHANDLE);
impl Drop for Msi {
    fn drop(&mut self) {
        unsafe {
            MsiCloseHandle(self.0);
        }
    }
}
impl Msi {
    fn record(size: u32) -> Result<Self> {
        // SAFETY: handles acquired here are released exactly once by Drop.
        let record = Self(unsafe { MsiCreateRecord(size) });
        ensure(record.0 != 0, "无法打开安装提示。")?;
        Ok(record)
    }
    fn text(&self, index: u32, text: &str) -> Result<()> {
        ensure(
            unsafe { MsiRecordSetStringW(self.0, index, wide(text).as_ptr()) } == ERROR_SUCCESS,
            "无法显示安装提示。",
        )
    }
}

pub(super) fn idle() -> Result<()> {
    // SAFETY: only test for the existing desktop mutex. Never create or signal it.
    let mutex = unsafe { OpenMutexW(0x0010_0000, 0, w!("Local\\NekoDesktop.Resident.v1")) };
    if !mutex.is_null() {
        unsafe { CloseHandle(mutex) };
        return Err("请从托盘退出 Neko Desktop 后再试。关闭窗口后它仍在运行。".into());
    }
    ensure(
        unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND,
        "无法确认 Neko Desktop 已退出。请检查其他登录会话。",
    )
}

pub(super) fn related(index: u32) -> Result<Option<String>> {
    let mut id = [0u16; 39];
    // SAFETY: the result is a fixed 38-character product GUID plus terminator.
    match unsafe { MsiEnumRelatedProductsW(wide(UPGRADE).as_ptr(), 0, index, id.as_mut_ptr()) } {
        ERROR_NO_MORE_ITEMS => Ok(None),
        ERROR_SUCCESS if id[38] == 0 => decode(&id[..38]).map(Some),
        _ => Err("无法确认已安装的版本。请先检查 Windows 的“已安装的应用”。".into()),
    }
}

pub(super) fn installed_version(code: &str) -> Result<String> {
    let mut buf = [0u16; 32];
    let mut n = buf.len() as u32;
    // SAFETY: code came from MsiEnumRelatedProductsW. Both strings are terminated.
    let status = unsafe {
        MsiGetProductInfoW(
            wide(code).as_ptr(),
            w!("VersionString"),
            buf.as_mut_ptr(),
            &mut n,
        )
    };
    ensure(
        status == ERROR_SUCCESS && n < buf.len() as u32,
        "无法核对原版本，请先修复原安装。",
    )?;
    decode(&buf[..n as usize])
}

pub(super) fn set(session: MSIHANDLE, name: &'static str, data: &str) -> Result<()> {
    // SAFETY: only fixed MSI property names, both strings are terminated.
    ensure(
        unsafe { MsiSetPropertyW(session, wide(name).as_ptr(), wide(data).as_ptr()) }
            == ERROR_SUCCESS,
        "无法更新安装信息。请重试。",
    )
}

pub(super) fn message(session: MSIHANDLE, kind: i32, body: &str) -> Result<i32> {
    let record = Msi::record(0)?;
    record.text(0, body)?;
    // SAFETY: record and the borrowed installer handle outlive this call.
    Ok(unsafe { MsiProcessMessage(session, kind, record.0) })
}

pub(super) fn member(path: &Path, mode: u32) -> Result<(File, (u32, u32, u32))> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        GetFileInformationByHandle,
    };
    let f = File::options()
        .access_mode(mode)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "文件正在使用。请退出程序后重试。")?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: f remains open while retrieving the metadata and hashing its contents.
    ensure(
        unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } != 0
            && info.nNumberOfLinks == 1
            && info.dwFileAttributes & 0x410 == 0,
        "文件指向其他位置，无法确认归属。",
    )?;
    Ok((
        f,
        (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ),
    ))
}

pub(super) fn read_hash(path: &Path) -> Result<[u8; 32]> {
    let (f, _) = member(path, GENERIC_READ)?;
    super::inventory::digest(f).map_err(|_| "无法读取已安装的文件。请检查权限。".into())
}
pub(super) fn installed_tags() -> Result<Vec<String>> {
    let mut found = Vec::new();
    let Some(key) = Key::open(super::inventory::ROOT_KEY)? else {
        return Ok(found);
    };
    for index in 0..=2 {
        let mut buf = [0u16; 64];
        let mut size = buf.len() as u32;
        // SAFETY: Enumerate only this user's dedicated installer key.
        // Two versions can coexist when cleanup after commit was interrupted.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                buf.as_mut_ptr(),
                &mut size,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            found.sort_by_key(|tag: &String| super::inventory::version(tag));
            return Ok(found);
        }
        ensure(
            status == ERROR_SUCCESS && index < 2 && size < buf.len() as u32,
            super::VERSION,
        )?;
        let tag = decode(&buf[..size as usize])?;
        ensure(super::inventory::version(&tag).is_some(), super::VERSION)?;
        found.push(tag);
    }
    Err(super::VERSION.into())
}

pub(super) fn prior_tag() -> Result<Option<String>> {
    let mut tags = installed_tags()?;
    if let [old, new] = tags.as_slice() {
        return Err(super::feedback::cleanup_message(old, new));
    }
    Ok(tags.pop())
}

pub(super) fn unregistered(product: &str) -> bool {
    // SAFETY: product is the old code checked against the original receipt.
    unsafe { MsiQueryProductStateW(wide(product).as_ptr()) == INSTALLSTATE_UNKNOWN }
}
// Local mutexes do not span logon sessions. Ask Restart Manager only for
// a count of applications using this precise executable, never their names.
// No calls to RmShutdown, RmRestart or process-control APIs.
pub(super) fn check_image(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
    };
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0;
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut needed, mut count, mut reasons) = (0u32, 0u32, 0u32);
    let busy = "程序正在使用，或暂时无法确认。请从托盘退出并检查其他登录会话。";
    // SAFETY: key includes the terminator slot. Register a single, terminated
    // path and request no process records. Always release this session.
    unsafe {
        ensure(
            RmStartSession(&mut session, 0, key.as_mut_ptr()) == ERROR_SUCCESS,
            busy,
        )?;
        let idle = RmRegisterResources(session, 1, &file.as_ptr(), 0, null(), 0, null())
            == ERROR_SUCCESS
            && RmGetList(session, &mut needed, &mut count, null_mut(), &mut reasons)
                == ERROR_SUCCESS
            && needed == 0
            && count == 0
            && reasons == 0;
        RmEndSession(session);
        ensure(idle, busy)
    }
}
