//! The view may select a discovered file, never supply a path. Discovery
//! inspects file identities only. No file handle lives in a form or a review.
use super::{
    LEGACY, PROFILE, Preview, READ, Result, SOURCES, contents, legacy_directory, open, parse,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const MAX_SOURCES: usize = SOURCES.len() * 2;
const CHANGED: &str = "旧配置已更改或无法读取，请重新选择。";

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    id: (u64, u64),
    modified: Option<SystemTime>,
    size: u64,
}

#[derive(Clone, PartialEq)]
pub struct Source {
    pub label: &'static str,
    pub backup: bool,
    pub modified: Option<SystemTime>,
    base: PathBuf,
    stamp: Stamp,
    // Includes absent, unsafe and incomplete higher-priority files.
    earlier: Vec<Result<Option<Stamp>>>,
}

pub fn sources(live: impl Fn() -> bool) -> Result<Vec<Source>> {
    list_while(&legacy_directory()?, live)
}

#[cfg(test)]
pub(super) fn list(base: &Path) -> Result<Vec<Source>> {
    list_while(base, || true)
}

pub(super) fn list_while(base: &Path, live: impl Fn() -> bool) -> Result<Vec<Source>> {
    let mut earlier = Vec::new();
    let mut choices = Vec::new();
    for slot in 0..MAX_SOURCES {
        if !live() {
            return Err(CHANGED);
        }
        let state = locate(base, slot).map(|v| v.map(|(_, stamp)| stamp));
        if let Ok(Some(stamp)) = state {
            choices.push(Source {
                label: SOURCES[slot / 2].1[slot % 2],
                backup: slot % 2 == 1,
                modified: stamp.modified,
                base: base.to_owned(),
                stamp,
                earlier: earlier.clone(),
            });
        }
        earlier.push(state);
    }
    if !choices.is_empty() {
        Ok(choices)
    } else if earlier.iter().any(Result::is_err) {
        Err(READ)
    } else {
        Err("未找到旧版配置或备份。")
    }
}

fn limit(slot: usize) -> usize {
    if slot < 2 { PROFILE } else { LEGACY }
}

fn locate(base: &Path, slot: usize) -> Result<Option<(File, Stamp)>> {
    let folder = SOURCES[slot / 2].0;
    let name = if slot < 2 {
        "profile.v1.json"
    } else {
        "neko-config.json"
    };
    let suffix = if slot % 2 == 1 { ".bak" } else { "" };
    let path = base.join(folder).join(format!("{name}{suffix}"));
    let Some((file, meta)) = open(&path)? else {
        return Ok(None);
    };
    let stamp = Stamp {
        id: identity(&file, &path)?,
        modified: meta.modified().ok(),
        size: meta.len(),
    };
    Ok(Some((file, stamp)))
}

impl Source {
    fn open_selected(&self) -> Result<File> {
        let slot = self.earlier.len();
        let Some((file, now)) = locate(&self.base, slot)? else {
            return Err(CHANGED);
        };
        if self.stamp != now
            || self.modified != now.modified
            || self.backup != (slot % 2 == 1)
            || self.label != SOURCES[slot / 2].1[slot % 2]
        {
            return Err(CHANGED);
        }
        Ok(file)
    }

    #[cfg(test)]
    pub(super) fn preview(&self) -> Result<Preview> {
        self.preview_while(&[], || true)
    }

