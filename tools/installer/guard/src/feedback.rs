//! Use the Windows Installer UI. Nested removal belongs to the already
//! confirmed upgrade and never shows a second prompt.
use super::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDOK, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONWARNING, MB_OKCANCEL,
};

fn interactive(session: MSIHANDLE) -> Result<bool> {
    let level = value(session, "UILevel", false)?
        .parse::<u32>()
        .map_err(|_| WRONG)?;
    Ok(level >= 4)
}

pub(super) fn cleanup_message(old: &str, new: &str) -> String {
    format!(
        "Neko Desktop 旧版清理未完成。\n请打开 Windows 的“已安装的应用”。\n若 {old} 和 {new} 都在，\n请重试卸载旧版 {old}。\n若只剩旧版，请再次运行新版安装包。"
    )
}

pub(super) fn confirm(session: MSIHANDLE) -> Result<bool> {
    let installed = !value(session, "Installed", false)?.is_empty();
    let remove = !value(session, "REMOVE", false)?.is_empty();
    if installed && remove && !value(session, "UPGRADINGPRODUCTCODE", false)?.is_empty() {
        return Ok(true);
    }
    if !interactive(session)? {
        return Ok(installed || value(session, "NEKO_CONFIRM_DEV", false)? == "1");
    }
    let tag = value(session, "NekoTag", false)?;
    ensure(version(&tag).is_some(), VERSION)?;
    let body = if remove {
        let title = match win::installed_tags()?.as_slice() {
            [old, new] if old == &tag => format!("重试卸载旧版 {old}？\n新版 {new} 会保留。"),
            _ => format!("卸载 Neko Desktop 开发版 {tag}？"),
        };
        format!(
            "{title}\n\n设置、登录、本机配对和启动上报记录会保留。\n若要清除授权或退回旧版，请先取消卸载。\n打开原程序，关闭启动上报并移除本机配对。\n如需退出登录，也请在卸载前完成。"
        )
    } else if installed {
        format!(
            "修复 Neko Desktop 开发版 {tag}？\n\n使用原安装包补回缺少的文件。\n个人设置不会改变。修复后请核对“启动后上报”。"
        )
    } else if let Some(prior) = win::prior_tag()? {
        ensure(
            version(&prior).ok_or(VERSION)? < version(&tag).ok_or(VERSION)?,
            VERSION,
        )?;
        format!(
            "将 Neko Desktop 开发版更新到 {tag}？\n\n此安装包未签名，请确认来源可信。\n更新完成后将移除 {prior}，保留个人设置。\n新版不会沿用旧版的启动上报授权。"
        )
    } else {
        format!(
            "安装 Neko Desktop 开发版 {tag}？\n\n此安装包未签名，请确认来源可信。\n只为当前 Windows 账户安装。\n不会开启分享或开机自启动。"
        )
    };
    let flags = MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2;
    Ok(win::message(session, INSTALLMESSAGE_USER | flags as i32, &body)? == IDOK)
}

pub(super) fn completed(session: MSIHANDLE) -> Result<bool> {
    let tag = value(session, "NekoTag", false)?;
    let remove = !value(session, "REMOVE", false)?.is_empty();
    let older = value(session, "NEKO_OLDER", false)?;
    let updating = !older.is_empty();
    if updating {
        win::set(session, "NekoResultChecked", "1")?;
        // An engine can report RemoveExistingProducts success when the
        // previous uninstall did not finish. Never claim a clean upgrade.
        ensure(
            win::prior_tag()? == Some(tag.clone()) && win::unregistered(&older),
            "旧版清理未完成。请在 Windows 的“已安装的应用”中核对版本。若有两版，请重试卸载旧版。",
        )?;
    }
    if !interactive(session)?
        || remove && !value(session, "UPGRADINGPRODUCTCODE", false)?.is_empty()
    {
        return Ok(true);
    }
    let body = if remove {
        format!("已卸载 Neko Desktop 开发版 {tag}。\n\n未删除设置、登录、本机配对和启动上报记录。")
    } else {
        let action = if !value(session, "Installed", false)?.is_empty() {
            "修复"
        } else if updating {
            "更新"
        } else {
            "安装"
        };
        let mut message = format!(
            "Neko Desktop 开发版 {tag} 已{action}。\n\n请从开始菜单打开 Neko Desktop。"
        );
        if updating {
            message.push_str(
                "\n如需启动后上报，请在“上报与隐私”中\n关闭旧的启动上报，再重新选择上报内容。",
            );
        }
        message
    };
    let _ = win::message(
        session,
        INSTALLMESSAGE_USER | MB_ICONINFORMATION as i32,
        &body,
    );
    Ok(true)
}
