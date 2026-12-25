//! One anonymous, cancellable readiness check for the address being edited.
use crate::{
    desktop_guard,
    protocol::{self, Error},
};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

// The window and the address field are disposable. Keep only anonymous
// Retry-After deadlines across edits, method changes and tray reopenings.
struct Delay {
    site: [u8; 32],
    until: Instant,
    reason: Error,
}

static DELAYS: Mutex<Vec<Delay>> = Mutex::new(Vec::new());

fn cooldown(origin: &str, response: Option<Error>, now: Instant) -> Option<(Instant, Error)> {
    let site: [u8; 32] = Sha256::digest(origin.as_bytes()).into();
    let mut delays = DELAYS.lock().unwrap_or_else(|e| e.into_inner());
    delays.retain(|d| d.until > now);
    if let Some(reason @ (Error::Limited(s) | Error::Unavailable(s))) = response
        && s > 0
    {
        let until = now + Duration::from_secs(s.min(86_400));
        if let Some(entry) = delays.iter_mut().find(|d| d.site == site) {
            if entry.until < until {
                *entry = Delay {
                    site,
                    until,
                    reason,
                };
            }
        } else {
            delays.push(Delay {
                site,
                until,
                reason,
            });
        }
    }
    delays
        .iter()
        .find(|d| d.site == site)
        .map(|d| (d.until, d.reason))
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
pub(super) struct Check {
    pending: Option<Pending>,
    result: Option<Result<Duration, Error>>,
    retry: Option<Instant>,
    countdown: u64,
}

impl Check {
    pub(super) fn for_address(address: &str) -> Self {
        let mut check = Self::default();
        if let Some(origin) = protocol::origin(address) {
            check.restore(&origin);
        }
        check
    }

    fn restore(&mut self, origin: &str) -> bool {
        let now = Instant::now();
        let Some((until, reason)) = cooldown(origin, None, now) else {
            return false;
        };
        self.result = Some(Err(reason));
        self.retry = Some(until);
        self.advance(now);
        true
    }

    pub(super) fn active(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn waiting(&self) -> bool {
        self.countdown > 0
    }

    pub(super) fn begin(&mut self, origin: String, epoch: u64) {
        if self.active() || self.waiting() || self.restore(&origin) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, reply) = mpsc::sync_channel(1);
        let signal = stop.clone();
        if !desktop_guard::watch(&stop, epoch) {
            self.result = Some(Err(Error::Cancelled));
            return;
        }
        self.result = None;
        let worker = thread::Builder::new()
            .name("service-ready".into())
            .spawn(move || {
                let start = Instant::now();
                let answer = protocol::health(&origin, &signal).map(|()| start.elapsed());
                cooldown(&origin, answer.err(), Instant::now());
                let _ = tx.send(answer);
            });
        if worker.is_ok() {
            self.pending = Some(Pending { stop, reply });
        } else {
            self.result = Some(Err(Error::Network));
        }
    }

    pub(super) fn poll(&mut self) -> bool {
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

    pub(super) fn message(&self) -> Option<(String, bool)> {
        if self.active() {
            return Some(("正在测试连接…".into(), false));
        }
        let result = self.result?;
        let mut message = match result {
            Ok(elapsed) => format!("服务器已就绪 · 耗时 {} 毫秒", elapsed.as_millis().max(1)),
            Err(Error::Limited(_)) => "测试过于频繁".into(),
            Err(Error::Unavailable(_)) => "服务器暂不可用".into(),
            Err(Error::Rejected) => "服务器拒绝检查，请核对地址。".into(),
            Err(Error::Network) => "连接失败或超时，请检查网络和服务器地址。".into(),
            Err(Error::Cancelled) => "本次测试已取消。".into(),
            Err(_) => "无法确认服务状态。请核对地址，旧版服务器可直接尝试配对。".into(),
        };
        if self.waiting() {
            message.push_str(&format!("，{} 秒后可重试。", self.countdown));
        }
        Some((message, result.is_err()))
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
    fn editing_an_address_or_leaving_abandons_the_old_answer() {
        let (check, stop, tx) = flight();
        assert!(check.active());
        drop(check);
        assert!(stop.load(Ordering::Acquire));
        assert!(tx.send(Ok(Duration::from_millis(5))).is_err());
    }

    #[test]
    fn changing_methods_editing_or_reopening_cannot_skip_a_server_delay() {
        let now = Instant::now();
        let site = "https://limited.example";
        assert!(cooldown(site, Some(Error::Limited(47)), now).is_some());
        cooldown(site, Some(Error::Unavailable(3)), now);
        let mut check = Check::for_address("https://Limited.example:443/");
        assert!(check.waiting());
        assert!(matches!(check.result, Some(Err(Error::Limited(47)))));
        check.begin(site.to_owned(), 0);
        assert!(!check.active());
        assert!(!Check::for_address("https://elsewhere.example").waiting());
        assert!(cooldown(site, None, now + Duration::from_secs(47)).is_none());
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
