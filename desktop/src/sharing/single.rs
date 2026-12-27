//! One explicit action, no scheduler and no lifecycle request. The same
//! ledger enforces exclusion of other grants and remembers service limits.
use super::*;
use crate::privacy::manual::ApprovedPng;

const CANCELLED: &str = "发送已停止。如图片已发出，服务器仍可能保留。";
const CHECK: &str = "请先核对设备配对和本机设置，再重新截图。";

pub(crate) struct Request {
    pub recipient: uuid::Uuid,
    pub epoch: u64,
    pub window: guard::Foreground,
    pub image: ApprovedPng,
    pub at: Instant,
    pub wall: SystemTime,
}

pub(crate) struct Transfer {
    receiver: mpsc::Receiver<Feedback>,
    stop: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
pub(crate) struct Feedback {
    pub stored: bool,
    pub message: &'static str,
}

impl Transfer {
    pub fn poll(&self) -> Option<Feedback> {
        match self.receiver.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Feedback::warning(CANCELLED)),
        }
    }
}

fn refresh_tray() {
    #[cfg(all(windows, not(test)))]
    crate::resident::tray_changed();
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if !self.stop.swap(true, Ordering::AcqRel) {
            refresh_tray();
        }
    }
}

impl Sharing {
    pub fn send_screenshot(
        &mut self,
        request: Request,
        origin: &str,
        key: &str,
        vault: Arc<Mutex<Vault>>,
        profile: &Profile,
    ) -> Result<Transfer, &'static str> {
        let Request {
            window,
            epoch,
            image,
            at,
            wall,
            ..
        } = request;
        if self.active()
            || !privacy::manual::trigger::preview_allowed(window)
            || guard::generation() != epoch
            || !protocol::valid_key(key)
            || protocol::origin(origin).as_deref() != Some(origin)
            || profile.rules_pending()
            || !profile.ready_to_share()
        {
            return Err(CHECK);
        }
        let read_profile = profile.share_reader().ok_or(CHECK)?;
        let stop = Arc::new(AtomicBool::new(false));
        let grant = Arc::new(Grant {
            id: uuid::Uuid::new_v4(),
            origin: origin.to_owned(),
            key: Zeroizing::new(key.to_owned()),
            vault,
            epoch,
            stop: stop.clone(),
            start: at,
            wall,
            single: Some(window),
            startup: None,
            dispatched: AtomicBool::new(false),
            limit: Some(Duration::from_secs(22)),
            scope: Scope {
                screen: true,
                ..Default::default()
            },
            screen_timer: None,
            scheduler: Default::default(),
            interval: profile.interval,
            rules: profile.rules.clone(),
            read_profile: Arc::new(read_profile),
            desktop,
        });
        if !privacy::manual::trigger::preview_allowed(window) || !guard::watch(&stop, epoch) {
            return Err(CHECK);
        }
        let state = self.state.clone();
        {
            let mut data = lock(&state);
            if data.cooldown(origin) {
                return Err("服务器暂时限制了上报，图片未发出。请稍后重新截图。");
            }
            if !data.begin(grant.clone()) {
                return Err(data
                    .start_issue()
                    .unwrap_or("暂时无法发送，请稍后重新截图。"));
            }
        }
        #[cfg(windows)]
        if let Ok(mut slot) = TRAY.lock() {
            *slot = Arc::downgrade(&grant);
        } else {
            self.pause();
            return Err(CHECK);
        }
        // A transfer can begin and end between two regular tray ticks.
        // Publish the label after releasing TRAY, and refresh again when
        // the transfer ends, even if the review window has been closed.
        refresh_tray();
        let (tx, receiver) = mpsc::sync_channel(1);
        if thread::Builder::new()
            .name("single-picture".into())
            .spawn(move || {
                let reply = send(&state, &grant, image);
                refresh_tray();
                let _ = tx.send(reply);
            })
            .is_err()
        {
            self.pause();
            refresh_tray();
            return Err("无法开始发送，请稍后重试。");
        }
        Ok(Transfer { stop, receiver })
    }
}

impl Feedback {
    fn warning(message: &'static str) -> Self {
        Self {
            stored: false,
            message,
        }
    }
    fn classify(dispatched: bool, result: Result<ImageStatus, Error>) -> Self {
        if !dispatched {
            return Self::warning(match result {
                Err(Error::Limited(_)) => "操作过于频繁，图片未发出。请稍后再试。",
                Err(Error::Conflict | Error::Rejected | Error::Unconfirmed) => {
                    "未确认设备绑定，图片未发出。请核对服务器，必要时用账号登录并配对。"
                }
                Err(Error::Network | Error::Unavailable(_)) => {
                    "无法连接服务器，图片未发出。请检查网络。"
                }
                _ => "未能完成发送前检查，图片未发出。",
            });
        }
        match result {
            Ok(ImageStatus::Stored) => Self {
                stored: true,
                message: "服务器已确认设备状态和截图存储。",
            },
            Ok(ImageStatus::Failed) => {
                Self::warning("设备状态已确认，服务器处理截图时出错。图片可能已保存。")
            }
            Ok(ImageStatus::None | ImageStatus::Unknown) => {
                Self::warning("设备状态已确认，未收到截图存储确认。请在服务器上核对。")
            }
            Err(Error::Limited(_)) => {
                Self::warning("服务器暂时限制上报，未自动重试。已发出的图片仍可能送达。")
            }
            Err(Error::Rejected) => Self::warning("服务器拒绝了上报。请核对设备配对，未自动重试。"),
            _ => Self::warning("未收到完整确认。图片可能已发出，未自动重试。"),
        }
    }
}

fn send(state: &Mutex<Ledger>, grant: &Arc<Grant>, image: ApprovedPng) -> Feedback {
    let checked = || allowed(state, grant, None);
    let mut dispatched = false;
    if !checked() {
        return Feedback::warning(CANCELLED);
    }
    let result = protocol::bound::validate(&grant.origin, &grant.key, &grant.stop, checked)
        .and_then(|device_id| {
            if !checked() {
                return Err(Error::Cancelled);
            }
            let base = basic()?;
            let sampled = Instant::now();
            protocol::report_once(
                &grant.origin,
                &grant.key,
                device_id,
                base,
                image,
                &grant.stop,
                || {
                    let inclusion = Inclusion {
                        screen: true,
                        clear: true,
                        ..Default::default()
                    };
                    dispatched = allowed(state, grant, Some((inclusion, sampled)));
                    dispatched
                },
            )
        });
    if !checked() {
        return Feedback::warning(CANCELLED);
    }
    let mut data = lock(state);
    if !data.current(grant) {
        return Feedback::warning(CANCELLED);
    }
    let feedback = Feedback::classify(dispatched, result);
    data.finish(result);
    data.halt(Stage::Single(feedback.message));
    feedback
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_separate_positive_receipts_mean_the_image_is_stored() {
        for reply in [
            Ok(ImageStatus::None),
            Ok(ImageStatus::Failed),
            Ok(ImageStatus::Unknown),
            Err(Error::Unconfirmed),
            Err(Error::Limited(10)),
            Err(Error::Network),
        ] {
            assert!(!Feedback::classify(true, reply).stored);
        }
        assert!(Feedback::classify(true, Ok(ImageStatus::Stored)).stored);
        assert!(!Feedback::classify(false, Ok(ImageStatus::Stored)).stored);
    }
}
