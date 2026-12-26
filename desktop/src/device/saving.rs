//! A remembered pairing is a foreground decision. Only that decision can
//! publish a verified proposal. Cleanup belongs to the resident, so it
//! survives destruction of the form that initiated the save.
use super::*;
use crate::vault::{SaveError, pairing::Proposal};

const WAIT: Duration = Duration::from_secs(8);

#[derive(Clone)]
struct Pending {
    stop: Arc<AtomicBool>,
    epoch: u64,
    window: guard::Foreground,
    started: Instant,
    wall: SystemTime,
    received: Instant,
    issued: SystemTime,
}

impl Pending {
    fn current(&self, host: &Device) -> bool {
        host.saving
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, &self.stop))
    }

    fn timely(&self) -> bool {
        self.started.elapsed() < WAIT && self.wall.elapsed().is_ok_and(|age| age < WAIT)
    }

    fn live(&self) -> bool {
        self.timely()
            && self.received.elapsed() < LIMIT
            && self.issued.elapsed().is_ok_and(|age| age < LIMIT)
            && !self.stop.load(Ordering::Acquire)
            && guard::generation() == self.epoch
            && (cfg!(all(test, not(windows))) || self.window.valid())
    }
}

// A queued proposal expires even if rendering stalls. Once claimed, the UI
// only publishes the local digest. Dropping either side rejects the offer.
enum Decision {
    Claim,
    Finish(Result<(), SaveError>),
}

pub(crate) struct Saving {
    pending: Pending,
    op: Option<Attempt>,
    ready: Receiver<Result<Proposal, Failure>>,
    answer: mpsc::Sender<Decision>,
}

pub(crate) struct Settlement {
    pending: Pending,
    result: Receiver<Option<State>>,
}

