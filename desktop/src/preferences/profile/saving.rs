//! The window owns the reply. The resident retains only a write boundary
//! and a digest, never an editor, a list of applications or an import.
use super::*;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

const BUSY: &str = "正在核对上次保存，请稍后再试。";
const INTERRUPTED: &str = "保存已中断，请重新核对本机设置。";

#[derive(Clone, Copy)]
enum Phase {
    Preparing,
    Cancelled,
    Replacing,
    Finished(Option<[u8; 32]>),
    Failed,
    Uncertain,
}

type Progress = Arc<Mutex<Phase>>;

#[derive(Default)]
pub(super) struct Slot(Mutex<Option<Progress>>);

impl Slot {
    fn current(&self) -> Option<Progress> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn acknowledge(&self, progress: &Progress) -> bool {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !slot.as_ref().is_some_and(|p| Arc::ptr_eq(p, progress)) {
            return false;
        }
        *slot = None;
        true
    }
}

pub(super) struct Writer {
    progress: Progress,
    ask: SyncSender<SyncSender<()>>,
}

impl Writer {
    // Ask the original view again after the temporary file has been synced.
    // Neither a destroyed window nor a previously sent acknowledgement can
    // authorize a replacement after the user has cancelled.
    pub(super) fn confirm(&self) -> Result<()> {
        let (send, reply) = mpsc::sync_channel(1);
        self.ask.send(send).map_err(|_| INTERRUPTED)?;
        reply
            .recv_timeout(Duration::from_secs(8))
            .map_err(|_| INTERRUPTED)
    }

    pub(super) fn replacing(&self) -> Result<()> {
        let mut state = self.progress.lock().map_err(|_| INTERRUPTED)?;
        if !matches!(*state, Phase::Preparing) {
            return Err(INTERRUPTED);
        }
        *state = Phase::Replacing;
        Ok(())
    }

    fn finish(self, profile: &Profile, ok: bool) {
        let mut state = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        *state = match (*state, ok) {
            (Phase::Replacing, true) => Phase::Finished(profile.digest()),
            (Phase::Replacing, false) => Phase::Uncertain,
            _ => Phase::Failed,
        };
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let mut state = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        *state = match *state {
            Phase::Replacing => Phase::Uncertain,
            Phase::Preparing | Phase::Cancelled => Phase::Failed,
            other => other,
        };
    }
}

pub(crate) struct Saving {
    progress: Progress,
    reply: Receiver<(Profile, Result<()>)>,
    approval: Receiver<SyncSender<()>>,
}

impl Drop for Saving {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Saving {
    pub(crate) fn cancel(&self) -> bool {
        let mut state = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, Phase::Preparing) {
            *state = Phase::Cancelled;
        }
        matches!(*state, Phase::Cancelled | Phase::Failed)
    }

    pub(crate) fn committed(&self) -> bool {
        matches!(
            *self.progress.lock().unwrap_or_else(|e| e.into_inner()),
            Phase::Replacing | Phase::Finished(_) | Phase::Uncertain
        )
    }

    // Only the original, still-eligible window may consume this reply.
    pub(crate) fn poll(&self, profile: &mut Profile) -> Option<Result<()>> {
        if let Ok(allow) = self.approval.try_recv() {
            let _ = allow.send(());
        }
        match self.reply.try_recv() {
            Ok((saved, result)) => {
                if matches!(
                    *self.progress.lock().unwrap_or_else(|e| e.into_inner()),
                    Phase::Uncertain
                ) {
                    return Some(Err("请核对重新读取的设置。"));
                }
                if !profile.revisions.0.saving.acknowledge(&self.progress) {
                    return Some(Err(CHANGED));
                }
                *profile = saved;
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(INTERRUPTED)),
        }
    }
}

pub(crate) struct Recovered {
    progress: Progress,
    fresh: Profile,
    phase: Phase,
}

