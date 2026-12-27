//! One canonical settings file. The local rollback copy and the imported
//! values are committed in the same rename. Electron data remains read-only.
use super::{CloseAction, Preferences, directory};
use crate::{
    migration::{Preview, Selection, read},
    privacy::valid_rules,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

mod backup;
mod repair;
pub(crate) use backup::{Backup, Backups};
mod admission;
pub(crate) use admission::{FileCheck, FileProof};
mod ordinary;
mod saving;
pub(crate) use saving::{Recovered, Saving};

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
    // Preserve the canonical bytes of profiles from before close preferences.
    #[serde(default, skip_serializing_if = "CloseAction::is_tray")]
    close: CloseAction,
    #[serde(default, skip_serializing_if = "super::UiFont::is_default")]
    font: super::UiFont,
    #[serde(default, skip_serializing_if = "super::UiScale::is_default")]
    scale: super::UiScale,
    #[serde(default, skip_serializing_if = "super::Layout::is_split")]
    layout: super::Layout,
    #[serde(default, skip_serializing_if = "super::Reopen::is_off")]
    reopen: super::Reopen,
    #[serde(default, skip_serializing_if = "super::Notifications::is_default")]
    notifications: super::Notifications,
    #[serde(default, skip_serializing_if = "super::ScreenshotTiming::is_default")]
    screenshot: super::ScreenshotTiming,
    interval: u32,
    rules: Vec<String>,
}

impl Values {
    fn new(prefs: Preferences, interval: u32, rules: Vec<String>) -> Result<Self> {
        let values = Self {
            appearance: prefs.encode().ok_or(FAILED)?,
            font: prefs.font,
            scale: prefs.scale,
            layout: prefs.layout,
            reopen: prefs.reopen,
            notifications: prefs.notifications,
            close: prefs.close,
            screenshot: prefs.screenshot,
            interval,
            rules,
        };
        values.validate()?;
        Ok(values)
    }

