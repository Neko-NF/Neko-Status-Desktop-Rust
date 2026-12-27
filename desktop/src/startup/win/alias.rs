use super::{LIMIT, Launch, command, encode};
use std::{
    fs::File,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::*,
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
};

pub(super) fn program(bytes: &[u8]) -> Option<(String, Launch)> {
    if bytes.len() > LIMIT || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<_> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let line = String::from_utf16(&units).ok()?;
    let name = line.strip_prefix('"')?;
    let (path, launch) = if let Some(path) = name.strip_suffix("\" --background\0") {
        (path, Launch::Tray)
    } else {
        (name.strip_suffix("\" --foreground\0")?, Launch::Window)
    };
    let canonical = match launch {
        Launch::Tray => command(path),
        Launch::Window => encode(path, "--foreground"),
    };
    if canonical.ok()? != bytes {
        return None;
    }
    if !path.as_bytes().first()?.is_ascii_alphabetic()
        || path.get(1..3)? != ":\\"
        || path[3..].split('\\').any(|name| {
            name.is_empty()
                || name.ends_with([' ', '.'])
                || name.contains([':', '/', '*', '?', '<', '>', '|'])
        })
    {
        return None;
    }
    Some((path.to_owned(), launch))
}

fn member(path: &Path, directory: bool) -> Option<File> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let blocked = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_DEVICE
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    // SAFETY: an open handle and a live, correctly sized output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & blocked != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return None;
    }
    Some(file)
}

fn identity(file: &File) -> Option<(u64, [u8; 16])> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: FileIdInfo requires FILE_ID_INFO. The file outlives this query.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    (ok != 0 && id.FileId.Identifier != [0; 16])
        .then_some((id.VolumeSerialNumber, id.FileId.Identifier))
}

fn known_name(path: &Path, name: &str) -> bool {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut found = WIN32_FIND_DATAW::default();
    // SAFETY: the local path comes from our own image and contains no
    // wildcards. The find handle is used exactly once, then released.
    unsafe {
        let handle = FindFirstFileW(wide.as_ptr(), &mut found);
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        FindClose(handle);
    }
    // This only filters spellings. The file system decides whether the
    // two names identify one object, including in case-sensitive folders.
    let matches = |units: &[u16]| {
        let end = units.iter().position(|&v| v == 0).unwrap_or(0);
        end > 0
            && String::from_utf16(&units[..end]).is_ok_and(|s| {
                s.chars().count() == name.chars().count() && s.to_uppercase() == name.to_uppercase()
            })
    };
    matches(&found.cFileName) || matches(&found.cAlternateFileName)
}

// Hold the current image and its parents against rename through the edit.
// Never resolve a whole Run path. Only test a system-reported name under
// the trusted parent, and require identical objects even for case changes.
pub(super) fn lock(expected: &[u8], current: &[u8]) -> Option<(Launch, Vec<File>)> {
    let (image, _) = program(expected)?;
    let (login, actual) = program(current)?;
    if !image[..3].eq_ignore_ascii_case(&login[..3])
        || image.split('\\').count() != login.split('\\').count()
    {
        return None;
    }
    let root = [image.as_bytes()[0].into(), b':'.into(), b'\\'.into(), 0];
    // SAFETY: NUL-terminated local drive root from the current image.
    if !matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return None;
    }
    let mut path = PathBuf::from(&image[..3]);
    let mut held = Vec::new();
    let mut parts = image[3..]
        .split('\\')
        .zip(login[3..].split('\\'))
        .peekable();
    while let Some((original, name)) = parts.next() {
        path.push(original);
        let directory = parts.peek().is_some();
        let file = member(&path, directory)?;
        if name != original {
            if !known_name(&path, name) {
                return None;
            }
            let alias = member(&path.with_file_name(name), directory)?;
            if identity(&file)? != identity(&alias)? {
                return None;
            }
        }
        held.push(file);
    }
    Some((actual, held))
}
