//! Explicit import preview only. No startup reads, credential recovery, path
//! supplied by the view, profile repair or writes to the Electron directories.
use crate::{
    palette::Accent,
    preferences::{Mode, Preferences},
    privacy::valid_rules,
};
use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

mod parse;
mod selection;
mod sources;
pub(crate) use selection::{Group, Selection};
pub use sources::{MAX_SOURCES, Source, sources};

type Result<T> = std::result::Result<T, &'static str>;
type Bytes = Zeroizing<Vec<u8>>;
const READ: &str = "旧配置无法安全读取。请检查文件类型、大小和权限。";
const RULES: &str = "旧排除名单无效或合并后超过 64 项，未导入。";
pub const MISSING_FONT: &str = "界面字体（本机不可用）";
const PROFILE: usize = 128 * 1024;
const LEGACY: usize = 4 * 1024 * 1024;

// Source labels are static. Never render an account directory or raw file data.
const SOURCES: [(&str, [&str; 2]); 5] = [
    (
        "Neko Next Electron",
        ["Electron v2 · 主文件", "Electron v2 · 备份"],
    ),
    ("neko-status-desktop", ["v1 · 主文件", "v1 · 备份"]),
    (
        "NekoStatus",
        ["v1 · NekoStatus 主文件", "v1 · NekoStatus 备份"],
    ),
    (
        "Neko Status",
        ["v1 · Neko Status 主文件", "v1 · Neko Status 备份"],
    ),
    (
        "neko_status",
        ["v1 · neko_status 主文件", "v1 · neko_status 备份"],
    ),
];

#[derive(PartialEq, Default)]
pub struct Portable {
    pub font: Option<crate::preferences::UiFont>,
    pub scale: Option<crate::preferences::UiScale>,
    pub reopen: Option<crate::preferences::Reopen>,
    pub notifications: Option<bool>,
    pub quiet: Option<bool>,
    pub screenshot: Option<crate::preferences::ScreenshotTiming>,
    pub close: Option<crate::preferences::CloseAction>,
    pub theme: Option<Mode>,
    pub night: Option<crate::preferences::Night>,
    pub seed: Option<u32>,
    pub swatch: Option<u32>,
    pub reduced: Option<bool>,
}

impl Portable {
    pub fn apply(&self, current: Preferences) -> Preferences {
        let accent = self.seed.map(Accent::Custom).unwrap_or(current.accent);
        Preferences {
            font: self.font.unwrap_or(current.font),
            scale: self.scale.unwrap_or(current.scale),
            layout: current.layout,
            reopen: self.reopen.unwrap_or(current.reopen),
            notifications: crate::preferences::Notifications {
                enabled: self.notifications.unwrap_or(current.notifications.enabled),
                quiet: self.quiet.unwrap_or(current.notifications.quiet),
            },
            close: self.close.unwrap_or(current.close),
            screenshot: self.screenshot.unwrap_or(current.screenshot),
            mode: self.theme.unwrap_or(current.mode),
            night: self.night.unwrap_or(current.night),
            accent,
            swatch: self
                .swatch
                .or(current.swatch)
                .filter(|v| accent != Accent::Custom(*v)),
            still: self.reduced.unwrap_or(current.still),
            contrast: current.contrast,
        }
    }
}

#[derive(PartialEq)]
pub struct Preview {
    pub source: &'static str,
    pub portable: Box<Portable>,
    pub interval: Option<u32>,
    pub ignored: Vec<&'static str>,
    pub rules: Vec<String>,
    selected: Box<Source>,
    inspected: Vec<Option<[u8; 32]>>,
}

impl Preview {
    /// The unchanged prefix belongs to Rust. The suffix is the list of additions
    /// to display before committing. Never drop a rule to make an import fit.
    pub fn merged_rules(&self, existing: &[String]) -> Result<Vec<String>> {
        if !valid_rules(existing) {
            return Err(RULES);
        }
        merge(existing, &self.rules)
    }
}

pub(crate) fn merge(existing: &[String], incoming: &[String]) -> Result<Vec<String>> {
    let mut names: HashSet<_> = existing.iter().map(|s| s.to_lowercase()).collect();
    let mut result = existing.to_vec();
    for name in incoming {
        if !valid_rules(std::slice::from_ref(name)) {
            return Err(RULES);
        }
        if names.insert(name.to_lowercase()) {
            if result.len() >= 64 {
                return Err(RULES);
            }
            result.push(name.clone());
        }
    }
    Ok(result)
}

fn legacy_directory() -> Result<PathBuf> {
    if !cfg!(windows)
        || crate::flag("--demo")
        || crate::flag("--pair-lab")
        || std::env::var_os("NEKO_NEXT_HOME").is_some()
    {
        return Err("仅在 Windows 普通模式下可读取旧配置。");
    }
    let base = PathBuf::from(std::env::var_os("APPDATA").ok_or(READ)?);
    if !base.is_absolute()
        || base
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(READ);
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(base.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            return Err(READ);
        }
    }
    Ok(base)
}

// Profile tests with a single known fixture do not choose by precedence.
#[cfg(test)]
pub(crate) fn inspect(base: &Path) -> Result<Preview> {
    inspect_with_fonts(base, &[])
}

#[cfg(test)]
pub(crate) fn inspect_with_fonts(
    base: &Path,
    fonts: &[crate::preferences::UiFont],
) -> Result<Preview> {
    let choices = sources::list(base)?;
    let [source] = choices.as_slice() else {
        return Err("请选择一份旧配置。");
    };
    source.preview_while(fonts, || true)
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(crate) fn read(path: &Path, limit: usize) -> Result<Option<Bytes>> {
    open(path)?
        .map(|(file, meta)| contents(file, meta.len(), limit))
        .transpose()
}

fn open(path: &Path) -> Result<Option<(File, Metadata)>> {
    // Check ancestors before descending into a redirected profile directory.
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        #[cfg(windows)]
        if part.parent().is_none() && !part.has_root() {
            continue; // bare drive prefix isn't a directory
        }
        let meta = match fs::symlink_metadata(part) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(READ),
        };
        let expected = if part == path {
            meta.is_file()
        } else {
            meta.is_dir()
        };
        if linked(&meta) || !expected {
            return Err(READ);
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    let file = options.open(path).map_err(|_| READ)?;
    let meta = file.metadata().map_err(|_| READ)?;
    if linked(&meta) || !meta.is_file() {
        return Err(READ);
    }
    Ok(Some((file, meta)))
}

fn contents(mut file: File, len: u64, limit: usize) -> Result<Bytes> {
    if len > limit as u64 {
        return Err(READ);
    }
    let mut bytes = Bytes::new(vec![0; len as usize + 1]);
    let mut pos = 0;
    while pos < bytes.len() {
        let size = file.read(&mut bytes[pos..]).map_err(|_| READ)?;
        if size == 0 {
            break;
        }
        pos += size;
    }
    if pos + 1 != bytes.len() {
        return Err(READ);
    }
    bytes.truncate(pos);
    Ok(bytes)
}

#[cfg(test)]
mod tests;
