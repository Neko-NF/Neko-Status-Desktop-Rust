//! A startup preference is optional, per Windows user and distinct from the
//! current reporting grant. The remote check cannot commit a preference.
use super::*;
use crate::{
    preferences::Profile,
    privacy::Scope,
    vault::startup::{Edit, Error as Storage, Plan, Ticket},
};

mod status;
pub(crate) use status::Status;

pub(crate) const UNKNOWN: &str = "无法确认启动上报是否已关闭。请重试清除，或移除本机配对后再退出。";
pub(crate) const CHANGED: &str = "设备或本机设置已改变。请重新核对启动上报。";
const STOPPED: &str = "未记住授权。请保持窗口在前台，重新操作。";
const PAIR: &str = "未能确认设备绑定。请核对配对后再试。";

pub(crate) struct ColdStart {
    pub ticket: Ticket,
    pub epoch: u64,
    pub created: Instant,
    pub wall: SystemTime,
}

impl ColdStart {
    pub(super) fn load(vault: &Vault) -> Option<Self> {
        let epoch = guard::generation();
        let created = Instant::now();
        let wall = SystemTime::now();
        Some(Self {
            ticket: vault.startup().ok()??,
            epoch,
            created,
            wall,
        })
    }

    pub fn fresh(&self) -> bool {
        self.epoch == guard::generation()
            && self.created.elapsed() < LIMIT
            && self.wall.elapsed().is_ok_and(|d| d < LIMIT)
    }
}

pub(crate) struct Check {
    id: uuid::Uuid,
    epoch: u64,
    stop: Arc<AtomicBool>,
    started: Instant,
    wall: SystemTime,
    channel: Receiver<Result<i32, Error>>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Check {
    pub(crate) fn live(&self) -> bool {
        self.epoch == guard::generation()
            && !self.stop.load(Ordering::Acquire)
            && self.started.elapsed() < LIMIT
            && self.wall.elapsed().is_ok_and(|d| d < LIMIT)
    }

    pub fn poll(&self) -> Option<Result<i32, &'static str>> {
        if !self.live() {
            return Some(Err(STOPPED));
        }
        Some(match self.channel.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) | Ok(Err(Error::Cancelled)) => Err(STOPPED),
            Ok(Ok(id)) => Ok(id),
            Ok(Err(Error::Limited(_))) => Err("验证过于频繁，未记住授权。请稍后再试。"),
            Ok(Err(Error::Network | Error::Unavailable(_))) => {
                Err("无法连接服务器，未记住授权。请检查网络。")
            }
            Ok(Err(_)) => Err(PAIR),
        })
    }
}

