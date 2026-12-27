use super::*;
use std::{
    ffi::OsString,
    io::Write,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Prefix},
    ptr::{copy_nonoverlapping, null_mut},
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{
        Com::CoTaskMemFree,
        SystemServices::FILE_NAMED_STREAMS,
        WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    },
    UI::Shell::{FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};

pub(crate) fn downloads() -> Result<PathBuf, Failure> {
    let mut path = null_mut();
    // SAFETY: use the current user's known folder without creating or opening
    // it. The shell returns a NUL-terminated UTF-16 string allocated by COM.
    unsafe {
        let result = SHGetKnownFolderPath(
            &FOLDERID_Downloads,
            KF_FLAG_DONT_VERIFY as u32,
            null_mut(),
            &mut path,
        );
        let folder = if result >= 0 && !path.is_null() {
            let mut n = 0;
            while n < 32767 && *path.add(n) != 0 {
                n += 1;
            }
            (n > 0 && n < 32767)
                .then(|| PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(path, n))))
        } else {
            None
        };
        CoTaskMemFree(path.cast());
        folder.ok_or(Failure::Storage)
    }
}

pub(super) fn lock_local(root: &Path, target: &Path) -> Result<Vec<File>, Failure> {
    let mut components = root.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(Failure::Storage);
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(Failure::Storage);
    };
    if components.next() != Some(Component::RootDir)
        || components
            .any(|p| !matches!(p, Component::Normal(s) if !s.as_encoded_bytes().contains(&b':')))
        || target.as_os_str().encode_wide().count() >= 260
    {
        return Err(Failure::Storage);
    }
    let volume = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: only a drive root, checked before accessing the folder.
    if !matches!(
        unsafe { GetDriveTypeW(volume.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return Err(Failure::Storage);
    }

    // Keep each component open without FILE_SHARE_DELETE. Do not follow
    // junctions, cloud placeholders or symlinks in a redirected profile.
    let mut handles = Vec::new();
    for dir in root
        .ancestors()
        .filter(|p| p.has_root())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let handle = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)
            .map_err(|_| Failure::Storage)?;
        let meta = handle.metadata().map_err(|_| Failure::Storage)?;
        if !meta.is_dir()
            || meta.file_attributes()
                & (FILE_ATTRIBUTE_REPARSE_POINT
                    | FILE_ATTRIBUTE_DEVICE
                    | FILE_ATTRIBUTE_OFFLINE
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
                != 0
        {
            return Err(Failure::Storage);
        }
        handles.push(handle);
    }
    let directory = handles.last().ok_or(Failure::Storage)?;
    let mut flags = 0;
    let mut filesystem = [0u16; 261];
    // SAFETY: the directory handle stays open. Both outputs are writable
    // and the filesystem name buffer length is expressed in UTF-16 units.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            directory.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    };
    if ok == 0
        || flags & FILE_NAMED_STREAMS == 0
        || !filesystem
            .iter()
            .copied()
            .take(5)
            .eq("NTFS\0".encode_utf16())
    {
        return Err(Failure::Storage);
    }
    Ok(handles)
}

fn identity(file: &File) -> Result<(u32, u32, u32), Failure> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file is open and the information buffer has the required type.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || (info.nFileIndexHigh, info.nFileIndexLow) == (0, 0)
    {
        return Err(Failure::Storage);
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

pub(super) fn exclusive(options: &mut OpenOptions) {
    options
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
}

pub(super) fn prepare(file: &File, part: &Path) -> Result<(), Failure> {
    // A ZIP from the network keeps its Internet zone when renamed. Never put
    // a CDN query string, username or other private data in the marker.
    let mut zone = part.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let mut marker = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_DELETE)
        .open(zone)
        .map_err(|_| Failure::Storage)?;
    if identity(file)? != identity(&marker)? {
        return Err(Failure::Storage);
    }
    marker
        .write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")
        .and_then(|_| marker.sync_all())
        .map_err(|_| Failure::Storage)?;
    drop(marker);
    delete_on_close(file, true)
}

pub(super) fn delete_on_close(file: &File, delete: bool) -> Result<(), Failure> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: exclusive handle opened for DELETE, borrowed for this call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(Failure::Storage)
    }
}

pub(super) fn publish(file: &File, target: &Path) -> Result<(), Failure> {
    let path: Vec<u16> = target.as_os_str().encode_wide().collect();
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset + (path.len() + 1) * 2;
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: usize storage provides pointer alignment and room for the
    // complete variable-sized name, including NUL. Zero initialization leaves
    // ReplaceIfExists false and RootDirectory null. No path can be overwritten.
    unsafe {
        (*info).FileNameLength = (path.len() * 2) as u32;
        copy_nonoverlapping(
            path.as_ptr(),
            storage.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            path.len(),
        );
    }
    delete_on_close(file, false)?;
    // SAFETY: the same handle used to write and verify the file, with a
    // checked absolute path and the initialized buffer still in scope.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            bytes as u32,
        )
    };
    if ok != 0 {
        Ok(())
    } else if io::Error::last_os_error().kind() == io::ErrorKind::AlreadyExists
        || fs::symlink_metadata(target).is_ok()
    {
        Err(Failure::Exists)
    } else {
        Err(Failure::Storage)
    }
}

fn open_local(path: &Path) -> Result<File, Failure> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)
        .map_err(|_| Failure::Storage)?;
    let info = file.metadata().map_err(|_| Failure::Storage)?;
    if !info.is_file()
        || info.file_attributes()
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_DEVICE
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
    {
        return Err(Failure::Storage);
    }
    identity(&file)?;
    Ok(file)
}

pub(crate) fn reveal(
    offer: &crate::update::Offer,
    valid: impl Fn() -> Result<(), Failure>,
) -> Result<(), Failure> {
    use windows_sys::Win32::{
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName},
    };
    valid()?;
    let root = downloads()?;
    let path = root.join(offer.filename());
    let _lock = lock_local(&root, &path)?;
    valid()?;
    let mut file = open_local(&path)?;
    crate::update::download::verify_contents(&mut file, offer, &valid)?;
    valid()?;
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut item = null_mut();
    // SAFETY: On this worker thread initialize one apartment for the absolute, local
    // item. The path and its parents stay pinned until Explorer accepts the selection.
    unsafe {
        if CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        ) < 0
        {
            return Err(Failure::Unavailable);
        }
        let parsed = SHParseDisplayName(wide.as_ptr(), null_mut(), &mut item, 0, null_mut());
        let result = if parsed < 0 || item.is_null() {
            Err(Failure::Storage)
        } else if let Err(err) = valid() {
            Err(err)
        } else if SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0) < 0 {
            Err(Failure::Unavailable)
        } else {
            Ok(())
        };
        CoTaskMemFree(item.cast());
        CoUninitialize();
        result
    }
}

mod authenticode;
pub(crate) use authenticode::signature;
