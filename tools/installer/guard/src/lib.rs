#![cfg(windows)]

mod feedback;
#[path = "../../inventory.rs"]
mod inventory;
mod startup;
mod win;

use inventory::{APP, FILES, fingerprint, hex, key_path, shortcut, version};
use std::path::{Path, PathBuf};
use win::{Key, exists, read_hash, system_directory, value};
use windows_sys::Win32::{
    Foundation::{ERROR_INSTALL_FAILURE, ERROR_INSTALL_USEREXIT, ERROR_SUCCESS},
    System::ApplicationInstallationAndServicing::{
        INSTALLMESSAGE_ERROR, INSTALLMESSAGE_USER, MSIHANDLE,
    },
    UI::Shell::{CSIDL_LOCAL_APPDATA, CSIDL_PROGRAMS},
};

type Result<T> = std::result::Result<T, String>;
fn ensure(test: bool, reason: impl Into<String>) -> Result<()> {
    if test { Ok(()) } else { Err(reason.into()) }
}

const WRONG: &str = "无法确认安装位置和文件归属。请先检查原安装。";
const VERSION: &str = "无法确认旧版本。请在 Windows 的“已安装的应用”中核对 Neko Desktop 开发版。";

struct Layout {
    tag: String,
    target: PathBuf,
    link: PathBuf,
    key: String,
}

impl Layout {
    fn new(tag: &str) -> Result<Self> {
        ensure(version(tag).is_some(), VERSION)?;
        let target = system_directory(CSIDL_LOCAL_APPDATA)?
            .join("Programs")
            .join(APP)
            .join(tag);
        let link = system_directory(CSIDL_PROGRAMS)?.join(format!("{}.lnk", shortcut(tag)));
        Ok(Self {
            tag: tag.into(),
            target,
            link,
            key: key_path(tag),
        })
    }

    fn idle(&self) -> Result<()> {
        let exe = self.target.join(FILES[0].2);
        if exists(&exe, true)? {
            win::check_image(&exe)?;
        }
        Ok(())
    }

    fn check_login(&self) -> Result<()> {
        startup::check_login(&self.target.join(FILES[0].2))
    }

    fn empty(&self) -> Result<()> {
        ensure(
            !exists(&self.target, false)?,
            format!(
                r"安装目录 %LOCALAPPDATA%\Programs\{APP}\{} 已存在。请先备份并移走，再重试。",
                self.tag
            ),
        )?;
        ensure(
            !exists(&self.link, true)?,
            format!(
                "开始菜单中已有“{}”。请先备份并移走该快捷方式，再重试。",
                shortcut(&self.tag)
            ),
        )?;
        ensure(Key::open(&self.key)?.is_none(), WRONG)?;
        self.check_login()
    }

