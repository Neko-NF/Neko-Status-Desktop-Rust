//! The cold open has no write, launch or network capability. It publishes
//! only to the host which started it. Retrying never requests a countdown.
use super::*;
use crate::vault::startup::Error as Storage;
use automatic::{CHANGED, ColdStart};

const TIMEOUT: Duration = Duration::from_secs(8);
const UNAVAILABLE: &str = "配对读取失败，请核对当前账户";
const BUSY: &str = "仍在读取配对，请稍后重试";
const CANCELLED: &str = "已取消读取，本次不自动上报";
const EXPIRED: &str = "配对核对超时或桌面已切换";

static READING: AtomicBool = AtomicBool::new(false);

struct Reader;
impl Drop for Reader {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

pub(super) struct Opening {
    reply: Receiver<Result<Opened, &'static str>>,
    stopped: Arc<AtomicBool>,
    epoch: u64,
    started: Instant,
    wall: SystemTime,
    launch: bool,
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

pub(super) fn timely(epoch: u64, started: Instant, wall: SystemTime) -> bool {
    let elapsed = started.elapsed();
    epoch == guard::generation()
        && elapsed < TIMEOUT
        && wall
            .elapsed()
            .is_ok_and(|age| age < TIMEOUT && age.abs_diff(elapsed) <= Duration::from_millis(500))
}

struct Opened {
    vault: Vault,
    identity: Option<Identity>,
    state: State,
    cold: Option<Result<ColdStart, &'static str>>,
}

impl Opened {
    fn read(
        (vault, load): (Vault, Load),
        epoch: u64,
        started: Instant,
        wall: SystemTime,
        current: impl Fn() -> bool,
    ) -> Result<Self, &'static str> {
        // Put the secret under Zeroizing even if the host cancelled during open.
        let (identity, state) = Device::identity_from(load);
        if !current() {
            return Err(EXPIRED);
        }
        if vault.unavailable() {
            return Err(UNAVAILABLE);
        }
        // A missing device can still have an orphaned startup choice.
        let cold = if state != State::Locked {
            let read_error = |error| match error {
                Storage::Changed => CHANGED,
                _ => "无法读取启动上报设置。请重新读取，或清除本机启动授权。",
            };
            let read = || {
                let Some(ticket) = vault.startup().map_err(read_error)? else {
                    return Ok(None);
                };
                if identity.is_none()
                    || !current()
                    || vault.startup().map_err(read_error)?.as_ref() != Some(&ticket)
                {
                    return Err(CHANGED);
                }
                Ok(Some(ColdStart {
                    eligible: false,
                    ticket,
                    epoch,
                    created: started,
                    wall,
                }))
            };
            read().transpose()
        } else {
            None
        };
        if !current() {
            return Err(EXPIRED);
        }
        Ok(Self {
            vault,
            identity,
            state,
            cold,
        })
    }
}

impl Opening {
    fn start(launch: bool) -> Result<Self, &'static str> {
        if READING.swap(true, Ordering::AcqRel) {
            return Err(BUSY);
        }
        let reader = Reader;
        let (sender, reply) = mpsc::sync_channel(1);
        let epoch = guard::generation();
        let started = Instant::now();
        let wall = SystemTime::now();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        std::thread::Builder::new()
            .name("open-pairing".into())
            .spawn(move || {
                let current = || !stop.load(Ordering::Acquire) && timely(epoch, started, wall);
                if !current() {
                    return;
                }
                let result = Opened::read(Vault::open(), epoch, started, wall, current);
                drop(reader);
                let _ = sender.send(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            reply,
            stopped,
            epoch,
            started,
            wall,
            launch,
        })
    }
}

impl Device {
    pub fn awaiting_pairing(&self) -> bool {
        matches!(self.state, State::Reading | State::ReadFailed(_))
    }

    pub(super) fn begin_restore(&mut self, launch: bool) {
        match Opening::start(launch) {
            Ok(pending) => {
                self.opening = Some(pending);
                self.state = State::Reading;
            }
            Err(message) => self.state = State::ReadFailed(message),
        }
    }

    pub fn retry_restore(&mut self) {
        if matches!(self.state, State::ReadFailed(_)) {
            self.begin_restore(false);
        }
    }

    pub fn skip_launch(&mut self) {
        if let Some(read) = &mut self.opening {
            read.launch = false;
        }
        if let Some(Ok(cold)) = &mut self.cold_start {
            cold.eligible = false;
        }
    }

    pub fn cancel_restore(&mut self) {
        if self.opening.take().is_some() {
            self.state = State::ReadFailed(CANCELLED);
        }
    }