    fn validate(&self) -> Result<Preferences> {
        if !super::REPORT_SECONDS.contains(&self.interval)
            || !super::SCREENSHOT_SECONDS.contains(&self.screenshot.seconds)
            || !valid_rules(&self.rules)
        {
            return Err(CHANGED);
        }
        let mut prefs = Preferences::parse(&self.appearance).ok_or(CHANGED)?;
        prefs.font = self.font;
        prefs.scale = self.scale;
        prefs.layout = self.layout;
        prefs.reopen = self.reopen;
        prefs.notifications = self.notifications;
        prefs.close = self.close;
        prefs.screenshot = self.screenshot;
        Ok(prefs)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    active: Values,
    undo: Option<Values>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    auto_updates: bool,
}

impl Settings {
    fn validate(&self) -> Result<Preferences> {
        let prefs = self.active.validate()?;
        if let Some(prior) = &self.undo {
            prior.validate()?;
            if !self.active.rules.starts_with(&prior.rules) {
                return Err(CHANGED);
            }
        }
        Ok(prefs)
    }
}

#[derive(Clone, PartialEq)]
enum Revision {
    Initial(Option<[u8; 32]>),
    Saved([u8; 32]),
}

// Read just the normal, bounded settings source. An inspection never advances
// the consent revision, creates a missing file or tests write access.
pub(crate) struct SettingsSource(Option<(PathBuf, Revision)>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileStatus {
    Initial,
    Saved,
    Changed,
    Unreadable,
}

impl SettingsSource {
    pub(crate) fn reserve_update_check(&self, live: impl Fn() -> bool) -> Result<bool> {
        let Some((dir, Revision::Saved(_))) = &self.0 else {
            return Err(CHANGED);
        };
        #[cfg(all(windows, not(test)))]
        let _writer = crate::vault::settings_writer().map_err(|_| CHANGED)?;
        let local = Profile::open(dir.clone())?;
        if !self.matches(&local) || !local.auto_updates || !live() {
            return Err(CHANGED);
        }
        let stamp = dir.join("last-update-check");
        match stamp.symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() == 0 => {
                let modified = meta.modified().map_err(|_| FAILED)?;
                if !modified
                    .elapsed()
                    .is_ok_and(|age| age >= std::time::Duration::from_secs(86_400))
                {
                    return Ok(false);
                }
                fs::remove_file(&stamp).map_err(|_| FAILED)?;
            }
            Ok(_) => return Err(FAILED),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(FAILED),
        }
        if !live() {
            return Err(CHANGED);
        }
        File::create_new(stamp).map_err(|_| FAILED)?;
        Ok(true)
    }

    pub(crate) fn matches(&self, profile: &Profile) -> bool {
        self.0 == profile.storage
    }

    pub(crate) fn inspect(&self) -> FileStatus {
        let Some((dir, _)) = &self.0 else {
            return FileStatus::Unreadable;
        };
        match Profile::open(dir.clone()) {
            Err(_) => FileStatus::Unreadable,
            Ok(now) if !self.matches(&now) => FileStatus::Changed,
            Ok(now) if now.saved() => FileStatus::Saved,
            Ok(_) => FileStatus::Initial,
        }
    }
}

// The resident keeps this across window destruction. Only a successful local
// write or explicit new consent can advance the digest used by a live grant.
#[derive(Clone, Default)]
pub struct Revisions(Arc<Resident>);

#[derive(Default)]
struct Resident {
    readers: admission::Readers,
    saving: saving::Slot,
    ordinary: ordinary::Queue,
    seen_settings: AtomicBool,
    welcome_seen: AtomicBool,
    missed_page: AtomicBool,
    #[cfg(any(windows, test))]
    notices_muted: AtomicBool,
    #[cfg(windows)]
    requested_limit: Mutex<Option<super::Notifications>>,
    expected: Mutex<Option<[u8; 32]>>,
    // Never put a failed draft, even its program names, into resident state.
    // Serialize explicit rule edits independently of background grant reads.
    rules_pending: Mutex<bool>,
}

enum WriteKind {
    Confirmed,
    Display,
    Page,
}

pub struct Profile {
    writer: Option<saving::Writer>,
    revisions: Revisions,
    pub prefs: Preferences,
    pub interval: u32,
    pub rules: Vec<String>,
    pub imported: bool,
    pub(crate) auto_updates: bool,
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
            auto_updates: false,
            undo: None,
            storage: None,
            revisions: Default::default(),
            writer: None,
        }
    }
}

impl Profile {
    pub(crate) fn settings_source(&self) -> SettingsSource {
        SettingsSource(self.storage.clone())
    }

    // Reuse the existing window record. Showing or skipping first-use help
    // must never save default settings over an unconfirmed set of exclusions.
    pub(crate) fn first_window(&self) -> bool {
        if self.revisions.0.welcome_seen.swap(true, Ordering::AcqRel) {
            return false;
        }
        let Some((dir, Revision::Initial(None))) = &self.storage else {
            return false;
        };
        dir.join(crate::placement::WINDOW_FILE)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }

    pub(crate) fn saved(&self) -> bool {
        matches!(self.storage, Some((_, Revision::Saved(_))))
    }

