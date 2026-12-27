//! Only the vault handle crosses the OS read. A slow or abandoned read
//! must not retain a password, a form, or the ability to start a request.
use super::*;
use crate::{
    preferences::{FileCheck, FileProof, Profile},
    vault::startup::Ticket,
};
mod edit;
pub(crate) use edit::SettingsCheck;

const WAIT: Duration = Duration::from_secs(8);
pub(crate) const BUSY: &str = "正在核对本机凭据，请稍后重试。";
const UNAVAILABLE: &str = "未能及时核对本机凭据，操作已取消。请稍后重试。";
const INTERRUPTED: &str = "设备或桌面状态已变化，请重新操作。";
const CHANGED: &str = "凭据已更改或不可读。请退出并重新核对。";

#[derive(Clone)]
struct Snapshot {
    vault: std::sync::Weak<Mutex<Vault>>,
    startup: Option<Arc<Ticket>>,
    epoch: u64,
    identity: Option<uuid::Uuid>,
    state: State,
    started: Instant,
    wall: SystemTime,
}

impl Snapshot {
    fn new(
        device: &Device,
        vault: &Arc<Mutex<Vault>>,
        epoch: u64,
        startup: Option<Arc<Ticket>>,
    ) -> Self {
        Self {
            vault: Arc::downgrade(vault),
            startup,
            started: Instant::now(),
            wall: SystemTime::now(),
            epoch,
            identity: device.identity.as_ref().map(|id| id.id),
            state: device.state,
        }
    }

    fn timely(&self) -> bool {
        self.started.elapsed() < WAIT && self.wall.elapsed().is_ok_and(|age| age < WAIT)
    }