impl Device {
    pub(crate) fn automatic(
        &self,
        profile: &Profile,
    ) -> Result<Option<(Ticket, Plan)>, &'static str> {
        let Some(vault) = &self.vault else {
            return Ok(None);
        };
        let vault = vault.try_lock().map_err(|_| UNKNOWN)?;
        self.resolve_startup(vault.startup(), profile)
    }

    fn resolve_startup(
        &self,
        observed: Result<Option<Ticket>, Storage>,
        profile: &Profile,
    ) -> Result<Option<(Ticket, Plan)>, &'static str> {
        let Some(ticket) = observed.map_err(|err| match err {
            Storage::Changed => "程序、安装位置或设备已改变。请清除旧选择后重新设置启动上报。",
            _ => UNKNOWN,
        })?
        else {
            return Ok(None);
        };
        if self.state != (State::Paired { remembered: true }) {
            return Err(CHANGED);
        }
        let plan = ticket.plan(profile).ok_or(CHANGED)?;
        Ok(Some((ticket, plan)))
    }

    pub(crate) fn check_automatic(
        &self,
        profile: &Profile,
        window: guard::Foreground,
        epoch: u64,
    ) -> Result<Check, &'static str> {
        let id = self.identity.as_ref().ok_or(PAIR)?;
        if self.state != (State::Paired { remembered: true })
            || self.sharing.active()
            || !window.valid()
            || !profile.current()
            || profile.rules_pending()
            || epoch != guard::generation()
        {
            return Err(CHANGED);
        }
        if self.sharing.limited(&id.origin) {
            return Err("服务器暂时限制了上报，未记住授权。请稍后再试。");
        }
        let origin = id.origin.clone();
        let key = id.key.clone();
        let vault = self.vault.clone().ok_or(PAIR)?;
        let (tx, channel) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let wall = SystemTime::now();
        if !guard::watch(&stop, epoch) {
            return Err(STOPPED);
        }
        let cancel = stop.clone();
        let read = profile.share_reader().ok_or(CHANGED)?;
        std::thread::Builder::new()
            .name("confirm-bound-device".into())
            .spawn(move || {
                let live = || {
                    window.valid()
                        && !cancel.load(Ordering::Acquire)
                        && epoch == guard::generation()
                        && started.elapsed() < LIMIT
                        && wall.elapsed().is_ok_and(|d| d < LIMIT)
                };
                let current = || {
                    live()
                        && vault
                            .try_lock()
                            .is_ok_and(|v| v.unchanged() && matches!(v.startup(), Ok(None)))
                        && read().is_some_and(|p| !p.rules_pending())
                        && live()
                };
                let reply = if current() {
                    protocol::pairing_delay(false).run(&origin, || {
                        protocol::bound::validate(&origin, &key, &cancel, current)
                    })
                } else {
                    Err(Error::Cancelled)
                };
                let _ = tx.send(reply);
            })
            .map_err(|_| STOPPED)?;
        Ok(Check {
            id: id.id,
            epoch,
            stop,
            started,
            wall,
            channel,
        })
    }

    pub(crate) fn save_automatic(
        &self,
        check: &Check,
        device_id: i32,
        minutes: u32,
        scope: Scope,
        profile: &Profile,
        window: guard::Foreground,
    ) -> Result<(), &'static str> {
        let valid = || check.live() && window.valid();
        if !valid()
            || self.state != (State::Paired { remembered: true })
            || self.identity.as_ref().map(|id| id.id) != Some(check.id)
            || self.sharing.active()
        {
            return Err(STOPPED);
        }
        let mut vault = self
            .vault
            .as_ref()
            .ok_or(PAIR)?
            .try_lock()
            .map_err(|_| UNKNOWN)?;
        let plan = Plan {
            scope,
            minutes,
            device_id,
        };
        let ticket = vault
            .remember_startup(plan, profile, valid)
            .map_err(|error| match error {
                Storage::Interrupted => STOPPED,
                Storage::Changed => CHANGED,
                Storage::Busy | Storage::Unverified => UNKNOWN,
            })?;
        if ticket.plan(profile) == Some(plan) && vault.startup_current(&ticket) && valid() {
            return Ok(());
        }
        vault.forget_startup(&ticket).map_err(|_| UNKNOWN)?;
        Err(STOPPED)
    }

    pub(crate) fn invalidate_automatic(&self) -> Result<Option<Edit>, &'static str> {
        let Some(vault) = &self.vault else {
            return Ok(None);
        };
        vault
            .try_lock()
            .map_err(|_| UNKNOWN)?
            .invalidate_startup()
            .map(Some)
            .map_err(|_| UNKNOWN)
    }

    pub(crate) fn forget_automatic(&mut self, ticket: Option<&Ticket>) -> Result<(), &'static str> {
        self.pause();
        if let Some(ticket) = ticket {
            let mut vault = self
                .vault
                .as_ref()
                .ok_or(UNKNOWN)?
                .try_lock()
                .map_err(|_| UNKNOWN)?;
            vault.forget_startup(ticket).map_err(|_| UNKNOWN)
        } else {
            self.invalidate_automatic().map(drop)
        }
    }
}
