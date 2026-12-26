use std::{
    fs::{self, Metadata, OpenOptions},
    io::Read,
    path::{Component, Path},
};
use zeroize::Zeroizing;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error {
    File,
    TooLarge,
}

#[cfg(windows)]
fn drive(path: &Path) -> Option<u8> {
    use std::path::Prefix;
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if !letter.is_ascii_alphabetic() || parts.next() != Some(Component::RootDir) {
        return None;
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        if name.as_encoded_bytes().contains(&b':') {
            return None;
        }
    }
    Some(letter)
}

#[cfg(windows)]
fn local(path: &Path) -> bool {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    };
    let Some(letter) = drive(path) else {
        return false;
    };
    let root = [letter.into(), b':'.into(), b'\\'.into(), 0u16];
    // SAFETY: only the selected local drive letter, with a trailing slash and NUL.
    matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_CDROM | DRIVE_FIXED | DRIVE_RAMDISK | DRIVE_REMOVABLE
    )
}

fn redirected(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        meta.file_attributes()
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_DEVICE
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN)
            != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

// The initial check never opens a dropped file.
pub(crate) fn selectable(path: &Path) -> bool {
    #[cfg(windows)]
    if drive(path).is_none() {
        return false;
    }
    let raw = path.as_os_str().as_encoded_bytes();
    raw.len() <= 128 * 1024
        && !raw.contains(&0)
        && path.is_absolute()
        && path.file_name().is_some()
        && !path.components().any(|part| part == Component::ParentDir)
}

pub(crate) fn read(path: &Path, limit: usize) -> Result<Zeroizing<Vec<u8>>, Error> {
    if !selectable(path) {
        return Err(Error::File);
    }
    #[cfg(windows)]
    if !local(path) {
        return Err(Error::File);
    }
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        #[cfg(windows)]
        if !part.has_root() {
            continue;
        }
        let meta = fs::symlink_metadata(part).map_err(|_| Error::File)?;
        let expected = if part == path {
            meta.is_file()
        } else {
            meta.is_dir()
        };
        if redirected(&meta) || !expected {
            return Err(Error::File);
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
    let mut file = options.open(path).map_err(|_| Error::File)?;
    let meta = file.metadata().map_err(|_| Error::File)?;
    if redirected(&meta) || !meta.is_file() {
        return Err(Error::File);
    }
    if meta.len() > limit as u64 {
        return Err(Error::TooLarge);
    }
    let mut bytes = Zeroizing::new(vec![0u8; meta.len() as usize]);
    file.read_exact(&mut bytes).map_err(|_| Error::File)?;
    if file.read(&mut [0]).map_err(|_| Error::File)? != 0 {
        return Err(Error::File);
    }
    Ok(bytes)
}

#[cfg(all(test, windows))]
#[test]
fn excludes_unc_device_and_alternate_data_stream_paths() {
    for path in [
        r"\\example.invalid\test\sample.png",
        r"\\?\UNC\example.invalid\test\sample.png",
        r"\\.\C:\test\sample.png",
        r"\\.\pipe\synthetic",
        r"C:\test\sample.png:another",
        r"\\?\C:\test\sample.png:another",
        r"C:sample.png",
        r"\test\sample.png",
        r"file://example.invalid/sample.png",
    ] {
        assert!(!local(Path::new(path)));
    }
}