    pub fn preview_while(
        &self,
        fonts: &[crate::preferences::UiFont],
        valid: impl Fn() -> bool,
    ) -> Result<Preview> {
        let check = || valid().then_some(()).ok_or(CHANGED);
        let slot = self.earlier.len();
        check()?;
        let file = self.open_selected()?;
        check()?;
        let bytes = contents(file, self.stamp.size, limit(slot))?;
        check()?;
        let mut fields = parse::settings(&bytes, slot < 2)?
            .ok_or("这份旧配置不完整。请核对原文件或选择其他来源。")?;
        if let Some(font) = fields.portable.font {
            fields.portable.font = font.installed(fonts);
            if fields.portable.font.is_none() {
                fields.ignored.push(super::MISSING_FONT);
            }
        }
        let mut inspected = Vec::with_capacity(slot + 1);
        for (index, expected) in self.earlier.iter().enumerate() {
            check()?;
            // Preserve the earlier-source checks without parsing or merging
            // any unselected file. A repaired primary invalidates a review.
            let digest = match locate(&self.base, index) {
                Err(_) if expected.is_err() => None,
                Ok(None) if *expected == Ok(None) => None,
                Ok(Some((file, stamp))) if *expected == Ok(Some(stamp)) => {
                    if stamp.size > limit(index) as u64 {
                        None
                    } else {
                        check()?;
                        // The contents of an unselected file may be locked
                        // independently of its metadata. A later successful
                        // read then invalidates the preview (None to Some).
                        contents(file, stamp.size, limit(index))
                            .ok()
                            .map(|bytes| Sha256::digest(&*bytes).into())
                    }
                }
                _ => return Err(CHANGED),
            };
            inspected.push(digest);
        }
        check()?;
        inspected.push(Some(Sha256::digest(&*bytes).into()));
        Ok(Preview {
            source: self.label,
            portable: Box::new(fields.portable),
            interval: fields.interval,
            ignored: fields.ignored,
            rules: fields.rules,
            selected: Box::new(self.clone()),
            inspected,
        })
    }
}

impl Preview {
    pub fn current(&self) -> bool {
        // Recheck the file and the exact font approved at preview time.
        self.selected
            .preview_while(self.portable.font.as_slice(), || true)
            .is_ok_and(|now| &now == self)
    }

    // While committing on Windows, FILE_SHARE_READ denies replacement or
    // write access to this source across both digest checks and the rename.
    pub(crate) fn pin(&self) -> Result<impl Sized> {
        self.selected.open_selected()
    }
}

#[cfg(unix)]
fn identity(file: &File, path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|_| READ)?;
    let named = std::fs::symlink_metadata(path).map_err(|_| READ)?;
    let id = (meta.dev(), meta.ino());
    if meta.nlink() != 1 || id != (named.dev(), named.ino()) {
        return Err(READ);
    }
    Ok(id)
}

#[cfg(windows)]
fn identity(file: &File, path: &Path) -> Result<(u64, u64)> {
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            io::AsRawHandle,
        },
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        GetLongPathNameW,
    };

    // A directory could have changed between the ancestor check and open.
    // Compare the resolved handle path before reading any file content.
    let dos_name = |name: &std::ffi::OsStr| {
        let mut full = OsString::from(r"\\?\");
        full.push(name);
        full
    };
    let mut final_path = vec![0u16; 32_768];
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let handle = file.as_raw_handle();
    // SAFETY: file owns the live handle. Both buffers are writable for
    // the documented lengths; a truncated path is rejected before slicing.
    let count = unsafe {
        if GetFileInformationByHandle(handle, &mut info) == 0 || info.nNumberOfLinks != 1 {
            return Err(READ);
        }
        GetFinalPathNameByHandleW(handle, final_path.as_mut_ptr(), final_path.len() as u32, 0)
    } as usize;
    if count == 0 || count >= final_path.len() {
        return Err(READ);
    }
    let actual = OsString::from_wide(&final_path[..count]);
    if !actual.eq_ignore_ascii_case(dos_name(path.as_os_str())) {
        // GetFinalPathNameByHandleW can expand 8.3 components of a local
        // profile. Compare the long spelling without following links.
        let short: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: short is NUL terminated and final_path remains writable.
        let expanded = unsafe {
            GetLongPathNameW(
                short.as_ptr(),
                final_path.as_mut_ptr(),
                final_path.len() as u32,
            )
        } as usize;
        if expanded == 0
            || expanded >= final_path.len()
            || !actual.eq_ignore_ascii_case(dos_name(&OsString::from_wide(&final_path[..expanded])))
        {
            return Err(READ);
        }
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}
