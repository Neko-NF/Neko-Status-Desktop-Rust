use super::{Duration, Error, Grant, Instant, Ordering, Snapshot, SystemTime};
use std::{collections::VecDeque, sync::Arc};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Idle,
    Checking,
    Sending,
    Confirmed,
    Waiting(&'static str),
    Limited,
    Paused,
    Expired,
    Denied,
    Storage,
    Profile,
    Blocked(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Pending,
    Confirmed(SystemTime),
    Rejected,
    Unknown,
}

// Basic-only receipts imply both optional fields off and no image result.
struct Receipt {
    number: u64,
    sent: SystemTime,
    outcome: Outcome,
}

#[derive(Default)]
pub(super) struct Ledger {
    grant: Option<Arc<Grant>>,
    stage: Stage,
    next: Option<Instant>,
    limits: VecDeque<(String, Instant)>,
    failures: u32,
    before_report: bool,
    serial: u64,
    history: VecDeque<Receipt>,
    last_ack: Option<SystemTime>,
    prior: bool,
}

impl Ledger {
    pub(super) fn active(&mut self) -> bool {
        if let Some(grant) = &self.grant
            && !grant.live(&grant.stop)
        {
            let expired = grant.remaining() == Some(Duration::ZERO);
            self.halt(if expired {
                Stage::Expired
            } else {
                Stage::Paused
            });
        }
        self.grant.is_some()
    }

    pub(super) fn current(&mut self, grant: &Arc<Grant>) -> bool {
        self.grant.as_ref().is_some_and(|g| Arc::ptr_eq(g, grant)) && self.active()
    }

    pub(super) fn begin(&mut self, grant: Arc<Grant>) -> bool {
        if self.active() || matches!(self.stage, Stage::Denied | Stage::Storage) {
            return false;
        }
        self.prior = self.last_ack.is_some();
        self.before_report = true;
        self.failures = 0;
        self.limits.retain(|(_, until)| *until > Instant::now());
        self.next = self
            .limits
            .iter()
            .find(|(site, _)| site == &grant.origin)
            .map(|(_, until)| *until);
        self.stage = if self.next.is_some() {
            Stage::Limited
        } else {
            Stage::Checking
        };
        self.grant = Some(grant);
        self.active()
    }

    pub(super) fn halt(&mut self, stage: Stage) -> Option<Arc<Grant>> {
        let grant = self.grant.take()?;
        grant.stop.store(true, Ordering::Release);
        // Release the sleeping worker's key even when the next attempt is hours away.
        if let Some(thread) = grant.scheduler.get() {
            thread.unpark();
        }
        if let Some(r) = self.history.front_mut()
            && r.outcome == Outcome::Pending
        {
            r.outcome = Outcome::Unknown;
        }
        self.stage = stage;
        self.next = None;
        Some(grant)
    }

    pub(super) fn pause(&mut self) -> Option<Arc<Grant>> {
        self.active();
        self.halt(Stage::Paused)
    }

    pub(super) fn clear(&mut self) {
        self.pause();
        *self = Self {
            limits: std::mem::take(&mut self.limits),
            ..Default::default()
        };
    }

    pub(super) fn wait(&mut self) -> Duration {
        let wait = self.next.map_or(Duration::ZERO, |due| {
            due.saturating_duration_since(Instant::now())
        });
        if wait.is_zero() {
            self.stage = Stage::Checking;
            self.before_report = true;
        }
        wait
    }

    pub(super) fn dispatch(&mut self) {
        self.stage = Stage::Sending;
        self.before_report = false;
        self.serial += 1;
        self.history.push_front(Receipt {
            number: self.serial,
            sent: SystemTime::now(),
            outcome: Outcome::Pending,
        });
        self.history.truncate(12);
    }

    pub(super) fn finish(&mut self, result: Result<(), Error>) {
        let Some(grant) = &self.grant else { return };
        let now = Instant::now();
        if !self.before_report
            && let Some(record) = self.history.front_mut()
        {
            record.outcome = match result {
                Ok(()) => {
                    let ack = SystemTime::now();
                    self.last_ack = Some(ack);
                    self.prior = false;
                    Outcome::Confirmed(ack)
                }
                Err(Error::Rejected | Error::Limited(_)) => Outcome::Rejected,
                _ => Outcome::Unknown,
            };
        }
        match result {
            Ok(()) if !self.before_report => {
                self.failures = 0;
                self.stage = Stage::Confirmed;
                self.next = Some(now + Duration::from_secs(u64::from(grant.interval)));
            }
            Err(Error::Conflict | Error::Rejected | Error::Invalid) => {
                self.halt(Stage::Denied);
            }
            Err(Error::Identity) => {
                self.halt(Stage::Blocked("设备信息不可用，请检查后重试"));
            }
            Err(Error::Cancelled) | Ok(()) => {
                self.halt(Stage::Paused);
            }
            Err(error) => {
                let jitter = 0.9 + f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.0 * 0.2;
                let backoff = Duration::from_secs_f64(
                    (f64::from(5 << self.failures.min(6)) * jitter).min(300.0),
                );
                self.failures = self.failures.saturating_add(1);
                let seconds = match error {
                    Error::Limited(s) | Error::Unavailable(s) => s.min(86_400),
                    _ => 0,
                };
                self.stage = Stage::Waiting(match error {
                    Error::Network => "无法连接",
                    Error::Unavailable(_) => "服务暂不可用",
                    _ => "未获有效回执",
                });
                let retry_at = now + backoff.max(Duration::from_secs(seconds));
                if seconds > 0 {
                    self.stage = Stage::Limited;
                    self.limits
                        .retain(|(site, until)| site != &grant.origin && *until > now);
                    self.limits.push_front((grant.origin.clone(), retry_at));
                    self.limits.truncate(16);
                }
                self.next = Some(retry_at);
            }
        }
    }

    pub(super) fn snapshot(&mut self) -> Snapshot {
        let active = self.active();
        let delay = self.next.map_or(Duration::ZERO, |due| {
            due.saturating_duration_since(Instant::now())
        });
        let wait = delay.as_millis().div_ceil(1000);
        let remaining = self.grant.as_ref().and_then(|g| g.remaining());
        let interval = self.grant.as_ref().map_or(10, |g| g.interval);
        let period = remaining.map_or_else(
            || "直到暂停或退出".to_owned(),
            |left| format!("剩余 {} 分钟", left.as_millis().div_ceil(60_000)),
        );
        let retry = || {
            if remaining.is_some_and(|left| left <= delay) {
                "授权将先到期".to_owned()
            } else {
                format!("{wait} 秒后重新验证")
            }
        };
        let (status, detail) = match self.stage {
            Stage::Idle => ("未授权", "仅本机".into()),
            Stage::Checking => ("正在验证", format!("本次状态未发出 · {period}")),
            Stage::Sending => ("等待确认", format!("已交给网络 · {period}")),
            Stage::Confirmed => ("已确认", format!("每 {interval} 秒 · {period}")),
            Stage::Waiting(reason) => (
                reason,
                format!(
                    "{} · {}",
                    if self.before_report {
                        "本次未发送"
                    } else {
                        "结果未知"
                    },
                    retry()
                ),
            ),
            Stage::Limited => ("服务限流", retry()),
            Stage::Paused => ("已暂停", "继续前需重新授权".into()),
            Stage::Expired => ("授权已到期", "继续前需重新授权".into()),
            Stage::Denied => ("设备绑定异常", "请核对设备并重新配对".into()),
            Stage::Storage => ("凭据已变化", "请检查凭据并重启".into()),
            Stage::Profile => ("配置已变化", "请重新打开窗口核对设置后再授权".into()),
            Stage::Blocked(reason) => ("已暂停", reason.into()),
        };
        Snapshot {
            active,
            status,
            detail,
            receipt: self.receipt(active, interval),
        }
    }

    fn receipt(&self, active: bool, interval: u32) -> String {
        let Some(last) = self.history.front() else {
            return "尚无发送记录".into();
        };
        let summary = match last.outcome {
            Outcome::Confirmed(_) => format!("#{} 已确认", last.number),
            Outcome::Pending => format!("#{} 待确认", last.number),
            Outcome::Rejected => format!("#{} 已拒绝", last.number),
            Outcome::Unknown => format!("#{} 结果未知", last.number),
        };
        let Some(ack) = self.last_ack else {
            return format!("{summary} · {}发出", age(last.sent));
        };
        let valid_for =
            Duration::from_millis((u64::from(interval) * 2000 + 8000).clamp(30_000, 299_999));
        let stale = active && !ack.elapsed().is_ok_and(|age| age <= valid_for);
        let label = if self.prior {
            "上轮确认"
        } else if stale {
            "确认已过期"
        } else {
            "最近确认"
        };
        format!("{summary} · {label} {}", age(ack))
    }
}

fn age(time: SystemTime) -> String {
    match time.elapsed().map(|s| s.as_secs()) {
        Err(_) => "时钟异常".into(),
        Ok(0) => "刚刚".into(),
        Ok(s @ 1..60) => format!("{s} 秒前"),
        Ok(s @ 60..3600) => format!("{} 分钟前", s / 60),
        Ok(s) => format!("{} 小时前", s / 3600),
    }
}
