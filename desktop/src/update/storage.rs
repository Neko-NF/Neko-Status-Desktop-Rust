//! The network cannot select a path. Only a newly created, local file in the
//! user's Downloads folder may be published, and only after its contents match.
use super::Failure;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(super) use windows::{downloads, reveal, signature};

#[cfg(not(windows))]
pub(super) fn downloads() -> Result<PathBuf, Failure> {
    Err(Failure::Unavailable)
}

pub(super) struct Staged {
    pub file: File,
    target: PathBuf,
    #[cfg(windows)]
    _directories: Vec<File>,
    #[cfg(windows)]
    saved: bool,
    #[cfg(not(windows))]
    part: PathBuf,
}

impl Staged {
    pub fn create(root: &Path, name: &str) -> Result<Self, Failure> {
        let target = root.join(name);
        #[cfg(windows)]
        let handles = windows::lock_local(root, &target)?;
        match fs::symlink_metadata(&target) {
            Ok(_) => return Err(Failure::Exists),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Failure::Storage),
        }
        let part = root.join(format!("Neko-{}.part", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        windows::exclusive(&mut options);
        let file = options.open(&part).map_err(|_| Failure::Storage)?;
        let stage = Self {
            file,
            target,
            #[cfg(windows)]
            _directories: handles,
            #[cfg(windows)]
            saved: false,
            #[cfg(not(windows))]
            part,
        };
        #[cfg(windows)]
        windows::prepare(&stage.file, &part)?;
        Ok(stage)
    }

    #[cfg(windows)]
    pub fn publish(mut self) -> Result<(), Failure> {
        windows::publish(&self.file, &self.target)?;
        self.saved = true;
        Ok(())
    }

    // Local, isolated transport tests. A non-Windows app cannot obtain a
    // destination or a production endpoint.
    #[cfg(not(windows))]
    pub fn publish(self) -> Result<(), Failure> {
        fs::hard_link(&self.part, &self.target).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => Failure::Exists,
            _ => Failure::Storage,
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.saved {
            // Also covers failures while setting up the stream or renaming.
            let _ = windows::delete_on_close(&self.file, true);
        }
        #[cfg(not(windows))]
        let _ = fs::remove_file(&self.part);
    }
}
