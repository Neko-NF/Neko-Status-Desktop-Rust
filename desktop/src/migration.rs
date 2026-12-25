//! Explicit import preview only. No startup reads, credential recovery, path
//! supplied by the view, profile repair or writes to the Electron directories.
use crate::{
    palette::Accent,
    preferences::{Mode, Preferences},
    privacy::valid_rules,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, Metadata, OpenOptions},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

mod parse;

type Result<T> = std::result::Result<T, &'static str>;
type Bytes = Zeroizing<Vec<u8>>;
const READ: &str = "旧配置无法安全读取。请检查文件类型、大小和权限。";
const RULES: &str = "旧排除名单无效或合并后超过 64 项，未导入。";
const PROFILE: usize = 128 * 1024;
const LEGACY: usize = 4 * 1024 * 1024;

// Source labels are static. Never render an account directory or raw file data.
const SOURCES: [(&str, [&str; 2]); 5] = [
    (
        "Neko Next Electron",
        ["Electron v2 · 主文件", "Electron v2 · 备份"],
    ),
    ("neko-status-desktop", ["v1 · 主文件", "v1 · 备份"]),
    ("NekoStatus", ["v1 · NekoStatus", "v1 · NekoStatus 备份"]),
    ("Neko Status", ["v1 · Neko Status", "v1 · Neko Status 备份"]),
    ("neko_status", ["v1 · neko_status", "v1 · neko_status 备份"]),
];

#[derive(PartialEq, Default)]
pub struct Appearance {
    pub close: Option<crate::preferences::CloseAction>,
    pub theme: Option<Mode>,
    pub night: Option<crate::preferences::Night>,
    pub seed: Option<u32>,
    pub swatch: Option<u32>,
    pub reduced: Option<bool>,
}

impl Appearance {
    pub fn apply(&self, current: Preferences) -> Preferences {
        let accent = self.seed.map(Accent::Custom).unwrap_or(current.accent);
        Preferences {
            close: self.close.unwrap_or(current.close),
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
    pub appearance: Appearance,
    pub interval: Option<u32>,
    pub ignored_preference: bool,
    pub rules: Vec<String>,
    base: PathBuf,
    inspected: Vec<Option<[u8; 32]>>,
}

impl Preview {
    /// Recheck *all* earlier candidates including absences and truncated files.
    /// A newly readable primary invalidates a review of a lower-priority copy.
    pub fn current(&self) -> bool {
        inspect(&self.base).is_ok_and(|now| &now == self)
    }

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

pub fn preview() -> Result<Preview> {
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
    inspect(&base)
}

pub(crate) fn inspect(base: &Path) -> Result<Preview> {
    let mut inspected = Vec::new();
    for (index, (folder, sources)) in SOURCES.into_iter().enumerate() {
        let v2 = index == 0;
        let name = if v2 {
            "profile.v1.json"
        } else {
            "neko-config.json"
        };
        let limit = if v2 { PROFILE } else { LEGACY };
        for (source, suffix) in sources.into_iter().zip(["", ".bak"]) {
            let path = base.join(folder).join(format!("{name}{suffix}"));
            let Some(bytes) = read(&path, limit)? else {
                inspected.push(None);
                continue;
            };
            inspected.push(Some(Sha256::digest(&*bytes).into()));
            let Some(fields) = parse::settings(&bytes, v2)? else {
                continue;
            };
            return Ok(Preview {
                source,
                appearance: fields.appearance,
                interval: fields.interval,
                ignored_preference: fields.ignored_preference,
                rules: fields.rules,
                base: base.to_owned(),
                inspected,
            });
        }
    }
    if inspected.iter().any(Option::is_some) {
        Err("未识别到完整的旧配置。原文件已保留。")
    } else {
        Err("未找到旧版配置或备份。")
    }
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
    if linked(&meta) || !meta.is_file() || meta.len() > limit as u64 {
        return Err(READ);
    }
    let mut bytes = Bytes::new(vec![0; meta.len() as usize + 1]);
    let mut pos = 0;
    while pos < bytes.len() {
        let size = (&file).read(&mut bytes[pos..]).map_err(|_| READ)?;
        if size == 0 {
            break;
        }
        pos += size;
    }
    if pos + 1 != bytes.len() {
        return Err(READ);
    }
    bytes.truncate(pos);
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
