//! File checks carry no credential, requested action, or image. Only a live
//! caller can join their result to the original foreground confirmation.
use super::*;
use std::{
    sync::{
        atomic::AtomicUsize,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};

const WAIT: Duration = Duration::from_secs(8);
const FRESH: Duration = Duration::from_secs(1);
const BUSY: &str = "本机设置仍在处理中，请稍后重试。";
const STOPPED: &str = "未能及时核对本机设置，请重试。";

#[derive(Clone, Copy)]
struct Time(Instant, SystemTime);

impl Time {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn within(self, limit: Duration) -> bool {
        self.0.elapsed() < limit && self.1.elapsed().is_ok_and(|age| age < limit)
    }
}

struct Selected {
    revisions: Revisions,
    source: SettingsSource,
    prefs: Preferences,
    interval: u32,
    auto_updates: bool,
    rules: Vec<String>,
    imported: bool,
}

pub(crate) struct FileProof {
    selected: Box<Selected>,
    read: Time,
}

impl FileProof {
    fn from_read(profile: &Profile) -> Self {
        Self {
            selected: Box::new(Selected {
                revisions: profile.revisions.clone(),
                source: profile.settings_source(),
                prefs: profile.prefs,
                interval: profile.interval,
                auto_updates: profile.auto_updates,
                rules: profile.rules.clone(),
                imported: profile.imported,
            }),
            read: Time::now(),
        }
    }

    // Worker only. Do not hold the resident's expected-revision lock while
    // reading. Only an accepted consent may pin a new reader to that revision.
    pub(crate) fn read(profile: &Profile) -> Result<Self> {
        if !profile.ready_to_share() || !profile.current() {
            return Err(CHANGED);
        }
        Ok(Self::from_read(profile))
    }

    pub(crate) fn matches(&self, profile: &Profile) -> bool {
        self.read.within(FRESH)
            && profile.ready_to_share()
            && Arc::ptr_eq(&self.selected.revisions.0, &profile.revisions.0)
            && self.selected.source.matches(profile)
            && self.selected.rules == profile.rules
            && self.selected.imported == profile.imported
            && self.selected.prefs == profile.prefs
            && self.selected.interval == profile.interval
            && self.selected.auto_updates == profile.auto_updates
    }
}

// Allow a menu refresh beside a user action, but bound abandoned OS reads
// across retries, cancellation and opening another window from the tray.
#[derive(Default)]
pub(super) struct Readers(AtomicUsize);
struct Reader(Revisions);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.0.readers.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct FileCheck {
    reply: Receiver<Result<FileProof>>,
    started: Time,
    creating: Option<Saving>,
}

impl Profile {
    pub(crate) fn ready_to_share(&self) -> bool {
        self.saved() && !self.saving() && !self.preferences_pending()
    }

    pub(crate) fn check_file(&self) -> Result<FileCheck> {
        if !self.ready_to_share() {
            return Err(if self.saved() { BUSY } else { CHANGED });
        }
        let reader = Reader(self.revisions.clone());
        if self.revisions.0.readers.0.fetch_add(1, Ordering::AcqRel) >= 2 {
            return Err(BUSY);
        }
        let staged = self.snapshot();
        let started = Time::now();
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("share-settings".into())
            .spawn(move || {
                let result = FileProof::read(&staged);
                drop(reader);
                let _ = send.send(result);
            })
            .map_err(|_| STOPPED)?;
        Ok(FileCheck {
            reply,
            started,
            creating: None,
        })
    }

    pub(crate) fn prepare_file(
        &self,
        active: impl Fn() -> bool + Send + 'static,
    ) -> Result<FileCheck> {
        if self.saved() {
            return self.check_file();
        }
        if !self.available() {
            return Err(CHANGED);
        }
        let started = Time::now();
        let (send, reply) = mpsc::sync_channel(1);
        let creating = self.save_in_background(
            move || started.within(WAIT) && active(),
            move |staged, live| {
                if !staged.prepare_grant(live) {
                    return Err(CHANGED);
                }
                // The commit already compared the entire installed file.
                send.send(Ok(FileProof::from_read(staged)))
                    .map_err(|_| STOPPED)
            },
        )?;
        Ok(FileCheck {
            reply,
            started,
            creating: Some(creating),
        })
    }
}

impl FileCheck {
    pub(crate) fn poll_read(&self, profile: &Profile) -> Option<Result<FileProof>> {
        if !self.started.within(WAIT) {
            return Some(Err(STOPPED));
        }
        Some(match self.reply.try_recv() {
            Ok(Ok(proof)) if proof.matches(profile) => Ok(proof),
            Ok(_) => Err(CHANGED),
            Err(TryRecvError::Disconnected) => Err(STOPPED),
            Err(TryRecvError::Empty) => return None,
        })
    }

    pub(crate) fn poll(&mut self, profile: &mut Profile) -> Option<Result<FileProof>> {
        if !self.started.within(WAIT) {
            return Some(Err(STOPPED));
        }
        if let Some(save) = &self.creating {
            if let Err(error) = save.poll(profile)? {
                return Some(Err(error));
            }
            self.creating = None;
        }
        self.poll_read(profile)
    }
}
