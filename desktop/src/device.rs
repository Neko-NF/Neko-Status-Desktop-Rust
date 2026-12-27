//! The session retains only the confirmed identity. Dropping an in-progress
//! form drops its single-use receipt channel, never an established pairing.
use crate::{
    desktop_guard as guard,
    protocol::{self, Credentials, Error},
    vault::{Load, Vault},
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

pub(crate) mod automatic;
pub(crate) mod preflight;
mod removal;
mod restore;
pub(crate) mod saving;

const LIMIT: Duration = Duration::from_secs(20);

pub type Host = Rc<RefCell<Device>>;

struct Identity {
    id: uuid::Uuid,
    origin: String,
    key: Zeroizing<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Reading,
    ReadFailed(&'static str),
    Local,
    Locked,
    Removing,
    RemovalFailed,
    Paired { remembered: bool },
}

struct Simulation {
    start: Instant,
    minutes: u32,
    paused: bool,
    recovered: bool,
    scope: crate::privacy::Scope,
    original: crate::privacy::Scope,
    screen_interval: Option<u32>,
    id: uuid::Uuid,
}

pub struct Device {
    pub revisions: crate::preferences::Revisions,
    // Keep just a warning if the form is destroyed before the reply.
    pub registration_pending: bool,
    pub cold_start: Option<Result<automatic::ColdStart, &'static str>>,
    opening: Option<restore::Opening>,
    closing_startup: Option<automatic::Closing>,
    pub(crate) startup_close_unconfirmed: bool,
    pub account: crate::account::Account,
    vault: Option<Arc<Mutex<Vault>>>,
    sharing: crate::sharing::Sharing,
    rehearsal: Option<Simulation>,
    limited_demo: bool,
    retry_demo: bool,
    identity: Option<Identity>,
    saving: Option<Arc<AtomicBool>>,
    state: State,
}

pub struct Attempt {
    stop: Arc<AtomicBool>,
    epoch: u64,
    receiver: Receiver<Result<Candidate, Error>>,
    candidate: Option<Candidate>,
    origin: String,
    remember: bool,
}

struct Candidate {
    note: Option<protocol::PairingNote>,
    key: Zeroizing<String>,
    wall: SystemTime,
    started: Instant,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Candidate {
    fn current(&self) -> bool {
        self.started.elapsed() < LIMIT && self.wall.elapsed().is_ok_and(|age| age < LIMIT)
    }
}

impl Attempt {
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn pairing_note(&self) -> Option<protocol::PairingNote> {
        self.candidate.as_ref().and_then(|candidate| candidate.note)
    }
    pub fn remember(&self) -> bool {
        self.remember
    }
    pub fn ready(&self) -> bool {
        self.candidate.is_some()
    }

    /// Returns true only on transition to a verified source. Expiry is independent
    /// of how often the view polls and is checked again upon consumption.
    pub fn poll(&mut self) -> Result<bool, Error> {
        if self.stop.load(Ordering::Acquire) || self.epoch != guard::generation() {
            return Err(Error::Cancelled);
        }
        let changed = self.candidate.is_none();
        if changed {
            self.candidate = match self.receiver.try_recv() {
                Ok(reply) => Some(reply?),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err(Error::Network),
            };
        }
        if self.candidate.as_ref().is_some_and(Candidate::current) {
            Ok(changed)
        } else {
            Err(Error::Cancelled)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Interrupted,
    TimedOut,
    Unverified,
    Storage,
    Changed,
}

impl Device {
    pub fn host(preview: bool) -> Host {
        let mut device = Self::new(None, Load::Empty);
        if !preview {
            device.begin_restore(true);
        }
        Rc::new(RefCell::new(device))
    }

    fn identity_from(load: Load) -> (Option<Identity>, State) {
        match load {
            Load::Empty => (None, State::Local),
            Load::Locked => (None, State::Locked),
            Load::Remembered { origin, key } => (
                Some(Identity {
                    id: uuid::Uuid::new_v4(),
                    origin,
                    key: Zeroizing::new(key),
                }),
                State::Paired { remembered: true },
            ),
        }
    }

    fn new(vault: Option<Vault>, load: Load) -> Self {
        let (identity, state) = Self::identity_from(load);
        Self {
            opening: None,
            closing_startup: None,
            startup_close_unconfirmed: false,
            cold_start: None,
            vault: vault.map(|v| Arc::new(Mutex::new(v))),
            identity,
            saving: None,
            state,
            sharing: Default::default(),
            revisions: Default::default(),
            registration_pending: false,
            account: Default::default(),
            rehearsal: None,
            limited_demo: crate::flag("--demo") && crate::flag("--demo-limited"),
            retry_demo: crate::flag("--demo")
                && crate::flag("--demo-retry")
                && !crate::flag("--demo-limited"),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn origin(&self) -> Option<&str> {
        self.identity.as_ref().map(|i| i.origin.as_str())
    }

    pub fn preview(&self) -> bool {
        self.vault.is_none() && !self.awaiting_pairing()
    }

    pub(crate) fn recipient(&self) -> Option<(uuid::Uuid, &str)> {
        self.identity.as_ref().map(|id| (id.id, id.origin.as_str()))
    }

    pub(crate) fn send_screenshot(
        &mut self,
        request: crate::sharing::single::Request,
        profile: &crate::preferences::Profile,
        verified: preflight::Verified,
    ) -> Result<crate::sharing::single::Transfer, &'static str> {
        const CHANGED: &str = "设备配对已变化。请核对后重新截图。";
        // The transfer worker checks the credential, desktop and foreground
        // both before validation and immediately before the only dispatch.
        if !verified.file_matches(profile)
            || !verified.consume(self, request.epoch)
            || !matches!(self.state, State::Paired { .. })
        {
            return Err(CHANGED);
        }
        let id = self
            .identity
            .as_ref()
            .filter(|id| id.id == request.recipient)
            .ok_or(CHANGED)?;
        let vault = self.vault.clone().ok_or(CHANGED)?;
        self.sharing
            .send_screenshot(request, &id.origin, &id.key, vault, profile)
    }

    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    pub fn pending_pair(&self) -> bool {
        self.saving() && self.state == State::Local
    }

    pub fn credentials_busy(&self) -> bool {
        self.saving()
            || self.vault.as_ref().is_some_and(|vault| {
                matches!(vault.try_lock(), Err(std::sync::TryLockError::WouldBlock))
            })
    }

    #[cfg(test)]
    fn recheck(&mut self) -> bool {
        if !matches!(self.state, State::Local | State::Paired { .. }) {
            return false;
        }
        let Some(vault) = &self.vault else {
            return true;
        };
        let current = match vault.try_lock() {
            Ok(vault) => vault.unchanged(),
            // A worker is still checking. Refuse a new action without
            // mistaking transient contention for a replaced identity.
            Err(std::sync::TryLockError::WouldBlock) => return false,
            Err(std::sync::TryLockError::Poisoned(_)) => false,
        };
        if !current {
            self.lock_pairing();
        }
        current
    }

    fn lock_pairing(&mut self) {
        self.sharing.pause();
        self.identity = None;
        self.state = State::Locked;
    }

    fn valid_check(&self, checked: Option<preflight::Verified>, epoch: u64) -> bool {
        self.preview() || checked.is_some_and(|v| v.consume(self, epoch))
    }

    pub fn begin_checked(
        &mut self,
        site: &str,
        credentials: Credentials,
        remember: bool,
        epoch: u64,
        window: guard::Foreground,
        checked: Option<preflight::Verified>,
    ) -> Result<Attempt, Failure> {
        if self.saving() || self.state != State::Local || !self.valid_check(checked, epoch) {
            return Err(Failure::Changed);
        }
        let preview = self.preview();
        if !preview && !window.valid() || protocol::origin(site).as_deref() != Some(site) {
            return Err(Failure::Interrupted);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        if !guard::watch(&stop, epoch) {
            return Err(Failure::Interrupted);
        }
        let cancel = stop.clone();
        let target = site.to_owned();
        std::thread::Builder::new()
            .name("device-check".into())
            .spawn(move || {
                let reply = if preview {
                    // No platform identity, WinCred or network access in the UI fixture.
                    drop(credentials);
                    Ok((uuid::Uuid::new_v4().to_string(), None))
                } else if !window.valid() || guard::generation() != epoch {
                    Err(Error::Cancelled)
                } else {
                    protocol::pair_for_confirmation(&target, credentials, &cancel, || {
                        window.valid() && guard::generation() == epoch
                    })
                    .map(|(key, note)| (key, Some(note)))
                };
                let _ = sender.send(reply.map(|(key, note)| Candidate {
                    note,
                    key: Zeroizing::new(key),
                    wall: SystemTime::now(),
                    started: Instant::now(),
                }));
            })
            .map_err(|_| Failure::Interrupted)?;
        Ok(Attempt {
            stop,
            receiver,
            epoch,
            candidate: None,
            origin: site.to_owned(),
            remember: remember && !preview,
        })
    }

    pub fn begin_accept(
        &mut self,
        op: Attempt,
        active: impl Fn() -> bool,
        checked: Option<preflight::Verified>,
        window: guard::Foreground,
    ) -> Result<Option<(saving::Saving, saving::Settlement)>, Failure> {
        if self.saving() || self.state != State::Local {
            return Err(Failure::Changed);
        }
        if !self.valid_check(checked, op.epoch)
            || op.epoch != guard::generation()
            || op.stop.load(Ordering::Acquire)
            || !op.candidate.as_ref().is_some_and(Candidate::current)
            || !active()
        {
            return Err(Failure::Interrupted);
        }
        if op.remember {
            return saving::Saving::begin(self, op, window).map(Some);
        }
        self.pair(op)?;
        Ok(None)
    }

    fn pair(&mut self, mut op: Attempt) -> Result<(), Failure> {
        let candidate = op.candidate.take().ok_or(Failure::Interrupted)?;
        self.identity = Some(Identity {
            id: uuid::Uuid::new_v4(),
            origin: op.origin.clone(),
            key: candidate.key,
        });
        self.state = State::Paired {
            remembered: op.remember,
        };
        self.sync_startup_menu();
        Ok(())
    }

    pub fn start(
        &mut self,
        consent: crate::sharing::Consent,
        profile: &crate::preferences::Profile,
        checked: Option<preflight::Verified>,
    ) -> bool {
        let crate::sharing::Consent {
            epoch,
            minutes,
            scope,
            screen_interval,
            ..
        } = consent;
        if !self.preview() && !checked.as_ref().is_some_and(|v| v.file_matches(profile)) {
            return false;
        }
        let confirmed = match &consent.startup {
            Some((ticket, _)) => {
                self.state == (State::Paired { remembered: true })
                    && checked.is_some_and(|v| v.consume_startup(self, epoch, ticket))
            }
            None => self.valid_check(checked, epoch),
        };
        if !confirmed
            || !consent.valid_timing()
            || self.snapshot().active
            || !matches!(self.state, State::Paired { .. })
            || epoch != guard::generation()
            || !matches!(minutes, 0 | 15 | 30 | 60)
        {
            return false;
        }
        let Some(identity) = &self.identity else {
            return false;
        };
        if let Some(vault) = &self.vault {
            let started = self.sharing.start(
                &identity.origin,
                &identity.key,
                vault.clone(),
                consent,
                profile,
            );
            #[cfg(all(windows, not(test)))]
            crate::resident::refresh();
            started
        } else {
            self.rehearsal = Some(Simulation {
                start: Instant::now(),
                minutes,
                paused: false,
                recovered: false,
                scope,
                original: scope,
                screen_interval,
                id: uuid::Uuid::new_v4(),
            });
            true
        }
    }

    pub fn snapshot(&self) -> crate::sharing::Snapshot {
        if let Some(Simulation {
            start,
            minutes,
            paused,
            recovered,
            scope,
            original,
            screen_interval,
            id,
        }) = self.rehearsal
        {
            let active = !paused
                && (minutes == 0 || start.elapsed() < Duration::from_secs(u64::from(minutes) * 60));
            let mut history = Vec::new();
            if self.retry_demo {
                if recovered {
                    history.push(crate::sharing::HistoryItem {
                        heading: "#4 · 状态已确认".into(),
                        timing: "14:06:12 发出 · 14:06:13 确认".into(),
                        detail: "仅设备状态 · 重连首轮跳过附加内容".into(),
                    });
                }
                let interrupted = format!("{} · 连接中断，数据可能已送达", original.label());
                for (heading, timing, detail) in [
                    ("#3 · 结果未知", "14:06:04 发出", interrupted.as_str()),
                    (
                        "#2 · 状态已确认",
                        "14:05:27 发出 · 14:05:28 确认",
                        "仅设备状态",
                    ),
                    (
                        "#1 · 状态已确认",
                        "14:04:11 发出 · 14:04:12 确认",
                        "仅设备状态",
                    ),
                ] {
                    history.push(crate::sharing::HistoryItem {
                        heading: heading.into(),
                        timing: timing.into(),
                        detail: detail.into(),
                    });
                }
            }
            return crate::sharing::Snapshot {
                legacy_block: None,
                has_session: true,
                active,
                start_issue: None,
                history,
                can_retry: self.retry_demo && active && !recovered,
                spoken_status: "",
                scope: if active { scope } else { Default::default() },
                screen_interval: screen_interval.filter(|_| active && scope.screen),
                grant_id: id,
                delivery: String::new(),
                status: if paused {
                    "模拟已暂停"
                } else if active && self.retry_demo {
                    if recovered {
                        "模拟已恢复"
                    } else {
                        "模拟断网"
                    }
                } else if active && self.limited_demo {
                    "模拟限流"
                } else if active {
                    "模拟上报中"
                } else {
                    "演示已结束"
                },
                detail: "离线示例 · 无网络请求".into(),
                receipt: if self.retry_demo && recovered {
                    "示例 #4 状态已确认 · 仅设备状态"
                } else if self.limited_demo || self.retry_demo {
                    "示例 #3 结果未知 · 上次确认已过期"
                } else {
                    "未发送"
                }
                .into(),
            };
        }
        self.sharing.snapshot()
    }

    pub fn retry(&mut self, id: uuid::Uuid) -> bool {
        if self.rehearsal.is_some() {
            if self.snapshot().can_retry
                && let Some(sim) = &mut self.rehearsal
                && sim.id == id
            {
                sim.recovered = true;
                return true;
            }
            return false;
        }
        self.sharing.retry(id)
    }

    pub(crate) fn narrowing_startup(&self) -> bool {
        self.sharing.narrowing()
    }

    pub(crate) fn scope_unconfirmed(&self) -> bool {
        self.sharing.scope_unconfirmed()
    }

    // Only status flags cross to the native menu. Never touch WinCred
    // from the shell thread, even when the app has no open windows.
    pub(crate) fn sync_startup_menu(&self) -> bool {
        let updating = self.narrowing_startup();
        #[cfg(all(windows, not(test)))]
        crate::resident::startup_menu(
            updating,
            self.startup_close_unconfirmed || self.scope_unconfirmed(),
            self.removal_unconfirmed(),
            self.pending_pair(),
        );
        updating
    }

    pub(crate) fn unconfirmed_close(&mut self) {
        self.startup_close_unconfirmed = true;
        self.sync_startup_menu();
    }

    pub(crate) fn cleared_startup(&mut self) {
        self.startup_close_unconfirmed = false;
        self.sharing.cleared_startup();
        self.sync_startup_menu();
    }

    pub fn revoke(
        &mut self,
        id: uuid::Uuid,
        remove: crate::privacy::Withdrawal,
        expected: Option<crate::vault::startup::Ticket>,
    ) -> bool {
        if let Some(sim) = &mut self.rehearsal {
            if sim.id != id || sim.paused {
                return false;
            }
            sim.scope = sim.scope.without(remove);
            return true;
        }
        let narrowed = self.sharing.revoke(id, remove, expected);
        #[cfg(all(windows, not(test)))]
        crate::resident::refresh();
        narrowed
    }

    pub fn cancel_unstarted(&mut self) {
        self.skip_launch();
        self.sharing.cancel_unstarted();
    }

    pub fn pause(&mut self) {
        self.cancel_save();
        self.skip_launch();
        if let Some(sim) = &mut self.rehearsal {
            sim.paused = true;
        }
        self.sharing.pause();
        #[cfg(all(windows, not(test)))]
        if !self.preview() {
            crate::resident::refresh();
        }
    }

    pub fn exit(&mut self, tray: bool) {
        let started = Instant::now();
        self.account.stop_alerts();
        self.cancel_save();
        self.cancel_restore();
        self.sharing.exit(tray);
        self.finish_withdrawals(started);
        self.account.finish_alerts(started);
    }

    fn clear_identity(&mut self) {
        self.pause();
        self.sharing.clear();
        self.rehearsal = None;
        self.cold_start = None;
        self.closing_startup = None;
        self.startup_close_unconfirmed = false;
        self.identity = None;
    }

    fn cancel_save(&self) {
        if let Some(stop) = &self.saving {
            stop.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
impl Device {
    fn checked_now(&mut self) -> Result<preflight::Verified, Failure> {
        let pending =
            preflight::Preflight::begin(self, guard::generation()).map_err(|_| Failure::Changed)?;
        loop {
            if let Some(result) = pending.poll(self) {
                return result.map_err(|_| Failure::Changed);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn remove_and_wait(&mut self) {
        let removal = self.remove().unwrap();
        assert_eq!(self.state(), State::Removing);
        assert!(self.identity.is_none() && !self.snapshot().active);
        assert!(self.remove().is_none());
        while !removal.done(self) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[cfg(windows)]
    fn begin(
        &mut self,
        site: &str,
        credentials: Credentials,
        remember: bool,
        epoch: u64,
        window: guard::Foreground,
    ) -> Result<Attempt, Failure> {
        let checked = self.checked_now()?;
        self.begin_checked(site, credentials, remember, epoch, window, Some(checked))
    }

    fn accept_checked(
        &mut self,
        op: Attempt,
        active: impl Fn() -> bool,
        checked: Option<preflight::Verified>,
    ) -> Result<(), Failure> {
        let Some((mut saving, settle)) =
            self.begin_accept(op, &active, checked, guard::Foreground::fixture())?
        else {
            return Ok(());
        };
        let result = loop {
            if let Some(result) = saving.poll(self, &active) {
                break result;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        drop(saving);
        while !settle.done(self) {
            std::thread::sleep(Duration::from_millis(1));
        }
        result
    }

    fn accept(&mut self, op: Attempt, active: impl Fn() -> bool) -> Result<(), Failure> {
        let checked = self.checked_now()?;
        self.accept_checked(op, active, Some(checked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn checked(remember: bool) -> Attempt {
        let (send, receiver) = mpsc::channel();
        let mut op = Attempt {
            receiver,
            candidate: None,
            remember,
            origin: "https://fixture.invalid".into(),
            stop: Arc::new(AtomicBool::new(false)),
            epoch: guard::generation(),
        };
        send.send(Ok(Candidate {
            note: None,
            key: Zeroizing::new("fixture-device".into()),
            wall: SystemTime::now(),
            started: Instant::now(),
        }))
        .unwrap();
        assert_eq!(op.poll(), Ok(true));
        op
    }

    #[test]
    fn busy_device_is_not_replaced_and_does_not_prevent_local_withdrawal() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        host.accept(checked(true), || true).unwrap();
        let vault = Arc::clone(host.vault.as_ref().unwrap());
        let original = host.identity.as_ref().unwrap().id;
        let held = vault.lock().unwrap();
        assert!(host.credentials_busy());
        assert!(!host.recheck());
        assert_eq!(host.identity.as_ref().unwrap().id, original);
        drop(held);
        assert!(host.recheck());
        let held = vault.lock().unwrap();
        host.unconfirmed_close();
        assert!(host.remove().is_none());
        assert!(host.identity.is_none());
        assert_eq!(host.state(), State::RemovalFailed);
        assert!(host.removal_unconfirmed());
        drop(held);
        host.remove_and_wait();
        assert_eq!(host.state(), State::Local);
        assert!(!host.removal_unconfirmed());
    }

    #[test]
    fn remember_is_opt_in_and_removal_survives_reopen() {
        for remember in [false, true] {
            let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
            host.accept(checked(remember), || true).unwrap();
            assert_eq!(
                host.state(),
                State::Paired {
                    remembered: remember
                }
            );
            assert_eq!(host.origin(), Some("https://fixture.invalid"));
            let (_, loaded) = host
                .vault
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .reopen_for_test();
            assert_eq!(matches!(loaded, Load::Remembered { .. }), remember);
            host.remove_and_wait();
            assert_eq!(host.state(), State::Local);
            assert_eq!(host.origin(), None);
            assert!(matches!(
                host.vault.unwrap().lock().unwrap().reopen_for_test().1,
                Load::Empty
            ));
        }
    }

    #[test]
    fn interrupted_failed_readback_removes_only_our_write_or_exposes_removal_failure() {
        for denied in [false, true] {
            let mut host = Device::new(Some(Vault::readback_failure(denied)), Load::Empty);
            let calls = std::cell::Cell::new(0);
            let result = host.accept(checked(true), || calls.replace(calls.get() + 1) < 2);
            assert!(result.is_err());
            assert_eq!(host.origin(), None);
            assert_eq!(
                host.state(),
                if denied {
                    State::RemovalFailed
                } else {
                    State::Local
                }
            );
            let status = host.vault.unwrap().lock().unwrap().reopen_for_test().1;
            assert_eq!(matches!(status, Load::Empty), !denied);
        }
    }

    #[test]
    fn accepting_a_pair_requires_this_devices_fresh_reply() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        let mut other = Device::new(Some(Vault::fixture()), Load::Empty);
        for permit in [None, Some(other.checked_now().unwrap())] {
            assert_eq!(
                host.accept_checked(checked(true), || true, permit),
                Err(Failure::Interrupted)
            );
        }
        assert_eq!(host.state(), State::Local);
        assert!(matches!(
            host.vault.unwrap().lock().unwrap().reopen_for_test().1,
            Load::Empty
        ));
    }

    #[test]
    fn stale_or_interrupted_accept_cannot_leave_a_credential() {
        let mut host = Device::new(Some(Vault::fixture()), Load::Empty);
        for i in 0..6 {
            let mut op = checked(true);
            match i {
                0 => op.candidate.as_mut().unwrap().started -= LIMIT,
                1 => op.candidate.as_mut().unwrap().wall += LIMIT,
                2 => op.stop.store(true, Ordering::Release),
                3 => op.epoch += 1,
                _ => (),
            }
            let first = std::cell::Cell::new(if i == 5 { 2 } else { 1 });
            assert_eq!(
                host.accept(op, || first.replace(first.get() - 1) > 0),
                Err(Failure::Interrupted)
            );
            assert_eq!(host.state(), State::Local);
            assert!(matches!(
                host.vault
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .reopen_for_test()
                    .1,
                Load::Empty
            ));
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests;
