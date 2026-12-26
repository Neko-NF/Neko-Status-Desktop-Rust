use super::*;
use crate::vault::startup::{Edit, Error as Storage};

const UNKNOWN: &str = "未能确认启动上报已关闭。请在「上报与隐私」中重新读取后再试。";

pub(crate) struct SettingsCheck {
    snapshot: Snapshot,
    until: Option<Instant>,
    window: guard::Foreground,
    stop: Arc<AtomicBool>,
    reply: Receiver<Result<Edit, Storage>>,
}

impl Drop for SettingsCheck {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl SettingsCheck {
    pub(crate) fn begin(
        device: &Device,
        window: guard::Foreground,
        expected: Option<Ticket>,
        source: Option<(u64, Instant)>,
    ) -> Result<Self, &'static str> {
        let epoch = source.map_or_else(guard::generation, |(epoch, _)| epoch);
        let until = source.map(|(_, until)| until);
        match device.state {
            State::Reading => return Err("正在核对设备配对，请稍后再试。"),
            State::ReadFailed(_) => return Err("尚未读到配对信息。请在概览重新读取后再试。"),
            State::Removing => return Err("正在移除本机配对，请稍后再试。"),
            _ => (),
        }
        if device.closing_startup() || device.narrowing_startup() {
            return Err("正在更新启动上报，请稍后再试。");
        }
        if device.credentials_busy() {
            return Err(BUSY);
        }
        if !window.valid()
            || device.sharing.active()
            || epoch != guard::generation()
            || until.is_some_and(|limit| Instant::now() >= limit)
        {
            return Err(INTERRUPTED);
        }
        let vault = device.vault.clone().ok_or(UNKNOWN)?;
        let snapshot = Snapshot::new(device, &vault, epoch, expected.map(Arc::new));
        let proof = snapshot.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("disable-startup-for-edit".into())
            .spawn(move || {
                let current = || {
                    !cancel.load(Ordering::Acquire)
                        && proof.epoch == guard::generation()
                        && proof.timely()
                        && until.is_none_or(|limit| Instant::now() < limit)
                };
                // Windows may stall while the user cancels or the source form expires.
                let live = || current() && window.valid() && current();
                let result = vault
                    .try_lock()
                    .map_err(|_| Storage::Busy)
                    .and_then(|mut v| v.disable_for_edit(proof.startup.as_deref(), live));
                let _ = send.send(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            snapshot,
            until,
            window,
            stop,
            reply,
        })
    }

    pub(crate) fn live(&self) -> bool {
        self.window.valid()
            && self.snapshot.epoch == guard::generation()
            && self.snapshot.timely()
            && self.until.is_none_or(|limit| Instant::now() < limit)
            && !self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn current(&self, device: &Device) -> bool {
        self.snapshot.validate(device).is_ok()
            && self.live()
            && !device.closing_startup()
            && !device.narrowing_startup()
    }

    pub(crate) fn poll(&self, device: &Device) -> Option<Result<Edit, &'static str>> {
        if let Err(reason) = self.snapshot.validate(device) {
            return Some(Err(reason));
        }
        if !self.live() || device.closing_startup() || device.narrowing_startup() {
            return Some(Err(INTERRUPTED));
        }
        match self.reply.try_recv() {
            Ok(Ok(edit)) => Some(Ok(edit)),
            Ok(Err(Storage::Changed)) => Some(Err("设备或启动授权已更改。请重新读取后再试。")),
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => Some(Err(UNKNOWN)),
            Err(TryRecvError::Empty) => None,
        }
    }
}