    fn validate(&self, device: &Device) -> Result<(), &'static str> {
        if self.epoch != guard::generation()
            || self.state != device.state
            || self.identity != device.identity.as_ref().map(|id| id.id)
            || device.sharing.active()
            || !device
                .vault
                .as_ref()
                .is_some_and(|v| self.vault.ptr_eq(&Arc::downgrade(v)))
        {
            return Err(INTERRUPTED);
        }
        if !self.timely() {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

// Only a successful reply creates this one-use permit.
pub(crate) struct Verified(Snapshot, Option<FileProof>);

impl Verified {
    pub(crate) fn with_file(mut self, proof: FileProof) -> Self {
        self.1 = Some(proof);
        self
    }

    pub(super) fn file_matches(&self, profile: &Profile) -> bool {
        self.1.as_ref().is_some_and(|proof| proof.matches(profile))
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.0.started + WAIT
    }

    pub(crate) fn current(&self, device: &Device, epoch: u64) -> bool {
        self.0.startup.is_none() && self.0.epoch == epoch && self.0.validate(device).is_ok()
    }

    pub(crate) fn consume(self, device: &Device, epoch: u64) -> bool {
        self.current(device, epoch)
    }

    pub(super) fn consume_startup(self, device: &Device, epoch: u64, ticket: &Ticket) -> bool {
        self.0.startup.as_deref() == Some(ticket)
            && self.0.epoch == epoch
            && self.0.validate(device).is_ok()
    }
}

pub(crate) struct Preflight {
    reply: Receiver<Result<bool, &'static str>>,
    snapshot: Snapshot,
}

impl Preflight {
    pub(crate) fn begin(device: &Device, epoch: u64) -> Result<Self, &'static str> {
        Self::begin_with_ticket(device, epoch, None)
    }

    pub(crate) fn begin_with_ticket(
        device: &Device,
        epoch: u64,
        ticket: Option<&Ticket>,
    ) -> Result<Self, &'static str> {
        if epoch != guard::generation()
            || device.sharing.active()
            || !matches!(device.state, State::Local | State::Paired { .. })
        {
            return Err(INTERRUPTED);
        }
        let vault = device.vault.clone().ok_or(CHANGED)?;
        if device.credentials_busy() {
            return Err(BUSY);
        }
        let (send, reply) = mpsc::sync_channel(1);
        let startup = ticket.cloned().map(Arc::new);
        let snapshot = Snapshot::new(device, &vault, epoch, startup.clone());
        std::thread::Builder::new()
            .name("device-preflight".into())
            .spawn(move || {
                let result = match vault.try_lock() {
                    Ok(vault) if !vault.unchanged() => Ok(false),
                    Ok(vault) if startup.is_some_and(|ticket| !vault.startup_current(&ticket)) => {
                        Err(automatic::CHANGED)
                    }
                    Ok(_) => Ok(true),
                    Err(std::sync::TryLockError::WouldBlock) => Err(BUSY),
                    Err(std::sync::TryLockError::Poisoned(_)) => Ok(false),
                };
                let _ = send.send(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self { reply, snapshot })
    }

    pub(crate) fn poll(&self, device: &mut Device) -> Option<Result<Verified, &'static str>> {
        if let Err(reason) = self.snapshot.validate(device) {
            return Some(Err(reason));
        }
        match self.reply.try_recv() {
            Ok(Ok(true)) => Some(Ok(Verified(self.snapshot.clone(), None))),
            Ok(Ok(false)) => {
                device.lock_pairing();
                Some(Err(CHANGED))
            }
            Ok(Err(reason)) => Some(Err(reason)),
            Err(TryRecvError::Disconnected) => Some(Err(UNAVAILABLE)),
            Err(TryRecvError::Empty) => None,
        }
    }
}

// Only a new explicit consent can create a settings file. A single send
// or countdown must find the exact file the user has already approved.
pub(crate) struct ShareCheck {
    credential: Preflight,
    awaiting: Option<(Verified, FileCheck)>,
}

impl ShareCheck {
    pub(crate) fn begin(
        device: &Device,
        epoch: u64,
        ticket: Option<&Ticket>,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            credential: Preflight::begin_with_ticket(device, epoch, ticket)?,
            awaiting: None,
        })
    }

    pub(crate) fn poll(
        &mut self,
        device: &mut Device,
        profile: &Profile,
    ) -> Option<Result<Verified, &'static str>> {
        if self.awaiting.is_none() {
            let verified = match self.credential.poll(device)? {
                Ok(verified) => verified,
                Err(reason) => return Some(Err(reason)),
            };
            match profile.check_file() {
                Ok(file) => self.awaiting = Some((verified, file)),
                Err(reason) => return Some(Err(reason)),
            }
        }
        let (verified, file) = self.awaiting.as_ref()?;
        if let Err(reason) = verified.0.validate(device) {
            return Some(Err(reason));
        }
        let result = file.poll_read(profile)?;
        let (verified, _) = self.awaiting.take()?;
        Some(result.map(|proof| verified.with_file(proof)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_startup_reply_is_bound_to_the_remembered_ticket() {
        let mut vault = Vault::fixture();
        let site = "https://fixture.invalid";
        let key = "fixture-credential";
        vault.save(site, key, || true).unwrap();
        let ticket = vault.fixture_startup(crate::vault::startup::Plan {
            scope: Default::default(),
            minutes: 15,
            device_id: 5,
        });
        let mut host = Device::new(
            Some(vault),
            Load::Remembered {
                origin: site.to_owned(),
                key: key.to_owned(),
            },
        );
        let epoch = guard::generation();
        let check = |host: &mut Device| {
            let pending = Preflight::begin_with_ticket(host, epoch, Some(&ticket)).unwrap();
            loop {
                if let Some(reply) = pending.poll(host) {
                    break reply;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        assert!(
            !host
                .checked_now()
                .unwrap()
                .consume_startup(&host, epoch, &ticket)
        );
        assert!(!check(&mut host).unwrap().consume(&host, epoch));
        assert!(
            check(&mut host)
                .unwrap()
                .consume_startup(&host, epoch, &ticket)
        );
        drop(
            host.vault
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .invalidate_startup()
                .unwrap(),
        );
        assert!(check(&mut host).is_err());
        assert!(host.identity.is_some() && !host.snapshot().active);
    }

    #[test]
    fn late_or_interrupted_positive_replies_cannot_unlock_an_action() {
        for cause in 0..3 {
            let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
            let mut check = Preflight::begin(&host, guard::generation()).unwrap();
            let (send, reply) = mpsc::sync_channel(1);
            check.reply = reply;
            assert!(check.poll(&mut host).is_none());
            send.send(Ok(true)).unwrap();
            match cause {
                0 => check.snapshot.started -= WAIT,
                1 => check.snapshot.wall += WAIT,
                _ => check.snapshot.epoch = check.snapshot.epoch.wrapping_add(1),
            }
            assert!(matches!(check.poll(&mut host), Some(Err(_))));
            assert_eq!(host.state(), State::Local);
        }
    }

    #[test]
    fn a_failed_read_invalidates_only_the_original_device() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        let mut other = Device::new(Some(Vault::fixture()), Load::Empty);
        let mut check = Preflight::begin(&host, guard::generation()).unwrap();
        let (send, reply) = mpsc::sync_channel(1);
        check.reply = reply;
        send.send(Ok(false)).unwrap();
        assert!(matches!(check.poll(&mut other), Some(Err(INTERRUPTED))));
        assert_eq!(other.state(), State::Local);
        assert!(matches!(check.poll(&mut host), Some(Err(CHANGED))));
        assert_eq!(host.state(), State::Locked);
    }
}
