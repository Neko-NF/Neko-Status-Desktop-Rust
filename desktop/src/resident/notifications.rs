//! A single, short-lived in-memory feed. Shell payloads are drawn exclusively
//! from this vocabulary. No percentage, user, site, process or reply is retained.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[cfg(windows)]
#[path = "notifications/shell.rs"]
mod shell;
#[cfg(windows)]
pub use shell::{
    Click, Shell, changed, clicked, configure, forget, hold, observe, pause_from_tray,
    received_activity, recent, service, shutdown, withdraw_activity,
};

const COOLDOWN: Duration = Duration::from_secs(180);
const KEEP: Duration = Duration::from_secs(900);
const FRESH: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Notice {
    Cpu,
    Memory,
    Both,
    Started,
    Paused,
    Expired,
    Denied,
    Limited,
    Interrupted,
    Activity(uuid::Uuid),
}

impl Notice {
    pub fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Activity(_) => ("应用上线提醒", "有关注的应用上线了，打开关注动态查看。"),
            Self::Cpu => ("CPU 警告", "CPU 使用率超过 90%。"),
            Self::Memory => ("内存警告", "内存使用率超过 85%。"),
            Self::Both => ("系统负载较高", "CPU 使用率超过 90%，内存使用率超过 85%。"),
            Self::Started => ("服务状态变更", "上报服务已启动。"),
            Self::Paused => ("服务状态变更", "上报已暂停。"),
            Self::Expired => ("授权已到期", "上报已停止。如需继续，请重新授权。"),
            Self::Denied => ("设备绑定异常", "上报已停止，请核对设备配对。"),
            Self::Limited => ("请求限流", "上报已限流，请到「上报与隐私」查看状态。"),
            Self::Interrupted => ("上报已暂停", "请在「上报与隐私」中查看原因。"),
        }
    }

    pub fn activity(self) -> Option<uuid::Uuid> {
        match self {
            Self::Activity(tag) => Some(tag),
            _ => None,
        }
    }

    fn resource(self) -> bool {
        matches!(self, Self::Cpu | Self::Memory | Self::Both)
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Delivery {
    Pending,
    Local,
    Unavailable,
    Quiet,
    Unknown,
    Failed,
    Submitted,
}

impl Delivery {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "准备通知",
            Self::Local => "仅应用内",
            Self::Unavailable => "托盘不可用",
            Self::Quiet => "系统暂不接收通知",
            Self::Unknown => "无法确认通知状态",
            Self::Failed => "系统通知提交失败",
            Self::Submitted => "已提交给 Windows",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub at: Instant,
    pub notice: Notice,
    pub delivery: Delivery,
}

#[derive(Clone, Copy)]
struct Request {
    at: Instant,
    notice: Notice,
    epoch: u64,
    version: u64,
}

struct Feed {
    // A hidden startup has no window to supply preferences. Its first
    // event may ask the worker, but only a positive result permits delivery.
    unread: bool,
    allowed: bool,
    changed: bool,
    version: u64,
    cpu: Option<Instant>,
    memory: Option<Instant>,
    services: Vec<(Notice, Instant)>,
    pending: Option<Request>,
    tray_pause: Option<(u64, Instant)>,
    items: VecDeque<Entry>,
}

impl Feed {
    const fn new() -> Self {
        Self {
            unread: true,
            allowed: false,
            changed: false,
            version: 0,
            cpu: None,
            memory: None,
            services: Vec::new(),
            pending: None,
            tray_pause: None,
            items: VecDeque::new(),
        }
    }

    fn invalidate(&mut self) {
        self.version = self.version.wrapping_add(1);
        if let Some(req) = self.pending.take() {
            self.result(req, Delivery::Local);
        }
    }

    fn configure(&mut self, enabled: bool, quiet: bool) -> bool {
        self.changed = false;
        let allowed = enabled && !quiet;
        if !self.unread && self.allowed == allowed {
            return false;
        }
        // A foreground window may open between the first sample and its
        // background check. Preserve that check only for an initial opt-in.
        if !self.unread || !allowed {
            self.invalidate();
        }
        self.unread = false;
        self.allowed = allowed;
        true
    }

    fn hold(&mut self) {
        self.unread = false;
        self.invalidate();
        self.allowed = false;
        self.changed = true;
    }

    fn forget(&mut self) {
        self.tray_pause = None;
        self.invalidate();
        self.items.retain(|entry| entry.notice.resource());
        self.services.clear();
    }

    fn recent(&self, now: Instant) -> Vec<Entry> {
        self.items
            .iter()
            .take_while(|item| now.saturating_duration_since(item.at) < KEEP)
            .copied()
            .collect()
    }

    fn observe(&mut self, now: Instant, epoch: u64, cpu: Option<f64>, memory: Option<f64>) {
        self.items
            .retain(|item| now.saturating_duration_since(item.at) < KEEP);
        let due = |value: Option<f64>, threshold, last: &mut Option<Instant>| {
            let high = value.is_some_and(|p| p > threshold && p <= 100.);
            if high && last.is_none_or(|at| now.saturating_duration_since(at) >= COOLDOWN) {
                *last = Some(now);
                true
            } else {
                false
            }
        };
        let notice = match (
            due(cpu, 90., &mut self.cpu),
            due(memory, 85., &mut self.memory),
        ) {
            (true, true) => Notice::Both,
            (true, false) => Notice::Cpu,
            (false, true) => Notice::Memory,
            (false, false) => return,
        };
        self.post(now, epoch, notice);
    }

    fn transition(&mut self, now: Instant, epoch: u64, current: u64, notice: Notice) {
        // A tray pause interrupts the old grant immediately. Only the matching
        // pause receipt may follow it into the next epoch, never an old click.
        let requested = notice == Notice::Paused
            && self.tray_pause.take().is_some_and(|(prior, at)| {
                prior == epoch
                    && current == epoch.wrapping_add(1)
                    && now.saturating_duration_since(at) < FRESH
            });
        self.post(now, if requested { current } else { epoch }, notice);
    }

    fn post(&mut self, now: Instant, epoch: u64, notice: Notice) {
        // A newer transition supersedes an unsent service message. A resource
        // warning must never replace a pending service failure.
        let mut repeated = false;
        if !notice.resource() {
            self.services
                .retain(|(_, at)| now.saturating_duration_since(*at) < COOLDOWN);
            repeated = self.services.iter().any(|(kind, _)| *kind == notice);
            if repeated
                && self
                    .items
                    .iter()
                    .find(|item| !item.notice.resource())
                    .is_some_and(|item| item.notice == notice)
            {
                return;
            }
            self.invalidate();
            if !repeated {
                self.services.push((notice, now));
            }
        }
        let queue = (self.unread || self.allowed) && !repeated && self.pending.is_none();
        self.items.truncate(5);
        self.items.push_front(Entry {
            at: now,
            notice,
            delivery: if queue {
                Delivery::Pending
            } else {
                Delivery::Local
            },
        });
        if queue {
            self.pending = Some(Request {
                at: now,
                notice,
                epoch,
                version: self.version,
            });
        }
    }

    fn withdraw_activity(&mut self, tag: uuid::Uuid) {
        if self
            .pending
            .is_some_and(|r| r.notice.activity() == Some(tag))
        {
            self.pending = None;
        }
        self.items
            .retain(|item| item.notice.activity() != Some(tag));
    }

    fn receive(&mut self, now: Instant, epoch: u64, tag: uuid::Uuid) {
        // Coalesce only activity, never supersede a service failure.
        self.withdraw_activity(tag);
        let queue = self.allowed && !self.unread && self.pending.is_none();
        let notice = Notice::Activity(tag);
        self.items.truncate(5);
        self.items.push_front(Entry {
            at: now,
            notice,
            delivery: if queue {
                Delivery::Pending
            } else {
                Delivery::Local
            },
        });
        if queue {
            self.pending = Some(Request {
                at: now,
                notice,
                epoch,
                version: self.version,
            });
        }
    }

    fn matches(&self, req: Request, now: Instant, epoch: u64, max: Duration) -> bool {
        self.version == req.version
            && (req.notice.activity().is_none()
                || self
                    .items
                    .iter()
                    .any(|entry| entry.notice == req.notice && entry.at == req.at))
            && epoch == req.epoch
            && now.saturating_duration_since(req.at) < max
    }

    fn current(&self, req: Request, now: Instant, epoch: u64, max: Duration) -> bool {
        self.allowed && self.matches(req, now, epoch, max)
    }

    fn can_check(&self, req: Request, now: Instant, epoch: u64) -> bool {
        (self.unread || self.allowed) && self.matches(req, now, epoch, FRESH)
    }

    fn review(
        &mut self,
        req: Request,
        now: Instant,
        epoch: u64,
        saved: Option<bool>,
    ) -> Result<(), Delivery> {
        if !self.can_check(req, now, epoch) {
            return Err(Delivery::Local);
        }
        let first = std::mem::take(&mut self.unread);
        match saved {
            Some(true) => {
                self.allowed = true;
                Ok(())
            }
            Some(false) if first => {
                self.invalidate();
                Err(Delivery::Local)
            }
            other => {
                self.hold();
                Err(if other.is_some() {
                    Delivery::Local
                } else {
                    Delivery::Unknown
                })
            }
        }
    }

    fn expire(&mut self, now: Instant, epoch: u64) {
        if let Some(req) = self.pending
            && !self.can_check(req, now, epoch)
        {
            self.pending = None;
            self.result(req, Delivery::Local);
        }
    }

    fn take(&mut self, now: Instant, epoch: u64) -> Option<Request> {
        self.expire(now, epoch);
        self.pending.take()
    }

    fn result(&mut self, req: Request, delivery: Delivery) {
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|item| item.at == req.at && item.notice == req.notice)
        {
            item.delivery = delivery;
        }
    }
}

#[cfg(test)]
#[path = "notifications/tests.rs"]
mod tests;
