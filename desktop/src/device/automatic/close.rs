//! Stopping the live grant is immediate. The confirmation of a persisted
//! withdrawal belongs to the resident and survives closing to the tray.
use super::*;

const WAIT: Duration = Duration::from_secs(8);

fn current(epoch: u64, started: Instant, wall: SystemTime) -> bool {
    epoch == guard::generation()
        && started.elapsed() < WAIT
        && wall.elapsed().is_ok_and(|age| age < WAIT)
}

pub(in crate::device) struct Closing {
    reply: Receiver<Result<(), &'static str>>,
    identity: Option<uuid::Uuid>,
    state: State,
    epoch: u64,
    started: Instant,
    wall: SystemTime,
}

impl Device {
    // Never issue a fresh storage request on exit. Give an already
    // requested withdrawal the unused part of the exit notification budget.
    pub(crate) fn finish_withdrawals(&mut self, started: Instant) {
        let left = || crate::sharing::EXIT_WAIT.saturating_sub(started.elapsed());
        self.sharing.finish_withdrawal(left());
        if let Some(close) = self.closing_startup.take() {
            let _ = close.reply.recv_timeout(left());
        }
    }

    pub(crate) fn closing_startup(&self) -> bool {
        self.closing_startup.is_some()
    }

    pub(crate) fn forget_automatic(&mut self, ticket: Option<Ticket>) -> Result<(), &'static str> {
        self.pause();
        self.startup_close_unconfirmed = true;
        if self.closing_startup() || self.awaiting_pairing() || self.state == State::Removing {
            return Err(UNKNOWN);
        }
        let vault = self.vault.clone().ok_or(UNKNOWN)?;
        let (send, reply) = mpsc::sync_channel(1);
        let epoch = guard::generation();
        let started = Instant::now();
        let wall = SystemTime::now();
        std::thread::Builder::new()
            .name("close-startup".into())
            .spawn(move || {
                let run = || {
                    let mut vault = vault.try_lock().map_err(|_| UNKNOWN)?;
                    if !current(epoch, started, wall) {
                        return Err(UNKNOWN);
                    }
                    if let Some(expected) = ticket {
                        vault.forget_startup(&expected).map_err(storage_message)?;
                    } else {
                        // Only the separate, explicit clear action covers an
                        // unreadable choice with no identifiable receipt.
                        drop(vault.invalidate_startup().map_err(storage_message)?);
                    }
                    if current(epoch, started, wall)
                        && matches!(vault.startup(), Ok(None))
                        && current(epoch, started, wall)
                    {
                        Ok(())
                    } else {
                        Err(UNKNOWN)
                    }
                };
                let _ = send.send(run());
            })
            .map_err(|_| UNKNOWN)?;
        self.closing_startup = Some(Closing {
            reply,
            identity: self.identity.as_ref().map(|i| i.id),
            state: self.state,
            epoch,
            started,
            wall,
        });
        Ok(())
    }

    pub(crate) fn poll_startup_close(&mut self) -> Option<Result<(), &'static str>> {
        let Some(close) = &self.closing_startup else {
            return Some(Err(UNKNOWN));
        };
        let result = if close.epoch != guard::generation()
            || close.state != self.state
            || close.identity != self.identity.as_ref().map(|i| i.id)
        {
            Err(UNKNOWN)
        } else {
            match close.reply.try_recv() {
                // The worker completed its checks in time. A newly opened
                // window must still read the current choice before success.
                Ok(result) => result,
                Err(TryRecvError::Empty) if current(close.epoch, close.started, close.wall) => {
                    return None;
                }
                Err(_) => Err(UNKNOWN),
            }
        };
        self.closing_startup = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> (Device, Ticket) {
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
        (Device::new(Some(vault), load), ticket)
    }

    fn result(host: &mut Device) -> Result<(), &'static str> {
        let since = Instant::now();
        loop {
            if let Some(reply) = host.poll_startup_close() {
                return reply;
            }
            assert!(since.elapsed() < WAIT);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn confirmed_withdrawal_never_removes_a_replacement_or_the_device() {
        let (mut host, expected) = host();
        let (_, other) = self::host();
        host.forget_automatic(Some(other)).unwrap();
        assert!(host.closing_startup());
        assert!(host.forget_automatic(Some(expected.clone())).is_err());
        assert!(result(&mut host).is_err());
        let vault = host.vault.as_ref().unwrap().clone();
        assert!(vault.lock().unwrap().startup_current(&expected));
        host.forget_automatic(Some(expected)).unwrap();
        assert_eq!(result(&mut host), Ok(()));
        assert!(matches!(vault.lock().unwrap().startup(), Ok(None)));
        assert!(vault.lock().unwrap().unchanged());
        assert_eq!(host.state(), State::Paired { remembered: true });
    }

    #[test]
    fn a_busy_device_does_not_queue_a_clear_or_claim_success() {
        let (mut host, ticket) = host();
        let vault = host.vault.as_ref().unwrap().clone();
        let held = vault.lock().unwrap();
        host.forget_automatic(None).unwrap();
        assert_eq!(result(&mut host), Err(UNKNOWN));
        assert!(held.startup_current(&ticket));
        drop(held);
        host.forget_automatic(None).unwrap();
        assert_eq!(result(&mut host), Ok(()));
        assert!(matches!(vault.lock().unwrap().startup(), Ok(None)));
    }

    #[test]
    fn an_expired_or_replaced_session_discards_late_results() {
        for expired in [false, true] {
            let (mut host, _) = host();
            let (send, reply) = mpsc::sync_channel(1);
            host.closing_startup = Some(Closing {
                reply,
                identity: host.identity.as_ref().map(|i| i.id),
                state: host.state,
                epoch: guard::generation(),
                started: Instant::now(),
                wall: SystemTime::now(),
            });
            assert!(host.poll_startup_close().is_none());
            if expired {
                host.closing_startup.as_mut().unwrap().wall -= WAIT;
            } else {
                host.identity.as_mut().unwrap().id = uuid::Uuid::new_v4();
                send.send(Ok(())).unwrap();
            }
            assert_eq!(host.poll_startup_close(), Some(Err(UNKNOWN)));
            assert!(send.send(Ok(())).is_err());
        }
    }
}
