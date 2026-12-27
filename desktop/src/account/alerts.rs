//! The resident owns the opt-in. A window never owns or receives credentials.
use super::*;
use crate::protocol::account::alerts::{Agent, Failure, Login};
use crate::vault::account::Witness;
use sha2::{Digest, Sha256};
use std::sync::{Condvar, Mutex, atomic::AtomicI32};
use uuid::Uuid;

mod worker;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Off,
    Starting,
    Receiving,
    Retrying(Failure),
    Revoking,
    Stopped(Failure),
    Failed(Failure),
    Unconfirmed(Failure),
}

impl Phase {
    pub fn listening(self) -> bool {
        matches!(self, Self::Receiving | Self::Retrying(_))
    }

    pub fn working(self) -> bool {
        self.listening() || matches!(self, Self::Starting | Self::Revoking)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Status {
    pub phase: Phase,
    pub ticket: Option<Uuid>,
    pub device: Option<i32>,
}

pub(super) struct Run {
    owner: [u8; 32],
    ticket: Uuid,
    #[cfg(windows)]
    tag: Uuid,
    epoch: u64,
    stop: Arc<AtomicBool>,
    local: AtomicBool,
    changes: AtomicU64,
    target: AtomicI32,
    status: Mutex<Status>,
    wake: Condvar,
}

fn owner(site: &str, uid: i32) -> [u8; 32] {
    Sha256::new()
        .chain_update(site)
        .chain_update([0])
        .chain_update(uid.to_be_bytes())
        .finalize()
        .into()
}

impl Run {
    fn snapshot(&self) -> Status {
        let mut status = *self.status.lock().unwrap_or_else(|e| e.into_inner());
        if self.stop.load(Ordering::Acquire)
            && (status.phase.listening() || status.phase == Phase::Starting)
        {
            status.phase = Phase::Revoking;
        }
        status
    }

    fn phase(&self, phase: Phase) {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.phase = phase;
        status.ticket = matches!(phase, Phase::Unconfirmed(_)).then_some(self.ticket);
        self.wake.notify_all();
    }

    fn withdraw(&self) {
        self.target.store(0, Ordering::Release);
        #[cfg(windows)]
        crate::resident::notifications::withdraw_activity(self.tag);
    }

    fn stop(&self, local: bool) {
        if local {
            self.local.store(true, Ordering::Release);
        }
        self.stop.store(true, Ordering::Release);
        self.withdraw();
        self.wake.notify_all();
    }

    fn wait(&self, deadline: Instant) {
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        let limit = deadline.saturating_duration_since(Instant::now());
        drop(
            self.wake
                .wait_timeout_while(status, limit, |s| s.phase.working()),
        );
    }

    fn change(&self) {
        self.changes.fetch_add(1, Ordering::AcqRel);
        self.withdraw();
        self.wake.notify_all();
    }
}

#[derive(Default)]
pub(super) struct Hub {
    runs: Vec<Arc<Run>>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop(false);
    }
}

pub(super) enum Transition {
    None,
    Drain(Arc<Run>),
    Resync(Arc<Run>),
}

impl Transition {
    pub(super) fn settle(&self) {
        if let Transition::Drain(run) = self {
            run.wait(Instant::now() + Duration::from_millis(1600));
        }
    }
}

impl Drop for Transition {
    fn drop(&mut self) {
        if let Transition::Resync(run) = self {
            run.change();
        }
    }
}

impl Hub {
    fn by_user(&self, site: &str, uid: i32) -> Option<&Arc<Run>> {
        let expected = owner(site, uid);
        self.runs.iter().find(|run| run.owner == expected)
    }

    fn stop(&self, local: bool) {
        for run in &self.runs {
            if run.snapshot().phase.working() {
                run.stop(local);
            }
        }
    }

    pub(super) fn before(&self, job: Job) -> Transition {
        let Some(run) = self.runs.iter().find(|run| run.snapshot().phase.working()) else {
            return Transition::None;
        };
        match job {
            Job::Remove => {
                run.stop(true);
                Transition::None
            }
            Job::Remote(Operation::Password | Operation::Refresh | Operation::Logout) => {
                run.stop(false);
                Transition::Drain(run.clone())
            }
            Job::Remote(Operation::FollowChange) => {
                run.change();
                Transition::Resync(run.clone())
            }
            _ => Transition::None,
        }
    }
}

impl Account {
    pub(crate) fn alerts_status(&self) -> Status {
        let State::Known(member) = &self.state else {
            return Status::default();
        };
        self.alerts
            .by_user(&member.origin, member.uid)
            .map_or_else(Status::default, |run| run.snapshot())
    }

