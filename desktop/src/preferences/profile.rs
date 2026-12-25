//! One canonical settings file. The local rollback copy and the imported
//! values are committed in the same rename. Electron data remains read-only.
use super::{Preferences, directory};
use crate::{
    migration::{Preview, read},
    privacy::valid_rules,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 128 * 1024;
const SETTINGS: &str = "settings-v1";
const CHANGED: &str = "配置已变化或无法读取，请重新打开窗口核对。";
const FAILED: &str = "无法保存设置，请检查本机目录的写入权限。";
const STALE: &str = "预览已失效，请重新核对旧配置。";

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Values {
    appearance: String,
    interval: u32,
    rules: Vec<String>,
}

impl Values {
    fn new(prefs: Preferences, interval: u32, rules: Vec<String>) -> Result<Self> {
        let values = Self {
            appearance: prefs.encode().ok_or(FAILED)?,
            interval,
            rules,
        };
        values.validate()?;
        Ok(values)
    }

    fn validate(&self) -> Result<Preferences> {
        if !matches!(self.interval, 5 | 10 | 15 | 30 | 60 | 120 | 300) || !valid_rules(&self.rules)
        {
            return Err(CHANGED);
        }
        Preferences::parse(&self.appearance).ok_or(CHANGED)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    active: Values,
    undo: Option<Values>,
}

#[derive(PartialEq)]
enum Revision {
    Initial(Option<[u8; 32]>),
    Saved([u8; 32]),
}

// The resident keeps this across window destruction. Only a successful local
// write or explicit new consent can advance the digest used by a live grant.
#[derive(Clone, Default)]
pub struct Revisions(Arc<Mutex<Option<[u8; 32]>>>);

pub struct Profile {
    revisions: Revisions,
    pub prefs: Preferences,
    pub interval: u32,
    pub rules: Vec<String>,
    pub imported: bool,
    undo: Option<Values>,
    storage: Option<(PathBuf, Revision)>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            prefs: Preferences::default(),
            interval: 10,
            rules: vec![],
            imported: false,
            undo: None,
            storage: None,
            revisions: Default::default(),
        }
    }
}

impl Profile {
    pub fn load(revisions: Revisions) -> Self {
        let mut profile = directory()
            .and_then(|dir| Self::open(dir).ok())
            .unwrap_or_default();
        profile.revisions = revisions;
        profile
    }

    fn open(dir: PathBuf) -> Result<Self> {
        let Some(bytes) = read(&dir.join(SETTINGS), LIMIT)? else {
            // An older appearance file is a read-only seed, never a fallback
            // for a damaged settings file which could contain exclusions.
            let legacy = read(&dir.join("appearance-v1"), 64)?;
            let mut profile = Self::default();
            if let Some(bytes) = &legacy {
                profile.prefs = std::str::from_utf8(bytes)
                    .ok()
                    .and_then(Preferences::parse)
                    .ok_or(CHANGED)?;
            }
            let stamp = legacy.map(|v| Sha256::digest(&*v).into());
            profile.storage = Some((dir, Revision::Initial(stamp)));
            return Ok(profile);
        };
        let settings: Settings = serde_json::from_slice(&bytes).map_err(|_| CHANGED)?;
        // Reject alternate representations (including positional arrays,
        // missing optional fields, appended data and unknown schema versions).
        if settings.version != 1 || serde_json::to_vec(&settings).map_err(|_| CHANGED)? != *bytes {
            return Err(CHANGED);
        }
        let prefs = settings.active.validate()?;
        if let Some(prior) = &settings.undo {
            prior.validate()?;
            if !settings.active.rules.starts_with(&prior.rules) {
                return Err(CHANGED);
            }
        }
        Ok(Self {
            prefs,
            interval: settings.active.interval,
            rules: settings.active.rules,
            imported: settings.undo.is_some(),
            undo: settings.undo,
            revisions: Default::default(),
            storage: Some((dir, Revision::Saved(Sha256::digest(&*bytes).into()))),
        })
    }

    /// Pin an actual file before consent. A grant must never reinterpret a
    /// vanished settings file as a new installation, even between two ticks.
    pub(crate) fn prepare_grant(&mut self, valid: impl Fn() -> bool) -> bool {
        match &self.storage {
            Some((_, Revision::Saved(_))) => self.current() && valid(),
            Some((_, Revision::Initial(_))) => {
                Values::new(self.prefs, self.interval, self.rules.clone())
                    .and_then(|active| self.commit(active, None, || true, valid))
                    .is_ok()
            }
            None => false,
        }
    }

