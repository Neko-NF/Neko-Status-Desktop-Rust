//! WinCred operations stay on the worker. Only the original foreground
//! confirmation can publish the proposal, and cancellation needs no vault lock.
use super::*;
use crate::{
    preferences::{FileProof, SettingsSource},
    vault::startup::Publication,
};

const WAIT: Duration = Duration::from_secs(8);
const UNVERIFIED: &str = "未能确认启动上报是否已保存。请重新读取，或清除本机启动授权。";
type Offer = (
    Publication,
    FileProof,
    mpsc::SyncSender<Result<(), Storage>>,
);
type Completion = (Ticket, FileProof, mpsc::SyncSender<()>);

pub(crate) struct Saving {
    check: Check,
    pub(crate) plan: Plan,
    started: Instant,
    wall: SystemTime,
    selected: SettingsSource,
    proposal: Receiver<Offer>,
    published: Option<Publication>,
    result: Receiver<Result<Completion, Storage>>,
    pub(crate) retract_failed: bool,
}

fn timely(started: Instant, wall: SystemTime) -> bool {
    started.elapsed() < WAIT && wall.elapsed().is_ok_and(|duration| duration < WAIT)
}

fn authorized(host: &Device, check: &Check) -> bool {
    check.live()
        && !host.sharing.active()
        && !host.closing_startup()
        && host.state == (State::Paired { remembered: true })
        && host.identity.as_ref().map(|id| id.id) == Some(check.id)
}

impl Saving {
    pub(crate) fn begin(
        host: &Device,
        check: Check,
        plan: Plan,
        profile: &Profile,
        window: guard::Foreground,
        area: guard::PaintedArea,
    ) -> Result<Self, &'static str> {
        if !authorized(host, &check) || !window.valid() || !guard::screen_on() || !area.fits(window)
        {
            return Err(STOPPED);
        }
        let vault = host.vault.clone().ok_or(PAIR)?;
        let read = profile.share_reader().ok_or(CHANGED)?;
        let (offer, proposal) = mpsc::sync_channel(1);
        // A completed grant cannot wait in a queue after the view is gone.
        let (send, result) = mpsc::sync_channel(0);
        let started = Instant::now();
        let wall = SystemTime::now();
        let stop = check.stop.clone();
        let epoch = check.epoch;
        let checked = check.started;
        let checked_wall = check.wall;
        std::thread::Builder::new()
            .name("prepare-startup".into())
            .spawn(move || {
                let live = || {
                    !stop.load(Ordering::Acquire)
                        && epoch == guard::generation()
                        && timely(started, wall)
                        && checked.elapsed() < LIMIT
                        && checked_wall.elapsed().is_ok_and(|age| age < LIMIT)
                        && window.valid()
                        && guard::screen_on()
                        && area.fits(window)
                };
                let prepare = || {
                    let profile = read().ok_or(Storage::Changed)?;
                    let mut vault = vault.try_lock().map_err(|_| Storage::Busy)?;
                    if !live() {
                        return Err(Storage::Interrupted);
                    }
                    vault.enroll_startup(
                        plan,
                        &profile,
                        live,
                        |publication| {
                            let proof = FileProof::read(&profile).map_err(|_| Storage::Changed)?;
                            let (ack, receive) = mpsc::sync_channel(1);
                            offer
                                .send((publication, proof, ack))
                                .map_err(|_| Storage::Interrupted)?;
                            // Dropping the view drops both the inbox and any
                            // unclaimed response sender, including on cancellation.
                            let remaining = WAIT.saturating_sub(started.elapsed());
                            receive
                                .recv_timeout(remaining)
                                .unwrap_or(Err(Storage::Interrupted))
                        },
                        |ticket| {
                            let Ok(proof) = FileProof::read(&profile) else {
                                return false;
                            };
                            let (accepted, confirmation) = mpsc::sync_channel(1);
                            // The rendezvous hands the only sender to poll,
                            // which checks both deadlines, accepts or drops it
                            // in that call. A second clock here could race a
                            // successful acceptance and erase a saved choice.
                            send.send(Ok((ticket, proof, accepted))).is_ok()
                                && confirmation.recv().is_ok()
                        },
                    )
                };
                if let Err(error) = prepare() {
                    let _ = send.send(Err(error));
                }
            })
            .map_err(|_| STOPPED)?;
        Ok(Self {
            check,
            plan,
            started,
            wall,
            selected: profile.settings_source(),
            proposal,
            published: None,
            retract_failed: false,
            result,
        })
    }

    pub(crate) fn cancel(&mut self) -> Result<(), &'static str> {
        self.check.stop.store(true, Ordering::Release);
        if let Some(mut publication) = self.published.take()
            && publication.retract().is_err()
        {
            self.retract_failed = true;
            return Err(UNKNOWN);
        }
        Ok(())
    }

    fn failed(&mut self, reason: &'static str) -> Option<Result<Ticket, &'static str>> {
        Some(Err(self.cancel().err().unwrap_or(reason)))
    }

    pub(crate) fn poll(
        &mut self,
        host: &Device,
        profile: &Profile,
        window: guard::Foreground,
        area: guard::PaintedArea,
    ) -> Option<Result<Ticket, &'static str>> {
        let live = || {
            authorized(host, &self.check)
                && self.selected.matches(profile)
                && profile.ready_to_share()
                && !profile.rules_pending()
                && timely(self.started, self.wall)
                && window.valid()
                && guard::screen_on()
                && area.fits(window)
        };
        if !live() {
            return self.failed(STOPPED);
        }
        if let Ok((mut publication, proof, ack)) = self.proposal.try_recv() {
            if !proof.matches(profile) {
                let _ = ack.send(Err(Storage::Changed));
                return self.failed(CHANGED);
            }
            let issued = publication.publish(profile, self.plan, live);
            self.published = Some(publication);
            if let Err(error) = issued {
                let reason = if error == Storage::Interrupted {
                    STOPPED
                } else {
                    UNVERIFIED
                };
                let result = self.failed(reason);
                let _ = ack.send(Err(error));
                return result;
            }
            if ack.send(Ok(())).is_err() {
                return self.failed(UNVERIFIED);
            }
            // Yield to queued input, visibility and close events before
            // accepting even an immediately available readback.
            return None;
        }
        match self.result.try_recv() {
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => self.failed(UNVERIFIED),
            Ok(Ok((ticket, proof, accepted))) => {
                if proof.matches(profile)
                    && ticket.checked_plan(profile) == Some(self.plan)
                    && live()
                    && self
                        .published
                        .as_mut()
                        .is_some_and(|p| p.finish(&ticket, || accepted.send(()).is_ok()))
                {
                    Some(Ok(ticket))
                } else {
                    let result = self.failed(CHANGED);
                    drop(accepted);
                    result
                }
            }
            Ok(Err(Storage::Changed)) => self.failed(CHANGED),
            Ok(Err(Storage::Interrupted)) => self.failed(STOPPED),
            Ok(Err(_)) => self.failed(UNVERIFIED),
        }
    }
}
