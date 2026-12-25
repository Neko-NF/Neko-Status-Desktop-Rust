//! Anonymous, cancellable readiness checks. Results belong to either one
//! editable address or exactly one paired device on this desktop.
use crate::{
    desktop_guard,
    protocol::{self, Error, READINESS},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) struct Paired {
    device: uuid::Uuid,
    origin: String,
    epoch: u64,
    pub(super) check: Check,
}

impl Paired {
    pub(super) fn new((device, origin): (uuid::Uuid, &str), epoch: u64) -> Self {
        Self {
            device,
            origin: origin.to_owned(),
            epoch,
            check: Check::for_address(origin),
        }
    }

    pub(super) fn matches(&self, recipient: Option<(uuid::Uuid, &str)>, epoch: u64) -> bool {
        epoch == self.epoch && recipient == Some((self.device, self.origin.as_str()))
    }

    pub(super) fn running(&self) -> bool {
        self.check.active() || self.check.waiting()
    }
}

struct Pending {
    stop: Arc<AtomicBool>,
    reply: mpsc::Receiver<Result<Duration, Error>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct Check {
    pending: Option<Pending>,
    result: Option<Result<Duration, Error>>,
    retry: Option<Instant>,
    countdown: u64,
}

impl Check {
    pub(crate) fn for_address(address: &str) -> Self {
        let mut check = Self::default();
        if let Some(origin) = protocol::origin(address) {
            check.restore(&origin);
        }
        check
    }

    fn restore(&mut self, origin: &str) -> bool {
        let now = Instant::now();
        let Some((until, reason)) = READINESS.update(origin, None, now) else {
            return false;
        };
        self.result = Some(Err(reason));
        self.retry = Some(until);
        self.advance(now);
        true
    }

    pub(crate) fn active(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn waiting(&self) -> bool {
        self.countdown > 0
    }

    pub(crate) fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.result = Some(Err(Error::Cancelled));
        }
    }

