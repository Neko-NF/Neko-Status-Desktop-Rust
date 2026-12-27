//! Read-only menu status. A result cannot arm a countdown or change a grant.
use super::*;
use crate::preferences::FileCheck;

const DELAYED: &str = "暂时无法确认启动上报状态，请稍后重试。";
const TIMEOUT: Duration = Duration::from_secs(8);
static READING: AtomicBool = AtomicBool::new(false);

struct Reader;
impl Drop for Reader {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

pub(crate) struct Status {
    receiver: Receiver<Result<Option<Ticket>, Storage>>,
    pending: Option<(Ticket, FileCheck)>,
    epoch: u64,
    identity: Option<uuid::Uuid>,
    state: State,
    started: Instant,
    wall: SystemTime,
}

impl Status {
    pub fn read(host: &Device) -> Result<Self, &'static str> {
        let vault = host.vault.clone().ok_or(DELAYED)?;
        if READING.swap(true, Ordering::AcqRel) {
            return Err(DELAYED);
        }
        let reader = Reader;
        let (send, receiver) = mpsc::sync_channel(1);
        let request = Self {
            receiver,
            pending: None,
            identity: host.identity.as_ref().map(|id| id.id),
            state: host.state,
            started: Instant::now(),
            wall: SystemTime::now(),
            epoch: guard::generation(),
        };
        std::thread::Builder::new()
            .name("startup-status".into())
            .spawn(move || {
                let read = vault
                    .lock()
                    .map_err(|_| Storage::Busy)
                    .and_then(|v| v.startup_reader());
                let result = read.and_then(|run| run());
                drop(reader);
                let _ = send.send(result);
            })
            .map_err(|_| DELAYED)?;
        Ok(request)
    }

    pub fn poll(
        &mut self,
        host: &Device,
        profile: &Profile,
    ) -> Option<Result<Option<(Ticket, Plan)>, &'static str>> {
        if self.epoch != guard::generation()
            || self.state != host.state
            || self.identity != host.identity.as_ref().map(|id| id.id)
            || self.started.elapsed() >= TIMEOUT
            || !self.wall.elapsed().is_ok_and(|elapsed| elapsed < TIMEOUT)
        {
            return Some(Err(DELAYED));
        }
        if profile.preferences_pending() {
            return None;
        }
        if self.pending.is_none() {
            let ticket = match self.receiver.try_recv() {
                Ok(Ok(Some(ticket))) => ticket,
                Ok(Ok(None)) => return Some(Ok(None)),
                Ok(Err(error)) => return Some(Err(storage_message(error))),
                Err(TryRecvError::Disconnected) => return Some(Err(DELAYED)),
                Err(TryRecvError::Empty) => return None,
            };
            match profile.check_file() {
                Ok(check) => self.pending = Some((ticket, check)),
                Err(_) => return Some(Err(CHANGED)),
            }
        }
        let (_, check) = self.pending.as_ref()?;
        let result = check.poll_read(profile)?;
        let (ticket, _) = self.pending.take()?;
        Some(match result {
            Ok(proof) if proof.matches(profile) => host.resolve_startup(Ok(Some(ticket)), profile),
            _ => Err(CHANGED),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_menu_opens_do_not_queue_lookups_or_restore_a_previous_result() {
        let host = Device::new(Some(Vault::fixture()), Load::Empty);
        let held = host.vault.as_ref().unwrap().lock().unwrap();
        let profile = Profile::default();
        let mut status = Status::read(&host).unwrap();
        assert!(status.poll(&host, &profile).is_none());
        status.started -= TIMEOUT;
        assert!(matches!(status.poll(&host, &profile), Some(Err(DELAYED))));
        drop(status);
        assert!(matches!(Status::read(&host), Err(DELAYED)));
        drop(held);
    }

    #[test]
    fn stale_absence_is_not_evidence_of_disabled_startup() {
        let host = Device::new(None, Load::Empty);
        let profile = Profile::default();
        let (send, receiver) = mpsc::sync_channel(1);
        assert!(send.send(Ok(None)).is_ok());
        let mut status = Status {
            receiver,
            pending: None,
            epoch: guard::generation(),
            identity: Some(uuid::Uuid::new_v4()),
            state: host.state,
            started: Instant::now(),
            wall: SystemTime::now(),
        };
        assert!(matches!(status.poll(&host, &profile), Some(Err(DELAYED))));
        status.identity = None;
        status.epoch = status.epoch.wrapping_add(1);
        assert!(matches!(status.poll(&host, &profile), Some(Err(DELAYED))));
        status.epoch = guard::generation();
        status.wall -= TIMEOUT;
        assert!(matches!(status.poll(&host, &profile), Some(Err(DELAYED))));
    }
}