    pub(crate) fn missed_page(&self) -> bool {
        self.revisions.0.missed_page.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn remember_page(&mut self, page: super::Reopen) -> bool {
        let mut next = self.prefs;
        if !self.saved() || next.reopen.is_off() || page.is_off() || self.rules_pending() {
            return false;
        }
        if next.reopen == page {
            return true;
        }
        next.reopen = page;
        Values::new(next, self.interval, self.rules.clone())
            .and_then(|next| {
                self.write(
                    next,
                    self.undo.clone(),
                    || true,
                    || true,
                    WriteKind::Page,
                    self.auto_updates,
                )
            })
            .is_ok()
    }

    pub(crate) fn mark_missed_page(&self) {
        self.revisions.0.missed_page.store(true, Ordering::Release);
    }

    pub fn available(&self) -> bool {
        self.storage.is_some() && !self.saving()
    }

    pub fn load(revisions: Revisions) -> Self {
        let mut profile = directory()
            .and_then(|dir| Self::open(dir).ok())
            .unwrap_or_default();
        profile.revisions = revisions;
        profile.protect_missing();
        profile
    }

    fn protect_missing(&mut self) {
        // Keep knowledge that this installation had settings independent
        // from the digest of any current grant. A tray reopen before the
        // first grant must not silently lose imported exclusions, either.
        let seen = &self.revisions.0.seen_settings;
        match &self.storage {
            Some((_, Revision::Initial(_))) if seen.load(Ordering::Acquire) => self.storage = None,
            Some((_, Revision::Initial(_))) => (),
            _ => seen.store(true, Ordering::Release),
        }
    }

    pub fn matches_grant(&self) -> bool {
        !self.saving()
            && matches!(&self.storage, Some((_, Revision::Saved(stamp)))
            if self.revisions.0.expected.lock().is_ok_and(|s| *s == Some(*stamp)))
    }

    fn open(dir: PathBuf) -> Result<Self> {
        let Some(bytes) = read(&dir.join(SETTINGS), LIMIT)? else {
            if backup::present(&dir)? {
                return Err(CHANGED);
            }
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
        let prefs = settings.validate()?;
        Ok(Self {
            prefs,
            interval: settings.active.interval,
            rules: settings.active.rules,
            imported: settings.undo.is_some(),
            auto_updates: settings.auto_updates,
            undo: settings.undo,
            revisions: Default::default(),
            writer: None,
            storage: Some((dir, Revision::Saved(Sha256::digest(&*bytes).into()))),
        })
    }

    /// Pin an actual file before consent. A grant must never reinterpret a
    /// vanished settings file as a new installation, even between two ticks.
    pub(crate) fn prepare_grant(&mut self, valid: impl Fn() -> bool) -> bool {
        if self.preferences_pending() {
            return false;
        }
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
        *revisions.0.expected.try_lock().ok()? = Some(*stamp);
        let dir = dir.clone();
        Some(move || {
            let expected = revisions.0.expected.lock().ok()?;
            let mut fresh = Self::open(dir.clone()).ok()?;
            fresh.revisions = revisions.clone();
            match fresh.storage.as_ref()?.1 {
                Revision::Saved(stamp) if *expected == Some(stamp) => Some(fresh),
                _ => None,
            }
        })
    }

    pub fn current(&self) -> bool {
        if self.saving() {
            return false;
        }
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
            && now.auto_updates == self.auto_updates
            && now.prefs == self.prefs
            && now.interval == self.interval
    }

    #[cfg(test)]
    pub fn save(&mut self, prefs: Preferences, interval: u32) -> bool {
        self.save_if(prefs, interval, || true)
    }

    pub(crate) fn cleanup_choices(&self) -> super::Cleanup {
        let ordinary = super::Cleanup {
            ordinary: true,
            ..Default::default()
        };
        super::Cleanup {
            ordinary: ordinary.apply(self.prefs) != self.prefs,
            history: self.can_undo(),
            updates: self.auto_updates,
            notices: self.prefs.notifications.enabled,
        }
    }

    pub(crate) fn cleanup_preferences(
        &mut self,
        choice: super::Cleanup,
        source: &SettingsSource,
        valid: &dyn Fn() -> bool,
    ) -> Result<()> {
        let allowed = self.cleanup_choices();
        if !source.matches(self)
            || !valid()
            || self.rules_pending()
            || choice == super::Cleanup::default()
            || (choice.ordinary && !allowed.ordinary)
            || (choice.history && !allowed.history)
            || (choice.updates && !allowed.updates)
            || (choice.notices && !allowed.notices)
        {
            return Err(CHANGED);
        }
        let next = Values::new(choice.apply(self.prefs), self.interval, self.rules.clone())?;
        let undo = if choice.history {
            None
        } else {
            self.undo.clone()
        };
        self.write(
            next,
            undo,
            || true,
            valid,
            WriteKind::Confirmed,
            self.auto_updates && !choice.updates,
        )
    }

    pub(crate) fn save_update_choice(
        &mut self,
        enabled: bool,
        valid: &dyn Fn() -> bool,
    ) -> Result<()> {
        let next = Values::new(self.prefs, self.interval, self.rules.clone())?;
        self.write(
            next,
            self.undo.clone(),
            || true,
            valid,
            WriteKind::Confirmed,
            enabled,
        )
    }

    pub(crate) fn save_if(
        &mut self,
        prefs: Preferences,
        interval: u32,
        valid: impl Fn() -> bool,
    ) -> bool {
        Values::new(prefs, interval, self.rules.clone())
            .and_then(|next| self.commit(next, self.undo.clone(), || true, valid))
            .is_ok()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn notices_muted(&self) -> bool {
        self.revisions.0.notices_muted.load(Ordering::Acquire)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_notices_muted(&self, muted: bool) {
        #[cfg(windows)]
        if let Ok(mut request) = self.revisions.0.requested_limit.lock() {
            *request = None;
        }
        self.revisions
            .0
            .notices_muted
            .store(muted, Ordering::Release);
    }

    #[cfg(any(windows, test))]
    pub(crate) fn save_notifications(
        &mut self,
        notifications: super::Notifications,
        valid: impl Fn() -> bool,
    ) -> bool {
        let next = Preferences {
            notifications,
            ..self.prefs
        };
        let saved = Values::new(next, self.interval, self.rules.clone())
            .and_then(|active| self.commit(active, self.undo.clone(), || true, valid))
            .is_ok();
        // A background writer cannot lift the resident mute. The original
        // foreground window must accept the exact result while still eligible.
        if self.writer.is_none() {
            self.set_notices_muted(!saved);
        } else if !saved && !self.current() {
            self.storage = None;
        }
        saved
    }

    #[cfg(windows)]
    pub(crate) fn notifications_allowed() -> Option<bool> {
        let profile = Self::open(directory()?).ok()?;
        Some(profile.prefs.notifications.allowed())
    }

    pub(crate) fn mark_rules_pending(&self) {
        if let Ok(mut pending) = self.revisions.0.rules_pending.lock() {
            *pending = true;
        }
    }

    pub(crate) fn confirm_rules(&self) {
        if let Ok(mut pending) = self.revisions.0.rules_pending.try_lock() {
            *pending = false;
        }
    }

    pub fn rules_pending(&self) -> bool {
        let resident = &self.revisions.0;
        resident.expected.is_poisoned() || resident.rules_pending.try_lock().map_or(true, |v| *v)
    }

    pub(crate) fn retain_import_suffix(rules: &mut Vec<String>, imported: &[String]) -> usize {
        let names: HashSet<_> = imported.iter().map(|s| s.to_lowercase()).collect();
        let (local, retained): (Vec<_>, Vec<_>) = rules
            .drain(..)
            .partition(|s| !names.contains(&s.to_lowercase()));
        let count = local.len();
        *rules = local;
        rules.extend(retained);
        count
    }

    fn undo_for_rules(&self, rules: &mut Vec<String>) -> Result<Option<Values>> {
        let mut undo = self.undo.clone();
        if let Some(prior) = &mut undo {
            // v1 encodes provenance by position. Only surviving entries from
            // the imported suffix may disappear on rollback. Membership uses
            // the profile's lowercase keys, not the broader runtime matcher.
            let imported = self
                .rules
                .strip_prefix(prior.rules.as_slice())
                .ok_or(CHANGED)?;
            let count = Self::retain_import_suffix(rules, imported);
            prior.rules = rules[..count].to_vec();
        }
        Ok(undo)
    }

    pub fn save_rules(&mut self, mut rules: Vec<String>, valid: impl Fn() -> bool) -> Result<()> {
        let revisions = self.revisions.clone();
        let mut pending = revisions.0.rules_pending.lock().map_err(|_| CHANGED)?;
        *pending = true;
        if !valid_rules(&rules) {
            return Err("请检查排除名单中的程序名、重复项和 64 项上限。");
        }

        let undo = self.undo_for_rules(&mut rules)?;
        let active = Values::new(self.prefs, self.interval, rules)?;
        self.commit(active, undo, || true, valid).map_err(|err| {
            if err == STALE {
                "保存已取消，请重新核对排除名单。"
            } else {
                err
            }
        })?;
        if self.writer.is_none() {
            *pending = false;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn import(
        &mut self,
        preview: &Preview,
        approve_notifications: bool,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        let mut selection = Selection::default();
        selection.approve_notifications = approve_notifications;
        self.import_selected(preview, &selection, valid)
    }

    pub(crate) fn import_selected(
        &mut self,
        preview: &Preview,
        selection: &Selection,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        if self.imported || self.undo.is_some() {
            return Err("已经导入过旧配置。");
        }
        let prior = Values::new(self.prefs, self.interval, self.rules.clone())?;
        let (prefs, interval) = selection.apply(
            (self.prefs, self.interval),
            (
                preview.portable.apply(self.prefs),
                preview.interval.unwrap_or(self.interval),
            ),
        );
        let next = Values::new(prefs, interval, preview.merged_rules(&self.rules)?)?;
        if !valid() {
            return Err(STALE);
        }
        let _pin = preview.pin()?;
        self.commit(next, Some(prior), || preview.current(), valid)
    }

    pub fn can_undo(&self) -> bool {
        self.imported && self.undo.is_some()
    }

    pub fn rollback_settings(&self) -> Option<(Preferences, u32, usize)> {
        let prior = self.undo.as_ref()?;
        Some((prior.validate().ok()?, prior.interval, prior.rules.len()))
    }

    pub fn undo(&mut self, approve_notifications: bool, valid: impl Fn() -> bool) -> Result<()> {
        let mut prior = self.undo.clone().ok_or("没有可恢复的导入前设置。")?;
        prior.notifications = prior
            .notifications
            .reviewed(self.prefs.notifications, approve_notifications);
        self.commit(prior, None, || true, valid)
    }

    fn commit(
        &mut self,
        active: Values,
        undo: Option<Values>,
        source: impl Fn() -> bool,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(
            active,
            undo,
            source,
            valid,
            WriteKind::Confirmed,
            self.auto_updates,
        )
    }

    fn write(
        &mut self,
        active: Values,
        undo: Option<Values>,
        source: impl Fn() -> bool,
        valid: impl Fn() -> bool,
        kind: WriteKind,
        auto_updates: bool,
    ) -> Result<()> {
        if self.saving() || (matches!(kind, WriteKind::Confirmed) && self.preferences_pending()) {
            return Err(CHANGED);
        }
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
        // Windows can run a resident in more than one session of this user.
        // Writers must not both validate the same revision before replacing it.
        #[cfg(all(windows, not(test)))]
        let _writer = crate::vault::settings_writer().map_err(|_| CHANGED)?;
        verify()?;
        let settings = Settings {
            version: 1,
            active,
            undo,
            auto_updates,
        };
        let prefs = settings.validate()?;
        let bytes = serde_json::to_vec(&settings).map_err(|_| FAILED)?;
        if bytes.len() > LIMIT {
            return Err(FAILED);
        }

        fs::create_dir_all(dir).map_err(|_| FAILED)?;
        let target = dir.join(SETTINGS);
        let tmp = dir.join(format!("settings-{}.tmp", uuid::Uuid::new_v4()));
        let revisions = self.revisions.clone();
        let mut expected = if matches!(kind, WriteKind::Page) {
            revisions.0.expected.try_lock().map_err(|_| CHANGED)?
        } else {
            revisions.0.expected.lock().map_err(|_| CHANGED)?
        };
        let mut file = File::create_new(&tmp).map_err(|_| FAILED)?;
        let result = (|| {
            let written = file.write_all(&bytes).and_then(|_| file.sync_all());
            drop(file);
            written.map_err(|_| FAILED)?;
            if !matches_bytes(&tmp, &bytes) {
                return Err(FAILED);
            }
            if let Some(writer) = &self.writer {
                writer.confirm()?;
            }
            verify()?;
            if let Some(writer) = &self.writer {
                writer.replacing()?;
            }
            fs::rename(&tmp, &target).map_err(|_| FAILED)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            return result;
        }
        revisions.0.seen_settings.store(true, Ordering::Release);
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
        self.auto_updates = settings.auto_updates;
        self.undo = settings.undo;
        Ok(())
    }
}

fn matches_bytes(path: &Path, bytes: &[u8]) -> bool {
    matches!(read(path, LIMIT), Ok(Some(data)) if data.as_slice() == bytes)
}

#[cfg(test)]
mod tests;