    // Only an untouched, successful cold opening can navigate to a restored
    // page or take the user to the cancellable countdown.
    pub fn poll_restore(&mut self) -> Option<bool> {
        let pending = self.opening.as_ref()?;
        let result = if !timely(pending.epoch, pending.started, pending.wall) {
            Err(EXPIRED)
        } else {
            match pending.reply.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err(UNAVAILABLE),
            }
        };
        let launch = pending.launch;
        self.opening = None;
        match result {
            Ok(mut opened) => {
                if let Some(Ok(cold)) = &mut opened.cold {
                    cold.eligible = launch;
                }
                self.vault = Some(Arc::new(Mutex::new(opened.vault)));
                self.identity = opened.identity;
                self.state = opened.state;
                self.cold_start = opened.cold;
                Some(launch && self.state != State::Locked)
            }
            Err(reason) => {
                self.state = State::ReadFailed(reason);
                Some(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::startup::Plan;

    fn approved() -> Opened {
        let mut vault = Vault::fixture();
        let origin = "https://fixture.example";
        let key = "fixture-key";
        vault.save(origin, key, || true).unwrap();
        let ticket = vault.fixture_startup(Plan {
            scope: Default::default(),
            minutes: 15,
            device_id: 27,
        });
        let load = Load::Remembered {
            origin: origin.into(),
            key: key.into(),
        };
        let opened = Opened::read(
            (vault, load),
            guard::generation(),
            Instant::now(),
            SystemTime::now(),
            || true,
        )
        .unwrap();
        assert!(matches!(&opened.cold, Some(Ok(cold)) if cold.ticket == ticket));
        opened
    }

    fn pending(launch: bool) -> (Device, mpsc::SyncSender<Result<Opened, &'static str>>) {
        let mut host = Device::new(None, Load::Empty);
        let (sender, reply) = mpsc::sync_channel(1);
        host.opening = Some(Opening {
            reply,
            epoch: guard::generation(),
            stopped: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
            wall: SystemTime::now(),
            launch,
        });
        host.state = State::Reading;
        (host, sender)
    }

    #[test]
    fn the_first_visible_frame_shares_the_opening_deadline() {
        let mut cold = approved().cold.unwrap().unwrap();
        cold.created -= Duration::from_secs(6);
        cold.wall -= Duration::from_secs(6);
        assert!(cold.fresh());
        cold.wall -= Duration::from_secs(1);
        assert!(!cold.fresh());
        cold.created -= Duration::from_secs(2);
        cold.wall -= Duration::from_secs(1);
        assert!(!cold.fresh());
    }

    #[test]
    fn only_untouched_cold_starts_can_offer_the_countdown() {
        for (launch, interacted) in [(true, false), (true, true), (false, false)] {
            let (mut host, sender) = pending(launch);
            assert!(!host.preview() && host.remove().is_none());
            assert!(host.poll_restore().is_none());
            if interacted {
                host.skip_launch();
            }
            assert!(sender.send(Ok(approved())).is_ok());
            let allowed = launch && !interacted;
            assert_eq!(host.poll_restore(), Some(allowed));
            assert_eq!(host.state(), State::Paired { remembered: true });
            assert!(matches!(&host.cold_start, Some(Ok(cold)) if cold.eligible == allowed));
            assert!(host.poll_restore().is_none() && !host.snapshot().active);
            // A delayed pause from the tray can arrive between reading and opening.
            host.pause();
            assert!(matches!(&host.cold_start, Some(Ok(cold)) if !cold.eligible));
        }
    }

    #[test]
    fn cancellation_forgets_a_late_reply_even_when_it_carries_a_ticket() {
        let (mut host, sender) = pending(true);
        let stop = host.opening.as_ref().unwrap().stopped.clone();
        host.cancel_restore();
        assert!(stop.load(Ordering::Acquire));
        assert!(sender.send(Ok(approved())).is_err());
        assert_eq!(host.state(), State::ReadFailed(CANCELLED));
        assert!(!host.preview() && host.remove().is_none() && host.poll_restore().is_none());
        assert!(host.vault.is_none() && host.identity.is_none() && host.cold_start.is_none());
    }

    #[test]
    fn an_expired_or_disconnected_reader_cannot_install_its_identity() {
        for case in 0..4 {
            let (mut host, sender) = pending(true);
            let opening = host.opening.as_mut().unwrap();
            match case {
                0 => opening.wall -= TIMEOUT,
                1 => opening.started -= TIMEOUT,
                2 => opening.epoch = opening.epoch.wrapping_add(1),
                _ => (),
            }
            if case != 3 {
                assert!(sender.send(Ok(approved())).is_ok());
            }
            drop(sender);
            assert_eq!(host.poll_restore(), Some(false));
            let reason = if case == 3 { UNAVAILABLE } else { EXPIRED };
            assert_eq!(host.state(), State::ReadFailed(reason));
            assert!(host.vault.is_none() && host.identity.is_none() && host.cold_start.is_none());
        }
    }
}