    // Missing members can be repaired or uninstalled. Never overwrite or
    // remove another program's files, even when they share a name.
    fn owned(&self, package: Option<&str>) -> Result<String> {
        let key = Key::open(&self.key)?.ok_or(WRONG)?;
        let expected = key.field("Inventory")?;
        let recipe = key.field("Recipe")?;
        let guard = key.field("Guard")?;
        for hash in [&expected, &recipe, &guard] {
            ensure(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                WRONG,
            )?;
        }
        let owner = inventory::product_code(&self.tag, &expected, &recipe, &guard);
        ensure(
            key.field("Owner")? == owner
                && package.is_none_or(|product| product == owner)
                && Path::new(&key.field("Location")?) == self.target,
            WRONG,
        )?;
        exists(&self.target, false)?;
        let mut hashes = Vec::new();
        for (id, _, name) in FILES {
            let path = self.target.join(name);
            let recorded = key.field(&format!("Owned{id}"))?;
            ensure(recorded.len() == 64 && recorded.is_ascii(), WRONG)?;
            let mut hash = [0u8; 32];
            for (i, byte) in hash.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&recorded[2 * i..2 * i + 2], 16).map_err(|_| WRONG)?;
            }
            let location = format!(r"%LOCALAPPDATA%\Programs\{APP}\{}\{name}", self.tag);
            Self::check_member(&path, &location, &recorded)?;
            hashes.push(hash);
        }
        ensure(fingerprint(&hashes).map_err(|_| WRONG)? == expected, WRONG)?;
        let location = format!("开始菜单快捷方式\n“{}”", shortcut(&self.tag));
        Self::check_member(&self.link, &location, &key.field("ShortcutHash")?)?;
        Ok(owner)
    }

    fn check_member(path: &Path, location: &str, expected: &str) -> Result<()> {
        let describe = |reason| format!("{location}\n{reason}\n如有修改，请先备份并移走，再重试。");
        if exists(path, true).map_err(describe)? {
            let actual = read_hash(path).map_err(describe)?;
            ensure(
                hex(&actual) == expected,
                format!(
                    "{location} 已更改。\n请先备份并移走，再重试。\n如需恢复，请用原安装包修复。"
                ),
            )?;
        }
        Ok(())
    }

    // This runs after InstallExecute, still within the transaction.
    fn verify(&self, session: MSIHANDLE) -> Result<()> {
        let mut hashes = Vec::new();
        for (_, _, name) in FILES {
            let path = self.target.join(name);
            ensure(exists(&path, true)?, WRONG)?;
            hashes.push(read_hash(&path)?);
        }
        ensure(
            fingerprint(&hashes).map_err(|_| WRONG)? == value(session, "NekoPayload", false)?,
            "新文件未通过完整性检查。请重新获取安装包。",
        )?;
        ensure(
            exists(&self.link, true)?,
            "无法创建开始菜单快捷方式。请检查权限。",
        )?;
        win::set(session, "NekoShortcut", &hex(&read_hash(&self.link)?))
    }
}

fn checked_layout(session: MSIHANDLE) -> Result<Layout> {
    let tag = value(session, "NekoTag", false)?;
    let layout = Layout::new(&tag)?;
    ensure(
        inventory::product_code(
            &tag,
            &value(session, "NekoPayload", false)?,
            &value(session, "NekoRecipe", false)?,
            &value(session, "NekoGuard", false)?,
        ) == value(session, "ProductCode", false)?,
        WRONG,
    )?;
    ensure(
        version(&tag).ok_or(VERSION)?.to_string() == value(session, "ProductVersion", false)?,
        VERSION,
    )?;
    ensure(
        Path::new(&value(session, "NekoFolder", true)?) == layout.target
            && Path::new(&value(session, "ProgramMenuFolder", true)?)
                == layout.link.parent().ok_or(WRONG)?,
        WRONG,
    )?;
    Ok(layout)
}

// The action property is public. Re-derive the only eligible product from
// our versioned per-user receipt, then check Windows' registration. An empty
// family index is insufficient proof that no older installation exists.
fn previous(session: MSIHANDLE) -> Result<()> {
    let supplied = value(session, "NEKO_OLDER", false)?;
    let related = win::related(0)?;
    let Some(tag) = win::prior_tag()? else {
        return ensure(supplied.is_empty() && related.is_none(), VERSION);
    };
    let layout = Layout::new(&tag)?;
    let expected = layout.owned(None)?;
    ensure(
        (supplied.is_empty() || supplied == expected)
            && related.is_none_or(|id| id == expected)
            && win::related(1)?.is_none(),
        VERSION,
    )?;
    let previous = version(&tag).ok_or(VERSION)?;
    ensure(
        previous.to_string() == win::installed_version(&expected)?,
        VERSION,
    )?;
    ensure(
        previous < version(&value(session, "NekoTag", false)?).ok_or(VERSION)?,
        VERSION,
    )?;
    layout.idle()?;
    layout.check_login()?;
    win::set(session, "NEKO_OLDER", &expected)
}
fn inspect(session: MSIHANDLE) -> Result<()> {
    let property = |name| value(session, name, false);
    ensure(property("ALLUSERS")?.is_empty(), "请仅为当前用户安装。")?;
    ensure(
        property("MSIRESTARTMANAGERCONTROL")? == "DisableShutdown",
        "请先从托盘退出 Neko Desktop。",
    )?;
    win::idle()?;
    let layout = checked_layout(session)?;
    let remove = property("REMOVE")?;
    let installed = !property("Installed")?.is_empty();
    if installed {
        ensure(
            remove.is_empty() || remove.eq_ignore_ascii_case("ALL"),
            "请完整卸载应用。",
        )?;
        ensure(property("NEKO_OLDER")?.is_empty(), VERSION)?;
        if remove.is_empty() {
            win::prior_tag()?;
        }
        layout.owned(Some(&property("ProductCode")?))?;
        layout.idle()?;
        if !remove.is_empty() {
            layout.check_login()?;
        }
    } else {
        ensure(
            remove.is_empty() && property("NEKO_OTHER")?.is_empty(),
            VERSION,
        )?;
        previous(session)?;
        layout.empty()?;
    }
    Ok(())
}

