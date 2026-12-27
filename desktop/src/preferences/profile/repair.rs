use super::{backup::Backup, *};

const ORIGINAL: &str = "settings-before-repair-v1";
const STOP: &str = "无法保留原设置。请检查文件权限与可用空间，再重新打开窗口。";
const OLD: &str = "已有修复前的原文件，请先移到安全位置，再重试。";
const FAILED_REPAIR: &str = "未能确认修复结果，请重新打开窗口核对。";

pub(super) fn damaged(dir: &Path) -> Result<[u8; 32]> {
    let bytes = read(&dir.join(SETTINGS), LIMIT)
        .map_err(|_| "无法安全读取原文件，请先检查文件大小与访问权限。")?
        .ok_or("没有找到原设置，请先重新读取。")?;
    if serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok() {
        return Err("原文件可以读取，可能来自其他版本。请先用对应版本打开，文件已保留。");
    }
    Ok(Sha256::digest(&*bytes).into())
}

fn preserve(dir: &Path, expected: [u8; 32]) -> Result<()> {
    let original = read(&dir.join(SETTINGS), LIMIT)
        .map_err(|_| STOP)?
        .ok_or(STOP)?;
    if <[u8; 32]>::from(Sha256::digest(&*original)) != expected {
        return Err(CHANGED);
    }
    let target = dir.join(ORIGINAL);
    if let Some(previous) = read(&target, LIMIT).map_err(|_| STOP)? {
        return if *previous == *original {
            Ok(())
        } else {
            Err(OLD)
        };
    }
    let mut file = File::create_new(&target).map_err(|_| STOP)?;
    file.write_all(&original)
        .and_then(|_| file.sync_all())
        .map_err(|_| STOP)?;
    drop(file);
    if !matches_bytes(&target, &original) {
        return Err(STOP);
    }
    Ok(())
}

impl Profile {
    pub(super) fn repair_settings(
        &mut self,
        backup: &Backup,
        expected: [u8; 32],
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        if self.storage.is_some()
            || self.preferences_pending()
            || self.rules_pending()
            || !self.rules.is_empty()
        {
            return Err(CHANGED);
        }
        let writer = self.writer.as_ref().ok_or(STOP)?;
        let dir = directory().ok_or(STOP)?;
        let confirm = || {
            if !valid() || !backup.unchanged(&dir) || damaged(&dir)? != expected || !valid() {
                return Err(CHANGED);
            }
            Ok(())
        };
        #[cfg(all(windows, not(test)))]
        let _writer = crate::vault::settings_writer().map_err(|_| CHANGED)?;
        confirm()?;
        let (prefs, interval, rules) = backup.restore_values(self)?;
        let recovered = Settings {
            version: 1,
            active: Values::new(prefs, interval, rules)?,
            undo: None,
            auto_updates: false,
        };
        let bytes = serde_json::to_vec(&recovered).map_err(|_| STOP)?;
        if bytes.len() > LIMIT {
            return Err(STOP);
        }
        let target = dir.join(SETTINGS);
        let tmp = dir.join(format!("repair-{}.tmp", uuid::Uuid::new_v4()));
        let mut file = File::create_new(&tmp).map_err(|_| STOP)?;
        let result = (|| {
            let done = file.write_all(&bytes).and_then(|_| file.sync_all());
            drop(file);
            done.map_err(|_| STOP)?;
            if !matches_bytes(&tmp, &bytes) {
                return Err(STOP);
            }
            writer.confirm()?;
            confirm()?;
            let mut expected_grant = self.revisions.0.expected.lock().map_err(|_| STOP)?;
            if !valid() {
                return Err(CHANGED);
            }
            writer.replacing()?;
            preserve(&dir, expected)?;
            if !backup.unchanged(&dir) || damaged(&dir)? != expected {
                return Err(CHANGED);
            }
            *expected_grant = None;
            fs::rename(&tmp, &target).map_err(|_| STOP)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            return result;
        }
        self.revisions
            .0
            .seen_settings
            .store(true, Ordering::Release);
        let mut fresh = Self::open(dir).map_err(|_| FAILED_REPAIR)?;
        if !matches!(&fresh.storage,Some((_,Revision::Saved(d))) if *d== <[u8;32]>::from(Sha256::digest(&bytes)))
        {
            return Err(FAILED_REPAIR);
        }
        fresh.writer = self.writer.take();
        fresh.revisions = self.revisions.clone();
        *self = fresh;
        Ok(())
    }
}