    pub(crate) fn share_reader(
        &self,
    ) -> Option<impl Fn() -> Option<Profile> + Send + Sync + 'static> {
        let (dir, Revision::Saved(stamp)) = self.storage.as_ref()? else {
            return None;
        };
        let revisions = self.revisions.clone();
        *revisions.0.lock().ok()? = Some(*stamp);
        let dir = dir.clone();
        Some(move || {
            let expected = revisions.0.lock().ok()?;
            let fresh = Self::open(dir.clone()).ok()?;
            match fresh.storage.as_ref()?.1 {
                Revision::Saved(stamp) if *expected == Some(stamp) => Some(fresh),
                _ => None,
            }
        })
    }

    pub fn current(&self) -> bool {
        let Some((dir, revision)) = &self.storage else {
            return false;
        };
        let Ok(now) = Self::open(dir.clone()) else {
            return false;
        };
        now.storage
            .as_ref()
            .is_some_and(|(_, stamp)| stamp == revision)
            && now.rules == self.rules
            && now.imported == self.imported
            && now.prefs == self.prefs
            && now.interval == self.interval
    }

    pub fn save(&mut self, prefs: Preferences, interval: u32) -> bool {
        Values::new(prefs, interval, self.rules.clone())
            .and_then(|next| self.commit(next, self.undo.clone(), || true, || true))
            .is_ok()
    }

    pub fn import(&mut self, preview: &Preview, valid: impl Fn() -> bool) -> Result<()> {
        if self.imported || self.undo.is_some() {
            return Err("已经导入过旧配置。");
        }
        let prior = Values::new(self.prefs, self.interval, self.rules.clone())?;
        let mut prefs = self.prefs;
        if let Some(theme) = preview.theme {
            prefs.mode = theme;
        }
        let next = Values::new(
            prefs,
            preview.interval.unwrap_or(self.interval),
            preview.merged_rules(&self.rules)?,
        )?;
        self.commit(next, Some(prior), || preview.current(), valid)
    }

    pub fn can_undo(&self) -> bool {
        self.imported && self.undo.is_some()
    }

    pub fn rollback_settings(&self) -> Option<(Preferences, u32, usize)> {
        let prior = self.undo.as_ref()?;
        Some((prior.validate().ok()?, prior.interval, prior.rules.len()))
    }

    pub fn undo(&mut self, valid: impl Fn() -> bool) -> Result<()> {
        let prior = self.undo.clone().ok_or("没有可恢复的导入前设置。")?;
        self.commit(prior, None, || true, valid)
    }

    fn commit(
        &mut self,
        active: Values,
        undo: Option<Values>,
        source: impl Fn() -> bool,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        let (dir, _) = self.storage.as_ref().ok_or(CHANGED)?;
        let verify = || {
            if !valid() || !source() {
                return Err(STALE);
            }
            if !self.current() {
                return Err(CHANGED);
            }
            if !valid() {
                return Err(STALE);
            }
            Ok(())
        };
        verify()?;
        let prefs = active.validate()?;
        let settings = Settings {
            version: 1,
            active,
            undo,
        };
        let bytes = serde_json::to_vec(&settings).map_err(|_| FAILED)?;
        if bytes.len() > LIMIT {
            return Err(FAILED);
        }

        fs::create_dir_all(dir).map_err(|_| FAILED)?;
        let target = dir.join(SETTINGS);
        let tmp = dir.join(format!("settings-{}.tmp", uuid::Uuid::new_v4()));
        let revisions = self.revisions.clone();
        let mut expected = revisions.0.lock().map_err(|_| CHANGED)?;
        let mut file = File::create_new(&tmp).map_err(|_| FAILED)?;
        let result = (|| {
            let written = file.write_all(&bytes).and_then(|_| file.sync_all());
            drop(file);
            written.map_err(|_| FAILED)?;
            if !matches_bytes(&tmp, &bytes) {
                return Err(FAILED);
            }
            verify()?;
            fs::rename(&tmp, &target).map_err(|_| FAILED)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            return result;
        }
        if !matches_bytes(&target, &bytes) {
            // Ambiguous outcome. Never write again from an obsolete in-memory copy.
            self.storage = None;
            return Err(CHANGED);
        }
        let digest = Sha256::digest(&bytes).into();
        if matches!(&self.storage,Some((_,Revision::Saved(old))) if *expected==Some(*old)) {
            *expected = Some(digest);
        }
        self.storage = Some((dir.clone(), Revision::Saved(digest)));
        self.prefs = prefs;
        self.interval = settings.active.interval;
        self.rules = settings.active.rules;
        self.imported = settings.undo.is_some();
        self.undo = settings.undo;
        Ok(())
    }
}

fn matches_bytes(path: &Path, bytes: &[u8]) -> bool {
    matches!(read(path, LIMIT), Ok(Some(data)) if data.as_slice() == bytes)
}

#[cfg(test)]
mod tests;
