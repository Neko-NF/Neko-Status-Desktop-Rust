use super::*;
use std::sync::mpsc::RecvTimeoutError;

const INTERVAL: Duration = Duration::from_secs(12);

// A delayed WinCred read must not retain the agent key or block withdrawal.
struct Watch {
    check: mpsc::Sender<()>,
    reply: Receiver<bool>,
}

impl Watch {
    fn new(witness: Witness) -> Result<Self, Failure> {
        let (check, next) = mpsc::channel();
        let (send, reply) = mpsc::channel();
        std::thread::Builder::new()
            .name("neko-alert-record".into())
            .spawn(move || {
                while next.recv().is_ok() {
                    if send.send(witness.current()).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| Failure::Session)?;
        Ok(Self { check, reply })
    }

    fn current(&self, stop: &AtomicBool) -> bool {
        if self.check.send(()).is_err() {
            return false;
        }
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(3) && !stop.load(Ordering::Acquire) {
            match self.reply.recv_timeout(Duration::from_millis(50)) {
                Ok(unchanged) => return unchanged,
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        false
    }
}

impl Run {
    fn live(&self, login: &Login) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.epoch == guard::generation()
            && login.current(12)
            && guard::available()
    }

    fn reason(&self, login: &Login) -> Failure {
        if login.current(12) {
            Failure::Cancelled
        } else {
            Failure::Session
        }
    }

    fn wait_for_poll(&self, login: &Login, delay: Duration, revision: u64) -> Result<(), Failure> {
        let started = Instant::now();
        loop {
            if !self.live(login) {
                return Err(self.reason(login));
            }
            let remaining = delay.saturating_sub(started.elapsed());
            if remaining.is_zero() || self.changes.load(Ordering::Acquire) != revision {
                return Ok(());
            }
            let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
            drop(
                self.wake
                    .wait_timeout(status, remaining.min(Duration::from_millis(500))),
            );
        }
    }

    fn announce(&self, revision: u64, target: i32) {
        if self.stop.load(Ordering::Acquire) || self.changes.load(Ordering::Acquire) != revision {
            return;
        }
        self.target.store(target, Ordering::Release);
        #[cfg(windows)]
        crate::resident::notifications::received_activity(self.tag, self.epoch, || {
            !self.stop.load(Ordering::Acquire) && self.changes.load(Ordering::Acquire) == revision
        });
    }

    fn listen(
        &self,
        agent: Agent,
        login: &Login,
        watch: Option<&Watch>,
        window: Foreground,
    ) -> Result<(), Failure> {
        if !agent.belongs(login) {
            return Err(Failure::Session);
        }
        self.status.lock().unwrap_or_else(|e| e.into_inner()).device = Some(agent.device);
        let current = || watch.is_none_or(|v| v.current(&self.stop));
        let initial = agent.start(&self.stop, || self.live(login) && window.valid())?;
        if !self.live(login) || !current() || !window.valid() {
            return Err(self.reason(login));
        }
        self.phase(Phase::Receiving);
        let mut revision = self.changes.load(Ordering::Acquire);
        let mut stream = Some(initial);
        let mut rules = Instant::now();
        let mut delay = INTERVAL;
        let mut backoff = 4_u64;
        loop {
            self.wait_for_poll(login, delay, revision)?;
            let next = self.changes.load(Ordering::Acquire);
            if next != revision {
                // A permission edit may have paused delivery or changed the
                // rule set. Start from a new head; never replay that interval.
                revision = next;
                stream = None;
            }
            if revision % 2 != 0 {
                delay = Duration::from_millis(500);
                continue;
            }
            if !current() {
                return Err(Failure::Session);
            }
            let valid = || self.live(login) && self.changes.load(Ordering::Acquire) == revision;
            let refresh = rules.elapsed() >= Duration::from_secs(90);
            let mut target = None;
            let response = if let Some(stream) = stream.as_mut() {
                agent.poll(stream, &self.stop, valid, refresh, |id| target = Some(id))
            } else {
                agent
                    .start(&self.stop, valid)
                    .map(|fresh| stream = Some(fresh))
            };
            if !valid() {
                if !self.live(login) {
                    return Err(self.reason(login));
                }
                continue;
            }
            match response {
                Ok(()) => {
                    if let Some(id) = target {
                        if !current() {
                            return Err(Failure::Session);
                        }
                        if valid() {
                            self.announce(revision, id);
                        }
                    }
                    if refresh {
                        rules = Instant::now();
                    }
                    self.phase(Phase::Receiving);
                    delay = INTERVAL;
                    backoff = 4;
                }
                Err(issue @ (Failure::Network(wait) | Failure::Limited(wait))) => {
                    self.phase(Phase::Retrying(issue));
                    delay = Duration::from_secs(backoff.max(wait));
                    backoff = (2 * backoff).min(120);
                }
                Err(Failure::Reset) => {
                    self.phase(Phase::Retrying(Failure::Reset));
                    stream = None;
                    delay = Duration::from_secs(2);
                }
                Err(other) => return Err(other),
            }
        }
    }

    fn start(
        &self,
        login: &Login,
        witness: Option<Witness>,
        window: Foreground,
        sent: &mut bool,
    ) -> Result<(), Failure> {
        let watch = witness.map(Watch::new).transpose()?;
        if !self.live(login) || watch.as_ref().is_some_and(|v| !v.current(&self.stop)) {
            return Err(Failure::Session);
        }
        let agent = login.enroll(
            self.ticket,
            &self.stop,
            || self.live(login) && window.valid(),
            sent,
        )?;
        self.listen(agent, login, watch.as_ref(), window)
    }

    pub(super) fn execute(
        &self,
        login: Login,
        witness: Option<Witness>,
        window: Foreground,
        retry: bool,
    ) {
        let reason = if retry {
            if let Some(witness) = witness {
                if !Watch::new(witness).is_ok_and(|w| w.current(&self.stop)) {
                    self.stop(false);
                    self.phase(Phase::Unconfirmed(Failure::Session));
                    return;
                }
            }
            Failure::Cancelled
        } else {
            let mut sent = false;
            let reason = self
                .start(&login, witness, window, &mut sent)
                .err()
                .unwrap_or(Failure::Cancelled);
            if !sent {
                self.stop(false);
                self.phase(Phase::Failed(reason));
                return;
            }
            reason
        };

        // The agent credential has already been dropped. Even if the enrollment
        // response was lost, cleanup uses the exact selector sent in that POST.
        self.stop(false);
        self.phase(Phase::Revoking);
        if self.local.load(Ordering::Acquire) || !login.current(0) {
            self.phase(Phase::Unconfirmed(Failure::Session));
            return;
        }
        let outcome = login.revoke(self.ticket, &self.local, || {
            !self.local.load(Ordering::Acquire)
                && (!retry || self.epoch == guard::generation() && window.valid())
        });
        self.phase(match outcome {
            Ok(()) => Phase::Stopped(reason),
            Err(issue) => Phase::Unconfirmed(issue),
        });
    }
}