fn finish(session: MSIHANDLE, result: Result<bool>) -> u32 {
    match result {
        Ok(true) => ERROR_SUCCESS,
        Ok(false) => ERROR_INSTALL_USEREXIT,
        Err(reason) => {
            let _ = win::message(session, INSTALLMESSAGE_ERROR, &reason);
            ERROR_INSTALL_FAILURE
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn InspectNeko(session: MSIHANDLE) -> u32 {
    finish(
        session,
        feedback::confirm(session).and_then(|ok| {
            if ok {
                inspect(session)?;
            }
            Ok(ok)
        }),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn VerifyInstalled(session: MSIHANDLE) -> u32 {
    finish(
        session,
        checked_layout(session).and_then(|layout| {
            if value(session, "REMOVE", false)?.is_empty() {
                layout.verify(session)?;
            }
            Ok(true)
        }),
    )
}

// Check the result of the execution script before InstallFinalize so
// failure here still has an intact prior installation and can roll back.
#[unsafe(no_mangle)]
pub extern "system" fn VerifyChanges(session: MSIHANDLE) -> u32 {
    finish(
        session,
        checked_layout(session).and_then(|layout| {
            let keep = value(session, "REMOVE", false)?.is_empty();
            if keep {
                layout.owned(Some(&value(session, "ProductCode", false)?))?;
                if value(session, "Installed", false)?.is_empty() {
                    // A stale short Run path can only be recognized once
                    // Windows has assigned the new image its actual alias.
                    layout.check_login()?;
                }
            } else if let Some(key) = Key::open(&layout.key)? {
                ensure(key.string("Owner")?.is_none(), WRONG)?;
            }
            win::idle()?;
            let pending = "未能完成文件更改。请退出程序后重试。";
            for (_, _, file) in FILES {
                ensure(exists(&layout.target.join(file), true)? == keep, pending)?;
            }
            ensure(exists(&layout.link, true)? == keep, pending)?;
            Ok(true)
        }),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn CheckResult(session: MSIHANDLE) -> u32 {
    finish(session, feedback::completed(session))
}

// When RemoveExistingProducts itself aborts, MSI skips CheckResult. On the
// failure path offer the same recovery if both registrations survived.
#[unsafe(no_mangle)]
pub extern "system" fn ReportCleanup(session: MSIHANDLE) -> u32 {
    if value(session, "NekoResultChecked", false).is_ok_and(|v| v.is_empty())
        && value(session, "NEKO_OLDER", false).is_ok_and(|v| !v.is_empty())
        && let Ok(tags) = win::installed_tags()
        && let [old, new] = tags.as_slice()
        && value(session, "NekoTag", false).as_ref() == Ok(new)
    {
        let _ = win::message(
            session,
            INSTALLMESSAGE_ERROR,
            &feedback::cleanup_message(old, new),
        );
    }
    ERROR_SUCCESS
}
