//! Compare only the client's own command. Never expand, resolve, or open a
//! pathname supplied by the Run value. Derive aliases from our local file.
use super::{
    Result, ensure,
    win::{Key, decode, exists, member, wide},
};
use std::path::{Component, Path, Prefix};
use windows_sys::Win32::{
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::{FILE_READ_ATTRIBUTES, GetDriveTypeW, GetShortPathNameW},
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
};

const UNKNOWN: &str =
    "无法核对开机自启动。请检查当前账户的启动项和读取权限，再重试。\n原启动项未改动。";
const REGISTERED: &str = "请在原程序的“设置 → 后台与启动”中关闭“开机自启动”。\n若 Windows 已禁用，请点“取消登记”。\n从托盘退出后重试。若程序缺失，请先用原安装包修复。";

fn command_path(command: &str) -> Option<&str> {
    let quoted = command.strip_prefix('"')?;
    let path = quoted
        .strip_suffix("\" --background")
        .or_else(|| quoted.strip_suffix("\" --foreground"))?;
    (!path.is_empty() && !path.contains(['"', '/']) && !path.chars().any(char::is_control))
        .then_some(path)
}

fn equal(a: &str, b: &str) -> Result<bool> {
    // SAFETY: both arguments are terminated strings without interior NULs.
    let result = unsafe { CompareStringOrdinal(wide(a).as_ptr(), -1, wide(b).as_ptr(), -1, 1) };
    ensure(result != 0, UNKNOWN)?;
    Ok(result == CSTR_EQUAL)
}

fn short_name(long: &str) -> Result<String> {
    let mut buf = [0u16; 4096];
    // SAFETY: use only our checked local path. The result length excludes the terminator.
    let n = unsafe { GetShortPathNameW(wide(long).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    ensure(n > 0 && n < buf.len() as u32, UNKNOWN)?;
    decode(&buf[..n as usize])
}

fn same_spelling(long: &str, short: &str, candidate: &str) -> Result<bool> {
    ensure(
        long.split('\\').count() == short.split('\\').count(),
        UNKNOWN,
    )?;
    if long.split('\\').count() != candidate.split('\\').count() {
        return Ok(false);
    }
    for ((name, alias), actual) in long
        .split('\\')
        .zip(short.split('\\'))
        .zip(candidate.split('\\'))
    {
        if !equal(name, actual)? && !equal(alias, actual)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_image(exe: &Path, candidate: &str) -> Result<bool> {
    let long = exe.to_str().ok_or(UNKNOWN)?;
    if equal(candidate, long)? {
        // Still block a stale direct reference when the file needs repair.
        return Ok(true);
    }
    if long.split('\\').count() != candidate.split('\\').count()
        || !equal(
            long.split('\\').next().ok_or(UNKNOWN)?,
            candidate.split('\\').next().unwrap_or_default(),
        )?
    {
        return Ok(false);
    }
    let Some(Component::Prefix(component)) = exe.components().next() else {
        return Err(UNKNOWN.into());
    };
    let Prefix::Disk(drive) = component.kind() else {
        return Err(UNKNOWN.into());
    };
    let root = wide(&format!("{}:\\", drive as char));
    // SAFETY: root comes from the approved executable, never the login item.
    ensure(
        matches!(
            unsafe { GetDriveTypeW(root.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE
        ),
        UNKNOWN,
    )?;
    if !exists(exe, true)? {
        // A missing EXE loses its short name. Do not leave an unresolved
        // startup command in this version's own directory on uninstall.
        let parent = exe.parent().ok_or(UNKNOWN)?;
        if exists(parent, false)? {
            let base = parent.to_str().ok_or(UNKNOWN)?;
            let (folder, file) = candidate.rsplit_once('\\').ok_or(UNKNOWN)?;
            if same_spelling(base, &short_name(base)?, folder)?
                && (equal(file, super::FILES[0].2)? || file.contains('~'))
            {
                return Err(
                    "程序文件缺失，无法核对开机自启动。请先用原安装包修复，再关闭开机自启动。"
                        .into(),
                );
            }
        }
        return Ok(false);
    }
    let short = short_name(long)?;
    if !same_spelling(long, &short, candidate)? {
        return Ok(false);
    }
    let alias = Path::new(&short);
    ensure(exists(alias, true)?, UNKNOWN)?;
    let (_image, expected_id) = member(exe, FILE_READ_ATTRIBUTES)?;
    let (_alias, actual_id) = member(alias, FILE_READ_ATTRIBUTES)?;
    ensure(expected_id == actual_id, UNKNOWN)?;
    Ok(true)
}

fn login_command() -> Result<Option<String>> {
    Key::open(r"Software\Microsoft\Windows\CurrentVersion\Run")?
        .map(|key| key.string("NekoStatusDesktopRust"))
        .unwrap_or(Ok(None))
}

pub(super) fn check_login(exe: &Path) -> Result<()> {
    if let Some(command) = login_command().map_err(|_| UNKNOWN)?
        && let Some(path) = command_path(&command)
    {
        ensure(!matches_image(exe, path)?, REGISTERED)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_exact_client_arguments() {
        let path = r"C:\Neko Desktop Dev\neko-desktop.exe";
        assert_eq!(
            command_path(&format!("\"{path}\" --background")),
            Some(path)
        );
        for other in [
            format!("{path} --background"),
            format!("\"{path}\" --BACKGROUND"),
            format!("\"{path}\"  --background"),
            format!("\"{path}\" --background --other"),
            format!("\"{path}\" \"extra\" --background"),
            format!("\"{path}\n\" --background"),
        ] {
            assert!(command_path(&other).is_none());
        }
        assert!(equal("C:\\ÅBC", "c:\\åbc").unwrap());
    }

    #[test]
    fn a_login_item_must_use_the_same_version_directory() {
        let long = r"C:\Neko Desktop Dev\v0.3.0-dev.1\neko-desktop.exe";
        let short = r"C:\NEKODE~1\V030DE~1.1\NEKO-D~1.EXE";
        assert!(same_spelling(long, short, r"c:\NEKODE~1\v0.3.0-dev.1\NEKO-D~1.EXE").unwrap());
        assert!(!same_spelling(long, short, r"C:\NEKODE~1\v0.3.0-dev.2\NEKO-D~1.EXE").unwrap());
        assert!(!same_spelling(long, short, r"C:\NEKODE~1\V030DE~1.1").unwrap());
    }
}