impl Recovered {
    pub(crate) fn apply(self, profile: &mut Profile) -> Option<&'static str> {
        if !profile.revisions.0.saving.acknowledge(&self.progress) {
            return None;
        }
        *profile = self.fresh;
        Some(match self.phase {
            _ if !profile.available() => "无法读取本机设置，请检查文件后重新打开窗口。",
            Phase::Finished(Some(saved)) if Some(saved) == profile.digest() => {
                if profile.rules_pending() {
                    "设置已保存，请重新核对排除名单后再上报。"
                } else {
                    "设置已保存并重新读取。"
                }
            }
            Phase::Failed => "未写入新设置，已重新读取本机设置。",
            _ => "无法确认上次保存，已重新读取本机设置，请核对。",
        })
    }
}

impl Profile {
    fn digest(&self) -> Option<[u8; 32]> {
        match self.storage {
            Some((_, Revision::Saved(stamp))) => Some(stamp),
            _ => None,
        }
    }

    pub(crate) fn saving(&self) -> bool {
        self.writer.is_none() && self.revisions.0.saving.current().is_some()
    }

    pub(crate) fn submitted(&self) -> bool {
        self.revisions.0.saving.current().is_some_and(|progress| {
            matches!(
                *progress.lock().unwrap_or_else(|e| e.into_inner()),
                Phase::Replacing | Phase::Finished(_) | Phase::Uncertain
            )
        })
    }

    pub(crate) fn for_window(revisions: Revisions) -> Self {
        Self {
            revisions,
            ..Self::default()
        }
    }

    // A previous view may have been closed even after rename. Re-open the
    // canonical file instead of passing its private reply to a new window.
    pub(crate) fn recovery(&self) -> Option<impl FnOnce() -> Recovered + Send + use<>> {
        let progress = self.revisions.0.saving.current()?;
        let phase = *progress.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            phase,
            Phase::Preparing | Phase::Cancelled | Phase::Replacing
        ) {
            return None;
        }
        let revisions = self.revisions.clone();
        Some(move || Recovered {
            progress,
            phase,
            fresh: Self::load(revisions),
        })
    }

    pub(crate) fn snapshot(&self) -> Self {
        Self {
            prefs: self.prefs,
            interval: self.interval,
            rules: self.rules.clone(),
            imported: self.imported,
            auto_updates: self.auto_updates,
            undo: self.undo.clone(),
            storage: self.storage.clone(),
            revisions: self.revisions.clone(),
            writer: None,
        }
    }

    pub(crate) fn save_in_background(
        &self,
        valid: impl Fn() -> bool + Send + 'static,
        work: impl FnOnce(&mut Self, &dyn Fn() -> bool) -> Result<()> + Send + 'static,
    ) -> Result<Saving> {
        if self.preferences_pending() {
            return Err(BUSY);
        }
        let progress = Arc::new(Mutex::new(Phase::Preparing));
        let slot = &self.revisions.0.saving;
        {
            let mut active = slot.0.lock().map_err(|_| BUSY)?;
            if active.is_some() {
                return Err(BUSY);
            }
            *active = Some(progress.clone());
        }
        let (ask, approval) = mpsc::sync_channel(1);
        let (send, reply) = mpsc::sync_channel(1);
        let mut staged = self.snapshot();
        staged.writer = Some(Writer {
            progress: progress.clone(),
            ask,
        });
        let signal = progress.clone();
        let worker = std::thread::Builder::new()
            .name("save-settings".into())
            .spawn(move || {
                let live = || valid() && matches!(signal.lock().as_deref(), Ok(Phase::Preparing));
                let result = if live() {
                    work(&mut staged, &live)
                } else {
                    Err(INTERRUPTED)
                };
                if let Some(writer) = staged.writer.take() {
                    writer.finish(&staged, result.is_ok());
                }
                let _ = send.send((staged, result));
            });
        if worker.is_err() {
            slot.acknowledge(&progress);
            return Err("无法开始保存，请稍后重试。");
        }
        Ok(Saving {
            progress,
            reply,
            approval,
        })
    }
}
