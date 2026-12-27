use super::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NAMES: [&str; 2] = ["settings-backup-1-v1", "settings-backup-2-v1"];
const READ: &str = "无法读取这份备份，原文件已保留。";
const REOPEN: &str = "备份已更改，请重新打开「本机备份」。";
const WRITE: &str = "未能完成操作，请重新打开「本机备份」核对。";

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    created: u64,
    active: Values,
}

#[derive(Clone)]
pub(crate) struct Backup {
    index: usize,
    record: Option<Record>,
    digest: Option<[u8; 32]>,
}

impl Backup {
    pub(crate) fn title(&self) -> &'static str {
        if self.index == 0 {
            "备份一"
        } else {
            "备份二"
        }
    }

    pub(crate) fn details(&self) -> Option<(SystemTime, usize, u32)> {
        let r = self.record.as_ref()?;
        Some((
            UNIX_EPOCH.checked_add(Duration::from_secs(r.created))?,
            r.active.rules.len(),
            r.active.interval,
        ))
    }

    fn file(&self, dir: &Path) -> PathBuf {
        dir.join(NAMES[self.index])
    }

    fn unchanged(&self, dir: &Path) -> bool {
        read(&self.file(dir), LIMIT)
            .is_ok_and(|bytes| bytes.map(|b| <[u8; 32]>::from(Sha256::digest(&*b))) == self.digest)
    }

    fn load(index: usize, dir: &Path) -> Result<Self> {
        let mut slot = Self {
            index,
            record: None,
            digest: None,
        };
        if let Some(bytes) = read(&slot.file(dir), LIMIT).map_err(|_| READ)? {
            let record: Record = serde_json::from_slice(&bytes).map_err(|_| READ)?;
            if record.version != 1
                || record.created > 253_402_300_799
                || serde_json::to_vec(&record).map_err(|_| READ)? != *bytes
            {
                return Err(READ);
            }
            record.active.validate().map_err(|_| READ)?;
            slot.record = Some(record);
            slot.digest = Some(Sha256::digest(&*bytes).into());
        }
        Ok(slot)
    }

    pub(crate) fn restore_values(
        &self,
        profile: &Profile,
    ) -> Result<(Preferences, u32, Vec<String>)> {
        let values = &self.record.as_ref().ok_or(READ)?.active;
        let rules = crate::migration::merge(&profile.rules, &values.rules)
            .map_err(|_| "合并后的排除名单超过 64 项或含无效项，当前设置未改动。")?;
        Ok((values.validate()?, values.interval, rules))
    }
}

pub(crate) type Backups = [std::result::Result<Backup, &'static str>; 2];

impl Profile {
    pub(crate) fn backups(&self) -> Result<Backups> {
        let (dir, _) = self.storage.as_ref().ok_or(CHANGED)?;
        Ok(std::array::from_fn(|i| Backup::load(i, dir)))
    }

    pub(crate) fn replace_backup(
        &self,
        slot: &Backup,
        delete: bool,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        let (dir, _) = self.storage.as_ref().ok_or(CHANGED)?;
        let target = slot.file(dir);
        let writer = self.writer.as_ref().ok_or(WRITE)?;
        let ensure = || {
            if !valid() || self.rules_pending() || !self.current() {
                return Err(CHANGED);
            }
            if !slot.unchanged(dir) || !valid() {
                return Err(REOPEN);
            }
            Ok(())
        };
        #[cfg(all(windows, not(test)))]
        let _writer = crate::vault::settings_writer().map_err(|_| CHANGED)?;
        ensure()?;
        if delete {
            if slot.digest.is_none() {
                return Err(REOPEN);
            }
            writer.confirm()?;
            ensure()?;
            writer.replacing()?;
            fs::remove_file(&target).map_err(|_| WRITE)?;
            return match read(&target, LIMIT) {
                Ok(None) => Ok(()),
                _ => Err(WRITE),
            };
        }
        let record = Record {
            version: 1,
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| WRITE)?
                .as_secs(),
            active: Values::new(self.prefs, self.interval, self.rules.clone())?,
        };
        let bytes = serde_json::to_vec(&record).map_err(|_| WRITE)?;
        if bytes.len() > LIMIT {
            return Err(WRITE);
        }
        fs::create_dir_all(dir).map_err(|_| WRITE)?;
        let tmp = dir.join(format!("backup-{}.tmp", uuid::Uuid::new_v4()));
        let mut file = File::create_new(&tmp).map_err(|_| WRITE)?;
        let outcome = (|| {
            let saved = file.write_all(&bytes).and_then(|_| file.sync_all());
            drop(file);
            saved.map_err(|_| WRITE)?;
            if !matches_bytes(&tmp, &bytes) {
                return Err(WRITE);
            }
            writer.confirm()?;
            ensure()?;
            writer.replacing()?;
            fs::rename(&tmp, &target).map_err(|_| WRITE)
        })();
        if outcome.is_err() {
            let _ = fs::remove_file(&tmp);
            return outcome;
        }
        if !matches_bytes(&target, &bytes) {
            return Err(WRITE);
        }
        Ok(())
    }

    pub(crate) fn restore_backup(
        &mut self,
        slot: &Backup,
        approve_notifications: bool,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        let (dir, _) = self.storage.clone().ok_or(CHANGED)?;
        if self.rules_pending() || !slot.unchanged(&dir) {
            return Err(REOPEN);
        }
        let (mut prefs, interval, mut rules) = slot.restore_values(self)?;
        prefs.notifications = prefs
            .notifications
            .reviewed(self.prefs.notifications, approve_notifications);
        let undo = self.undo_for_rules(&mut rules)?;
        let active = Values::new(prefs, interval, rules)?;
        self.commit(active, undo, || slot.unchanged(&dir), valid)
            .map_err(|msg| if msg == STALE { REOPEN } else { msg })
    }
}