impl Saving {
    pub(super) fn begin(
        host: &mut Device,
        op: Attempt,
        window: guard::Foreground,
    ) -> Result<(Self, Settlement), Failure> {
        let vault = host.vault.clone().ok_or(Failure::Changed)?;
        let candidate = op.candidate.as_ref().ok_or(Failure::Interrupted)?;
        let pending = Pending {
            epoch: op.epoch,
            window,
            stop: op.stop.clone(),
            started: Instant::now(),
            wall: SystemTime::now(),
            issued: candidate.wall,
            received: candidate.started,
        };
        let origin = op.origin.clone();
        let key = candidate.key.clone();
        let worker = pending.clone();
        let (send, ready) = mpsc::sync_channel(1);
        let (answer, decision) = mpsc::channel();
        let (complete, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("device-save".into())
            .spawn(move || {
                let saved = match vault.try_lock() {
                    Ok(mut vault) if worker.live() => vault.remember(
                        &origin,
                        &key,
                        || worker.live(),
                        |proposal| {
                            send.send(Ok(proposal))
                                .map_err(|_| SaveError::Interrupted)?;
                            let left = WAIT.saturating_sub(worker.started.elapsed());
                            if !matches!(decision.recv_timeout(left), Ok(Decision::Claim)) {
                                return Err(SaveError::Interrupted);
                            }
                            match decision.recv() {
                                Ok(Decision::Finish(result)) => result,
                                _ => Err(SaveError::Interrupted),
                            }
                        },
                    ),
                    Ok(_) => Err(SaveError::Interrupted),
                    Err(_) => Err(SaveError::Changed),
                };
                drop(key);
                let state = match saved {
                    Ok(()) => None,
                    Err(e) => {
                        let (error, state) = match e {
                            SaveError::Interrupted => (Failure::Interrupted, State::Local),
                            SaveError::Storage => (Failure::Storage, State::Local),
                            SaveError::Changed => (Failure::Changed, State::Locked),
                            SaveError::Unverified => (Failure::Unverified, State::RemovalFailed),
                        };
                        let _ = send.try_send(Err(error));
                        Some(state)
                    }
                };
                let _ = complete.send(state);
            })
            .map_err(|_| Failure::Storage)?;
        host.saving = Some(op.stop.clone());
        host.sync_startup_menu();
        let settlement = Settlement {
            pending: pending.clone(),
            result,
        };
        Ok((
            Self {
                pending,
                op: Some(op),
                ready,
                answer,
            },
            settlement,
        ))
    }

    pub(crate) fn poll(
        &mut self,
        host: &mut Device,
        active: impl Fn() -> bool,
    ) -> Option<Result<(), Failure>> {
        let pending = &self.pending;
        if !pending.timely() {
            return Some(Err(Failure::TimedOut));
        }
        if !pending.current(host) || host.state != State::Local || !pending.live() {
            return Some(Err(Failure::Interrupted));
        }
        let proposal = match self.ready.try_recv() {
            Ok(Ok(offer)) => offer,
            Ok(Err(reason)) => return Some(Err(reason)),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => return Some(Err(Failure::Changed)),
        };
        let op = self.op.take()?;
        if self.answer.send(Decision::Claim).is_err() {
            return Some(Err(Failure::Interrupted));
        }
        let result = proposal.confirm(|| pending.live() && active());
        let error = match result {
            Err(SaveError::Interrupted) => Some(Failure::Interrupted),
            Err(SaveError::Changed) => Some(Failure::Changed),
            Err(SaveError::Unverified) => Some(Failure::Unverified),
            Err(_) => Some(Failure::Storage),
            Ok(()) => None,
        };
        if self.answer.send(Decision::Finish(result)).is_err() {
            return Some(Err(Failure::Unverified));
        }
        Some(match error {
            Some(e) => Err(e),
            None => host.pair(op),
        })
    }
}

impl Settlement {
    pub(crate) fn done(&self, host: &mut Device) -> bool {
        if !self.pending.current(host) {
            return true;
        }
        // Give the form a chance to consume the precise error, even when a
        // fast failure and this resident monitor arrive on the same frame.
        if self.pending.timely() && !self.pending.stop.load(Ordering::Acquire) {
            return false;
        }
        let state = match self.result.try_recv() {
            Ok(state) => state,
            Err(TryRecvError::Empty) if self.pending.timely() => return false,
            Err(_) => Some(State::RemovalFailed),
        };
        host.saving = None;
        if let Some(state) = state
            && host.state == State::Local
        {
            self.pending.stop.store(true, Ordering::Release);
            host.state = state;
        }
        host.sync_startup_menu();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::checked;
    use super::*;

    fn begin(host: &mut Device) -> (Saving, Settlement) {
        let permit = host.checked_now().unwrap();
        host.begin_accept(
            checked(true),
            || true,
            Some(permit),
            guard::Foreground::fixture(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn closing_or_pausing_the_original_form_cannot_finish_a_pairing() {
        for action in 0..3 {
            let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
            let (mut saving, settlement) = begin(&mut host);
            assert!(host.credentials_busy());
            assert!(host.checked_now().is_err());
            assert!(host.origin().is_none());
            if action == 1 {
                host.pause();
            } else if action == 2 {
                host.exit(false);
            }
            if action != 0 {
                assert_eq!(
                    saving.poll(&mut host, || true),
                    Some(Err(Failure::Interrupted))
                );
            }
            drop(saving);
            while !settlement.done(&mut host) {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(host.state(), State::Local);
            assert!(!host.credentials_busy());
            assert!(matches!(
                host.vault.unwrap().lock().unwrap().reopen_for_test().1,
                Load::Empty
            ));
        }
    }

    #[test]
    fn expired_save_reports_uncertainty_until_removal_is_confirmed() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        let (mut saving, mut settlement) = begin(&mut host);
        settlement.pending.started -= WAIT;
        assert!(settlement.done(&mut host));
        assert_eq!(host.state(), State::RemovalFailed);
        assert_eq!(
            saving.poll(&mut host, || true),
            Some(Err(Failure::Interrupted))
        );
        drop(saving);
        assert_eq!(
            settlement.result.recv_timeout(WAIT).unwrap(),
            Some(State::Local)
        );
        assert!(settlement.done(&mut host));
        assert_eq!(host.state(), State::RemovalFailed);
        host.remove_and_wait();
        assert_eq!(host.state(), State::Local);
        assert!(host.origin().is_none());
    }
}
