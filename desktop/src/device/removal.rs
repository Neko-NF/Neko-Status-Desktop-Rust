//! A confirmed removal belongs to the resident. Closing the settings page
//! must neither cancel deletion nor return control of the in-memory key.
use super::*;

pub(crate) struct Removal {
    reply: Receiver<bool>,
    started: Instant,
    wall: SystemTime,
}

const WAIT: Duration = Duration::from_secs(8);

impl Device {
    pub(crate) fn removal_unconfirmed(&self) -> bool {
        matches!(self.state, State::Removing | State::RemovalFailed)
    }

    pub(crate) fn remove(&mut self) -> Option<Removal> {
        if self.awaiting_pairing() || matches!(self.state, State::Removing | State::Local) {
            return None;
        }
        self.clear_identity();
        let Some(vault) = self.vault.clone() else {
            self.state = State::Local;
            self.sync_startup_menu();
            return None;
        };
        self.state = State::RemovalFailed;
        self.sync_startup_menu();
        if self.credentials_busy() {
            return None;
        }
        let (send, reply) = mpsc::sync_channel(1);
        let started = Instant::now();
        let wall = SystemTime::now();
        std::thread::Builder::new()
            .name("device-removal".into())
            .spawn(move || {
                // Do not queue a stale deletion behind a later pairing.
                let removed = vault
                    .try_lock()
                    .is_ok_and(|mut v| timely(started, wall) && v.forget().is_ok());
                let _ = send.send(removed);
            })
            .ok()?;
        self.state = State::Removing;
        Some(Removal {
            reply,
            started,
            wall,
        })
    }
}

fn timely(started: Instant, wall: SystemTime) -> bool {
    started.elapsed() < WAIT && wall.elapsed().is_ok_and(|age| age < WAIT)
}

impl Removal {
    pub(crate) fn done(&self, device: &mut Device) -> bool {
        if device.state != State::Removing {
            return true;
        }
        let removed = match self.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) if timely(self.started, self.wall) => return false,
            Err(_) => false,
        };
        device.state = if removed {
            State::Local
        } else {
            State::RemovalFailed
        };
        device.sync_startup_menu();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_removal_is_unconfirmed_and_does_not_reopen_pairing() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        host.state = State::Removing;
        let (send, reply) = mpsc::sync_channel(1);
        let mut removal = Removal {
            reply,
            started: Instant::now(),
            wall: SystemTime::now(),
        };
        assert!(!removal.done(&mut host));
        assert!(host.removal_unconfirmed());
        removal.started -= WAIT;
        assert!(removal.done(&mut host));
        assert_eq!(host.state(), State::RemovalFailed);
        send.send(true).unwrap();
        assert!(removal.done(&mut host));
        assert_eq!(host.state(), State::RemovalFailed);
        assert!(host.removal_unconfirmed());
        assert!(host.checked_now().is_err());
        host.remove_and_wait();
        assert_eq!(host.state(), State::Local);
        assert!(!host.removal_unconfirmed());
    }
}