    pub(crate) fn alert_target(&self) -> Option<i32> {
        let State::Known(member) = &self.state else {
            return None;
        };
        let run = self.alerts.by_user(&member.origin, member.uid)?;
        let target = run.target.load(Ordering::Acquire);
        (target > 0
            && run.epoch == guard::generation()
            && run.snapshot().phase.listening()
            && member.access.as_ref().is_some_and(|a| a.expires() > now()))
        .then_some(target)
    }

    #[cfg(windows)]
    pub(crate) fn alert_tag(&self) -> Option<Uuid> {
        let State::Known(member) = &self.state else {
            return None;
        };
        let tag = self.alerts.by_user(&member.origin, member.uid)?.tag;
        self.alert_click(tag).then_some(tag)
    }

    #[cfg(windows)]
    pub(crate) fn alert_click(&self, tag: Uuid) -> bool {
        let State::Known(member) = &self.state else {
            return false;
        };
        self.alert_target().is_some()
            && self
                .alerts
                .by_user(&member.origin, member.uid)
                .is_some_and(|run| run.tag == tag)
    }

    pub(crate) fn alerts_pending(&self) -> bool {
        self.alerts.runs.iter().any(|run| {
            let phase = run.snapshot().phase;
            phase.working() || matches!(phase, Phase::Unconfirmed(_))
        })
    }

    pub(crate) fn cancel_alert_start(&self) {
        for run in &self.alerts.runs {
            if run.snapshot().phase == Phase::Starting {
                run.stop(false);
            }
        }
    }

    pub(crate) fn stop_alerts(&self) {
        self.alerts.stop(false);
    }

    pub(crate) fn finish_alerts(&self, started: Instant) {
        for run in &self.alerts.runs {
            run.wait(started + Duration::from_millis(1600));
        }
    }

    pub(crate) fn begin_alerts(
        &mut self,
        revision: u64,
        retry: bool,
        window: Foreground,
    ) -> Result<(), &'static str> {
        let State::Known(member) = &self.state else {
            return Err("请先登录。");
        };
        if self.busy() || self.revision != revision || !window.valid() {
            return Err("登录或窗口状态已变化，请重新选择。");
        }
        let login = member
            .access
            .as_ref()
            .ok_or("请先继续登录。")?
            .alert_login();
        if !login.current(if retry { 2 } else { 30 }) {
            return Err("登录即将到期，请先续期。");
        }
        let witness = match &member.material {
            Material::Temporary(_) => None,
            Material::Saved(vault) => Some(vault.witness().ok_or("请先核对本机登录记录。")?),
        };
        let key = owner(&member.origin, member.uid);
        let old = self.alerts_status();
        if self
            .alerts
            .runs
            .iter()
            .any(|run| run.snapshot().phase.working())
        {
            return Err("正在处理上一次提醒登记，请稍后重试。");
        }
        if retry != old.ticket.is_some() {
            return Err("请先查看当前登记的撤销结果。");
        }
        self.alerts
            .runs
            .retain(|run| matches!(run.snapshot().phase, Phase::Unconfirmed(_)));
        if !retry && self.alerts.runs.len() >= 8 {
            return Err("还有多个登记未确认撤销，请先用原账号重试。");
        }
        let epoch = guard::generation();
        let stop = Arc::new(AtomicBool::new(false));
        if !guard::watch_alerts(&stop, epoch) {
            return Err("请在桌面解锁后重试。");
        }
        let run = Arc::new(Run {
            owner: key,
            ticket: old.ticket.unwrap_or_else(Uuid::new_v4),
            #[cfg(windows)]
            tag: Uuid::new_v4(),
            epoch,
            stop,
            local: AtomicBool::new(false),
            changes: AtomicU64::new(0),
            target: AtomicI32::new(0),
            status: Mutex::new(Status {
                phase: if retry {
                    Phase::Revoking
                } else {
                    Phase::Starting
                },
                ticket: None,
                device: if retry { old.device } else { None },
            }),
            wake: Condvar::new(),
        });
        let worker = run.clone();
        std::thread::Builder::new()
            .name("neko-activity-receiver".into())
            .spawn(move || worker.execute(login, witness, window, retry))
            .map_err(|_| "暂时无法处理应用上线提醒，请稍后重试。")?;
        self.alerts.runs.retain(|item| item.owner != key);
        self.alerts.runs.push(run);
        Ok(())
    }
}
