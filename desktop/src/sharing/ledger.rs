use super::{
    Duration, Error, Grant, HistoryItem, ImageStatus, Inclusion, Instant, Ordering, Scope,
    Snapshot, SystemTime,
};
use crate::privacy::{AppMode, Withdrawal};
#[cfg(windows)]
use crate::resident::notifications::{self, Notice};
use std::{collections::VecDeque, sync::Arc};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Idle,
    Checking,
    Sending,
    Confirmed,
    Single(&'static str),
    Reduced,
    ScopeFailure,
    Waiting(&'static str),
    Limited,
    Paused,
    Expired,
    Denied,
    Storage,
    Profile,
    Legacy(super::Conflict),
    Blocked(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Pending,
    Confirmed(SystemTime),
    Rejected,
    Unknown,
}

// Only booleans, a static omission reason and an image outcome survive dispatch.
struct Receipt {
    number: u64,
    sent: SystemTime,
    outcome: Outcome,
    included: Inclusion,
    image: ImageStatus,
}

#[derive(Default)]
pub(super) struct Ledger {
    grant: Option<Arc<Grant>>,
    pub(super) narrowing: Option<super::withdrawal::Batch>,
    pub(super) scope_unconfirmed: bool,
    pub(super) manual_ticket: Option<crate::vault::startup::Ticket>,
    checked_device: Option<i32>,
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
        self.expire_narrowing();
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

    // An old worker may still be unwinding an HTTP call. Only the exact
    // current grant may establish the target, even after a scope change.
    pub(super) fn accept_device(&mut self, grant: &Arc<Grant>, device_id: i32) -> bool {
        if !self.current(grant) {
            return false;
        }
        if *self.checked_device.get_or_insert(device_id) == device_id {
            return true;
        }
        self.halt(Stage::Blocked("设备已变化，本次未发送。请重新核对设备。"));
        false
    }

    pub(super) fn cancel_unstarted(&mut self) {
        if self.grant.as_ref().is_some_and(|g| g.first_automatic()) {
            self.halt(Stage::Blocked("窗口已切换。本次未启动上报。"));
        }
    }

    pub(super) fn start_issue(&self) -> Option<&'static str> {
        if self.grant.is_none() && self.narrowing.is_some() {
            return Some("正在更新下次启动的上报范围。请稍后再试。");
        }
        match self.stage {
            Stage::Denied => Some("设备验证未通过。请核对绑定，移除本机配对后重新连接。"),
            Stage::Storage => Some("本机凭据有变化。请退出并重开程序，核对设备后再上报。"),
            _ => None,
        }
    }

    pub(super) fn cooldown(&self, origin: &str) -> bool {
        crate::protocol::pairing_delay(false).seconds(origin) > 0
            || self
                .limits
                .iter()
                .any(|(site, until)| site == origin && *until > Instant::now())
    }

    pub(super) fn cleared_startup(&mut self) {
        self.scope_unconfirmed = false;
        if self.stage == Stage::ScopeFailure {
            self.stage = Stage::Paused;
        }
    }

    pub(super) fn begin(&mut self, grant: Arc<Grant>) -> bool {
        if self.active()
            || self.start_issue().is_some()
            || (grant.single.is_some() && self.cooldown(&grant.origin))
        {
            return false;
        }
        self.manual_ticket = None;
        self.prior = self.last_ack.is_some();
        self.before_report = true;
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
        self.checked_device = None;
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
        #[cfg(windows)]
        if grant.single.is_none()
            && let Some(notice) = match stage {
                Stage::Paused => Some(Notice::Paused),
                Stage::Expired => Some(Notice::Expired),
                Stage::Denied => Some(Notice::Denied),
                Stage::Legacy(_)
                | Stage::Blocked(_)
                | Stage::Profile
                | Stage::Storage
                | Stage::ScopeFailure => Some(Notice::Interrupted),
                _ => None,
            }
        {
            notifications::service(notice, grant.epoch);
        }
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

    pub(super) fn retrying(&self) -> bool {
        self.failures > 0
    }

    /// A click only advances the next validation. The scheduler still owns
    /// preflight and the fresh base-only report after a failed attempt.
    pub(super) fn retry(&mut self, id: uuid::Uuid) -> bool {
        if !self.active() || self.narrowing.is_some() || !matches!(self.stage, Stage::Waiting(_)) {
            return false;
        }
        let Some(grant) = self
            .grant
            .as_ref()
            .filter(|g| g.id == id && g.single.is_none())
        else {
            return false;
        };
        self.next = None;
        self.stage = Stage::Checking;
        self.before_report = true;
        if let Some(thread) = grant.scheduler.get() {
            thread.unpark();
        }
        true
    }

    /// Narrow in place from the user's perspective, but retire the entire old
    /// worker. Only the reduced worker can own subsequent receipts. The original
    /// lifetime, retry count, source limit and authorization id survive.
    pub(super) fn narrow(&mut self, id: uuid::Uuid, remove: Withdrawal) -> Option<Arc<Grant>> {
        if !self.active() {
            return None;
        }
        let old = self.grant.as_ref()?;
        if old.id != id || old.single.is_some() {
            return None;
        }
        let scope = old.scope.without(remove);
        if scope == old.scope {
            return None;
        }
        let next = Arc::new(Grant {
            scope,
            // A narrowed grant shares the original timer, including any
            // ongoing capture. Removing screenshots severs that link.
            screen_timer: old.screen_timer.clone().filter(|_| scope.screen),
            single: None,
            startup: old.startup.clone(),
            dispatched: old.dispatched.load(Ordering::Acquire).into(),
            id,
            origin: old.origin.clone(),
            key: old.key.clone(),
            vault: old.vault.clone(),
            epoch: old.epoch,
            stop: Default::default(),
            scheduler: Default::default(),
            start: old.start,
            wall: old.wall,
            limit: old.limit,
            interval: old.interval,
            rules: old.rules.clone(),
            read_profile: old.read_profile.clone(),
            desktop: old.desktop,
        });
        let due = self.next;
        // Narrowing a grant must not remove a valid manual retry or
        // reclassify an already dispatched report as unsent.
        let stage = match self.stage {
            Stage::Waiting(_) | Stage::Limited => self.stage,
            _ => Stage::Reduced,
        };
        let checked_device = self.checked_device;
        self.halt(stage);
        self.checked_device = checked_device;
        if !matches!(stage, Stage::Waiting(_)) {
            self.before_report = true;
        }
        // An idle worker keeps its original cadence (including Retry-After).
        // A cancelled in-flight cycle is never replayed immediately.
        let now = Instant::now();
        self.next = Some(
            due.filter(|t| *t > now)
                .unwrap_or_else(|| now + Duration::from_secs(u64::from(next.interval))),
        );
        self.grant = Some(next.clone());
        self.active().then_some(next)
    }

    pub(super) fn dispatch(&mut self, included: Inclusion) {
        if let Some(grant) = &self.grant {
            #[cfg(windows)]
            if grant.single.is_none() && !grant.dispatched.load(Ordering::Acquire) {
                notifications::service(Notice::Started, grant.epoch);
            }
            grant.dispatched.store(true, Ordering::Release);
        }
        self.stage = Stage::Sending;
        self.before_report = false;
        self.serial += 1;
        self.history.push_front(Receipt {
            number: self.serial,
            sent: SystemTime::now(),
            outcome: Outcome::Pending,
            included,
            image: if included.screen {
                ImageStatus::Unknown
            } else {
                ImageStatus::None
            },
        });
        self.history.truncate(12);
    }

    pub(super) fn finish(&mut self, result: Result<ImageStatus, Error>) {
        let Some(grant) = &self.grant else { return };
        let now = Instant::now();
        if !self.before_report
            && let Some(record) = self.history.front_mut()
        {
            record.outcome = match result {
                Ok(image) => {
                    if record.included.screen && image != ImageStatus::None {
                        record.image = image;
                    }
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
            Ok(_) if !self.before_report => {
                self.failures = 0;
                self.stage = Stage::Confirmed;
                self.next = Some(now + Duration::from_secs(u64::from(grant.interval)));
            }
            Err(Error::Conflict | Error::Rejected | Error::Invalid) => {
                self.halt(Stage::Denied);
            }
            Err(Error::Unconfirmed) if grant.single.is_none() => {
                self.halt(Stage::Blocked(
                    if self.before_report && grant.startup.is_some() {
                        "未能确认启动时的配对设备。本次未发送，请核对设备。"
                    } else if self.before_report {
                        "本次未发送。请检查服务器地址和配对设备。"
                    } else {
                        "未收到此设备的有效回执，已暂停上报。请核对设备。"
                    },
                ));
            }
            Err(Error::Identity) => {
                self.halt(Stage::Blocked("设备信息不可用，请检查后重试"));
            }
            Err(Error::Cancelled) | Ok(_) => {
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
                if seconds > 0 || matches!(error, Error::Limited(_)) {
                    self.stage = Stage::Limited;
                    #[cfg(windows)]
                    if grant.single.is_none() && matches!(error, Error::Limited(_)) {
                        notifications::service(Notice::Limited, grant.epoch);
                    }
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
                if wait < 60 {
                    format!("{wait} 秒后重新验证")
                } else {
                    let moment = clock(SystemTime::now() + delay, true);
                    format!("{moment} 重新验证 · 还需 {wait} 秒")
                }
            }
        };
        let once = self
            .grant
            .as_ref()
            .is_some_and(|grant| grant.single.is_some());
        let (status, detail) = match self.stage {
            _ if active && self.narrowing.is_some() => {
                ("正在更新上报范围", format!("确认前暂停发送 · {period}"))
            }
            Stage::Checking if once => ("正在验证", "清晰截图尚未发出".into()),
            Stage::Sending if once => ("等待确认", "清晰截图 · 仅发送这一次".into()),
            Stage::Idle => ("未授权", "仅本机".into()),
            Stage::Checking => ("正在验证", format!("本次状态未发出 · {period}")),
            Stage::Sending => ("等待确认", format!("已交给网络 · {period}")),
            Stage::Reduced => ("范围已缩小", format!("下次按新范围发送 · {period}")),
            Stage::Single(detail) => ("单次发送已结束", detail.into()),
            Stage::Confirmed => ("状态已确认", format!("每 {interval} 秒 · {period}")),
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
            Stage::ScopeFailure => (
                "已暂停",
                "未能确认下次启动的上报范围。请核对并关闭启动上报。".into(),
            ),
            Stage::Paused => ("已暂停", "继续前需重新授权".into()),
            Stage::Expired => ("授权已到期", "继续前需重新授权".into()),
            Stage::Denied => ("设备绑定异常", "请核对设备并重新配对".into()),
            Stage::Storage => ("凭据已变化", "请检查凭据并重启".into()),
            Stage::Profile => ("配置已变化", "请重新打开窗口核对设置后再授权".into()),
            Stage::Legacy(reason) => (
                "已暂停",
                match reason {
                    super::Conflict::Running => "先退出旧版或活动代理",
                    super::Conflict::Configured => "先关闭旧版启动项",
                    _ => "无法排除旧版冲突",
                }
                .into(),
            ),
            Stage::Blocked(reason) => ("已暂停", reason.into()),
        };
        let history: Vec<_> = self.history.iter().map(Receipt::display).collect();
        Snapshot {
            legacy_block: match self.stage {
                Stage::Legacy(reason) => Some(reason),
                _ => None,
            },
            has_session: !matches!(self.stage, Stage::Idle),
            active,
            start_issue: self.start_issue(),
            can_retry: active
                && self.narrowing.is_none()
                && matches!(self.stage, Stage::Waiting(_)),
            spoken_status: self.spoken_status(active, once),
            status,
            detail,
            receipt: self.receipt(active, interval),
            grant_id: self.grant.as_ref().map_or(uuid::Uuid::nil(), |g| g.id),
            screen_interval: self.grant.as_ref().and_then(|g| g.screen_interval()),
            scope: self.grant.as_ref().map_or(Scope::default(), |g| g.scope),
            delivery: history
                .first()
                .map(|item| format!("最近一次上报内容 · {}", item.detail))
                .unwrap_or_default(),
            history,
        }
    }

    fn spoken_status(&self, active: bool, once: bool) -> &'static str {
        match self.stage {
            Stage::Idle => "",
            _ if active && self.narrowing.is_some() => "正在更新上报范围，确认前暂停发送。",
            Stage::Checking | Stage::Sending if once => "正在处理单次截图发送。",
            Stage::Single(_) => "单次发送已结束，请核对结果。",
            Stage::Reduced => "已缩小上报范围，其他内容继续上报。",
            Stage::Limited => "服务限流，稍后重试。",
            Stage::Waiting(_) => "上报遇到问题，正在等待重试。",
            Stage::Checking | Stage::Sending if self.failures > 0 => "上报遇到问题，正在等待重试。",
            Stage::Checking if self.last_ack.is_none() || self.prior => {
                "正在核对设备，本次尚未发送。"
            }
            Stage::Sending if self.last_ack.is_none() || self.prior => {
                "已开始上报，等待服务器确认。"
            }
            Stage::Checking | Stage::Sending | Stage::Confirmed => "服务器已确认上报。",
            Stage::Paused => "已暂停上报。继续前需重新授权。",
            Stage::Expired => "授权已到期，已停止上报。",
            Stage::ScopeFailure => "已暂停上报，请核对下次启动的上报范围。",
            Stage::Denied | Stage::Storage => "已停止上报，请重新核对设备绑定。",
            Stage::Profile => "配置已变化，已暂停上报。请重新打开窗口核对设置。",
            Stage::Legacy(_) => "已暂停上报，请核对旧版客户端是否仍在运行。",
            Stage::Blocked(_) => "已暂停上报。请在上报与隐私中查看原因。",
        }
    }

    fn receipt(&self, active: bool, interval: u32) -> String {
        let Some(last) = self.history.front() else {
            return "尚无发送记录".into();
        };
        let summary = match last.outcome {
            Outcome::Confirmed(_) => format!(
                "#{} 状态已确认{}",
                last.number,
                match last.image {
                    ImageStatus::None => "",
                    ImageStatus::Stored => " · 图已存",
                    ImageStatus::Failed => " · 图失败",
                    ImageStatus::Unknown => " · 图未知",
                }
            ),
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

// Calendar labels are for display only. Deadlines and cooldowns use Instant.
// Resolve the offset at the event, including reports across a DST change.
fn clock(at: SystemTime, date: bool) -> String {
    let utc = time::OffsetDateTime::from(at);
    let (local, zone) = match time::UtcOffset::local_offset_at(utc) {
        Ok(offset) => (utc.to_offset(offset), ""),
        Err(_) => (utc, " UTC"),
    };
    let calendar = if date {
        format!("{:02}/{:02} ", u8::from(local.month()), local.day())
    } else {
        String::new()
    };
    let (h, m, s) = local.to_hms();
    format!("{calendar}{h:02}:{m:02}:{s:02}{zone}")
}

impl Receipt {
    fn display(&self) -> HistoryItem {
        let mut timing = format!("{} 发出", clock(self.sent, false));
        let outcome = match self.outcome {
            Outcome::Pending => "待确认",
            Outcome::Confirmed(at) => {
                timing.push_str(&format!(" · {} 确认", clock(at, false)));
                "状态已确认"
            }
            Outcome::Rejected => "已拒绝",
            Outcome::Unknown => "结果未知",
        };
        HistoryItem {
            heading: format!("#{} · {outcome}", self.number),
            timing,
            detail: self.delivery(),
        }
    }

    fn delivery(&self) -> String {
        let mut fields = vec!["状态"];
        match self.included.app {
            AppMode::Off => (),
            AppMode::Name => fields.push("程序名"),
            AppMode::WithTitle => fields.push("标题和程序名"),
        }
        if self.included.screen {
            fields.push(if self.included.clear {
                "清晰截图（仅一次）"
            } else {
                "截图"
            });
        }
        let mut details = fields.join("、");
        match (self.included.app_reason, self.included.screen_reason) {
            (Some(t), Some(s)) if t == s => details.push_str(&format!(" · {t}")),
            (app, screen) => {
                if let Some(reason) = app {
                    details.push_str(&format!(" · 应用跳过（{reason}）"));
                }
                if let Some(reason) = screen {
                    details.push_str(&format!(" · 截图跳过（{reason}）"));
                }
            }
        }
        details.push_str(match self.image {
            ImageStatus::None => "",
            ImageStatus::Unknown => " · 图像结果未知",
            ImageStatus::Failed => " · 图像处理失败",
            ImageStatus::Stored => " · 图像已确认存储",
        });
        details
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