    pub(crate) fn begin(&mut self, origin: String, epoch: u64, window: desktop_guard::Foreground) {
        if self.active() || self.waiting() || self.restore(&origin) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, reply) = mpsc::sync_channel(1);
        let signal = stop.clone();
        if !window.valid() || !desktop_guard::watch_probe(&stop, epoch) {
            self.result = Some(Err(Error::Cancelled));
            return;
        }
        self.result = None;
        let worker = thread::Builder::new()
            .name("service-ready".into())
            .spawn(move || {
                let start = Instant::now();
                let answer = protocol::health(&origin, &signal, || {
                    epoch == desktop_guard::generation() && window.valid()
                })
                .map(|()| start.elapsed());
                let _ = tx.send(answer);
            });
        if worker.is_ok() {
            self.pending = Some(Pending { stop, reply });
        } else {
            self.result = Some(Err(Error::Network));
        }
    }

    pub(crate) fn poll(&mut self) -> bool {
        self.advance(Instant::now())
    }

    fn advance(&mut self, now: Instant) -> bool {
        if let Some(due) = self.retry {
            let left = due.saturating_duration_since(now).as_secs_f64().ceil() as u64;
            if left == 0 {
                self.retry = None;
            }
            if left != self.countdown {
                self.countdown = left;
                return true;
            }
        }
        let Some(pending) = self.pending.as_ref() else {
            return false;
        };
        if pending.stop.load(Ordering::Acquire) {
            self.cancel();
            return true;
        }
        let answer = match pending.reply.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Unconfirmed),
        };
        self.pending = None;
        if let Err(Error::Limited(secs) | Error::Unavailable(secs)) = answer
            && secs != 0
        {
            self.countdown = secs.min(86400);
            self.retry = Some(now + Duration::from_secs(self.countdown));
        }
        self.result = Some(answer);
        true
    }

    pub(crate) fn diagnostic(&self) -> (&'static str, Option<String>, bool) {
        let status = match self.result {
            _ if self.active() => return ("正在测试", None, false),
            Some(Ok(elapsed)) => {
                return (
                    "上次已就绪",
                    Some(format!("上次测试耗时 {} 毫秒", elapsed.as_millis().max(1))),
                    false,
                );
            }
            Some(Err(Error::Cancelled)) => return ("已取消", None, false),
            Some(Err(Error::Limited(_))) => "测试受限",
            Some(Err(Error::Unavailable(_))) => "暂不可用",
            Some(Err(Error::Network)) => "连接失败",
            Some(Err(Error::Rejected)) => "检查被拒绝",
            Some(Err(_)) => "无法确认",
            None => return ("未测试", None, false),
        };
        (status, self.message().map(|(detail, _)| detail), true)
    }

    pub(crate) fn message(&self) -> Option<(String, bool)> {
        if self.active() {
            return Some(("正在测试连接…".into(), false));
        }
        let result = self.result?;
        let mut message = match result {
            Ok(elapsed) => format!(
                "上次测试 · 服务器已就绪 · 耗时 {} 毫秒",
                elapsed.as_millis().max(1)
            ),
            Err(Error::Limited(_)) => "测试过于频繁".into(),
            Err(Error::Unavailable(_)) => "服务器暂不可用".into(),
            Err(Error::Rejected) => "服务器拒绝检查，请核对地址。".into(),
            Err(Error::Network) => "连接失败或超时，请检查网络和服务器地址。".into(),
            Err(Error::Cancelled) => "本次测试已取消。".into(),
            Err(_) => "无法确认服务器是否就绪。请核对地址和服务器版本。".into(),
        };
        if self.waiting() {
            message.push_str(&format!("，{} 秒后可重试。", self.countdown));
        }
        Some((message, result.is_err() && result != Err(Error::Cancelled)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flight() -> (
        Check,
        Arc<AtomicBool>,
        mpsc::SyncSender<Result<Duration, Error>>,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, reply) = mpsc::sync_channel(1);
        let check = Check {
            pending: Some(Pending {
                stop: stop.clone(),
                reply,
            }),
            ..Default::default()
        };
        (check, stop, tx)
    }

    #[test]
    fn diagnostics_distinguish_anonymous_readiness_from_unchecked_or_cancelled() {
        assert_eq!(Check::default().diagnostic(), ("未测试", None, false));
        let (mut check, _, tx) = flight();
        assert_eq!(check.diagnostic(), ("正在测试", None, false));
        tx.send(Ok(Duration::from_millis(9))).unwrap();
        assert!(check.poll());
        assert_eq!(check.diagnostic().0, "上次已就绪");
        let (mut check, _, _) = flight();
        check.cancel();
        assert_eq!(check.diagnostic(), ("已取消", None, false));
        let (mut check, _, tx) = flight();
        tx.send(Err(Error::Unconfirmed)).unwrap();
        assert!(check.poll());
        assert_eq!(check.diagnostic().0, "无法确认");
        assert!(check.diagnostic().2);
    }

    #[test]
    fn editing_an_address_or_leaving_abandons_the_old_answer() {
        let (check, stop, tx) = flight();
        assert!(check.active());
        drop(check);
        assert!(stop.load(Ordering::Acquire));
        assert!(tx.send(Ok(Duration::from_millis(5))).is_err());
    }

    #[test]
    fn same_site_with_a_new_pairing_or_epoch_does_not_inherit_a_result() {
        let device = uuid::Uuid::new_v4();
        let site = "https://paired.example";
        let check = Paired::new((device, site), 12);
        assert!(check.matches(Some((device, site)), 12));
        assert!(!check.matches(None, 12));
        assert!(!check.matches(Some((device, site)), 13));
        assert!(!check.matches(Some((uuid::Uuid::new_v4(), site)), 12));
        assert!(!check.matches(Some((device, "https://other.example")), 12));
    }

    #[test]
    fn cancellation_takes_precedence_over_a_queued_reply() {
        for from_shell in [true, false] {
            let (mut check, stop, tx) = flight();
            tx.send(Ok(Duration::from_millis(6))).unwrap();
            if from_shell {
                stop.store(true, Ordering::Release);
                assert!(check.poll());
            } else {
                check.cancel();
                assert!(!check.poll());
            }
            assert!(stop.load(Ordering::Acquire));
            assert_eq!(check.result, Some(Err(Error::Cancelled)));
            assert!(!check.active());
        }
    }

    #[test]
    fn changing_methods_editing_or_reopening_cannot_skip_a_server_delay() {
        let now = Instant::now();
        let site = "https://limited.example";
        assert!(
            READINESS
                .update(site, Some(Error::Limited(47)), now)
                .is_some()
        );
        READINESS.update(site, Some(Error::Unavailable(3)), now);
        let mut check = Check::for_address("https://Limited.example:443/");
        assert!(check.waiting());
        assert!(matches!(check.result, Some(Err(Error::Limited(47)))));
        check.begin(site.to_owned(), 0, desktop_guard::Foreground::fixture());
        assert!(!check.active());
        assert!(!Check::for_address("https://elsewhere.example").waiting());
        assert!(
            READINESS
                .update(site, None, now + Duration::from_secs(47))
                .is_none()
        );
    }

    #[test]
    fn retry_after_bounds_manual_retry_and_never_replays_a_probe() {
        let (mut check, _, tx) = flight();
        let now = Instant::now();
        tx.send(Err(Error::Unavailable(5))).unwrap();
        assert!(check.advance(now));
        assert!(check.waiting() && check.message().unwrap().1);
        assert!(check.advance(now + Duration::from_millis(4999)));
        assert_eq!(check.countdown, 1);
        assert!(check.advance(now + Duration::from_secs(5)));
        assert!(!check.waiting() && !check.active());
    }
}
