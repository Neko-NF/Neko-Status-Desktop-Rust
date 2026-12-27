//! One resident grant, never persisted. The worker owns slow calls. The small
//! ledger lock covers only state transitions, so pause does not wait for I/O.
mod ledger;
mod resume;
mod withdrawal;
use resume::Resume;
pub(crate) mod single;
#[cfg(test)]
mod tests;
mod timing;

use crate::{
    conflict::{self, Conflict},
    desktop_guard as guard,
    preferences::Profile,
    privacy::{self, Inclusion, Scope, Withdrawal},
    protocol::{self, Basic, Error, ImageStatus},
    vault::Vault,
};
use ledger::{Ledger, Stage};
use std::{
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use timing::ScreenTimer;
use zeroize::Zeroizing;

use crate::preferences::SCREENSHOT_SECONDS;

pub(crate) const EXIT_WAIT: Duration = Duration::from_millis(1200);

/// In-memory display text only. No service response, credential or sampled
/// content is copied into a history item.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub heading: String,
    pub timing: String,
    pub detail: String,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub(crate) legacy_block: Option<Conflict>,
    pub has_session: bool,
    pub active: bool,
    pub start_issue: Option<&'static str>,
    pub can_retry: bool,
    pub status: &'static str,
    pub(crate) spoken_status: &'static str,
    pub detail: String,
    pub receipt: String,
    pub scope: Scope,
    pub screen_interval: Option<u32>,
    pub grant_id: uuid::Uuid,
    pub delivery: String,
    pub history: Vec<HistoryItem>,
}

#[derive(Default)]
pub struct Sharing {
    state: Arc<Mutex<Ledger>>,
    withdrawal_done: Option<mpsc::Receiver<()>>,
}

#[cfg(any(windows, test))]
static TRAY: Mutex<std::sync::Weak<Grant>> = Mutex::new(std::sync::Weak::new());

// Stop publication and the current grant together. The UI acknowledges
// cancellation of any pending review before another grant may be published.
#[cfg(windows)]
static PAUSE_KEY_PENDING: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn pause_from_hotkey() -> bool {
    let slot = TRAY.lock().unwrap_or_else(|err| err.into_inner());
    if PAUSE_KEY_PENDING.swap(true, Ordering::AcqRel) {
        return false;
    }
    if let Some(grant) = slot.upgrade() {
        grant.stop.store(true, Ordering::Release);
        if let Some(worker) = grant.scheduler.get() {
            worker.unpark();
        }
    }
    true
}

pub(crate) fn pause_key_pending() -> bool {
    #[cfg(windows)]
    {
        PAUSE_KEY_PENDING.load(Ordering::Acquire)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
pub(crate) fn finish_hotkey_pause() {
    PAUSE_KEY_PENDING.store(false, Ordering::Release);
}

#[cfg(windows)]
pub fn tray_scope() -> Option<&'static str> {
    TRAY.lock()
        .ok()
        .and_then(|g| g.upgrade())
        .filter(|g| g.live(&g.stop))
        .map(|g| {
            if g.single.is_some() {
                "清晰截图（仅一次）"
            } else {
                g.scope.label()
            }
        })
}

/// Called on the shell thread, even when GPUI is rebuilding a window or is
/// blocked on storage. No stale menu item or pairing probe can authorize exit.
#[cfg(any(windows, test))]
pub(crate) fn begin_tray_exit() -> Option<ExitWait> {
    let started = Instant::now();
    let grant = TRAY.lock().ok().and_then(|slot| slot.upgrade());
    let exit = Arc::new(AtomicBool::new(false));
    // Always close the gate, even when there was no grant at all.
    let previous = guard::close_for_tray_exit(&exit);
    let grant = grant?;
    // A replaced watcher may no longer belong to this grant. Cancel both,
    // but never infer permission to send anything from a stale tray entry.
    grant.stop.store(true, Ordering::Release);
    if let Some(worker) = grant.scheduler.get() {
        worker.unpark();
    }
    if !previous.is_some_and(|token| Arc::ptr_eq(&token, &grant.stop)) {
        return None;
    }
    ExitWait::begin(grant, true, exit, started)
}

fn publish_scope(_grant: &Arc<Grant>) -> bool {
    #[cfg(windows)]
    if let Ok(mut slot) = TRAY.lock() {
        if pause_key_pending() {
            _grant.stop.store(true, Ordering::Release);
            return false;
        }
        *slot = Arc::downgrade(_grant);
    } else {
        return false;
    }
    true
}

struct Grant {
    id: uuid::Uuid,
    scope: Scope,
    screen_timer: Option<Arc<ScreenTimer>>,
    single: Option<guard::Foreground>,
    startup: Option<Resume>,
    dispatched: AtomicBool,
    origin: String,
    key: Zeroizing<String>,
    vault: Arc<Mutex<Vault>>,
    epoch: u64,
    stop: Arc<AtomicBool>,
    scheduler: OnceLock<thread::Thread>,
    start: Instant,
    wall: SystemTime,
    limit: Option<Duration>,
    interval: u32,
    rules: Vec<String>,
    read_profile: Arc<dyn Fn() -> Option<Profile> + Send + Sync>,
    desktop: fn() -> Result<(), Stage>,
}

impl Grant {
    // A backwards wall-clock jump cannot extend the monotonic limit.
    fn remaining(&self) -> Option<Duration> {
        self.limit.map(|span| {
            let wall = self.wall.elapsed().unwrap_or(span);
            span.saturating_sub(wall.max(self.start.elapsed()))
        })
    }

    fn live(&self, stop: &AtomicBool) -> bool {
        !stop.load(Ordering::Acquire)
            && self.epoch == guard::generation()
            && self.remaining() != Some(Duration::ZERO)
    }

    fn check(&self, stop: &AtomicBool) -> Result<(), Stage> {
        if !self.live(stop) {
            return Err(Stage::Paused);
        }
        if self
            .single
            .is_some_and(|window| !privacy::manual::trigger::preview_allowed(window))
        {
            return Err(Stage::Paused);
        }
        if !self.startup_visible() {
            return Err(Stage::Blocked("启动上报已取消"));
        }
        if !self.vault.lock().is_ok_and(|v| {
            v.unchanged()
                && self
                    .startup
                    .as_ref()
                    .is_none_or(|resume| resume.current(&v))
        }) {
            return Err(Stage::Storage);
        }
        // Use the checked profile source captured at consent, even after the
        // window has closed. Appearance edits can change the file's revision
        // but must never silently change the cadence or any exclusion.
        if !(self.read_profile)().is_some_and(|p| {
            p.interval == self.interval
                && (!self.scope.any() || !p.rules_pending())
                && p.rules == self.rules
                && (self.single.is_some()
                    || !self.scope.screen
                    || self.screen_interval() == p.prefs.screenshot.interval())
        }) {
            return Err(Stage::Profile);
        }
        (self.desktop)()?;
        // Another sign-in session can revoke this installation's choice
        // during slow settings, desktop or legacy-process checks.
        if !self.remembered_current() {
            return Err(Stage::Storage);
        }
        if !self.live(stop)
            || !self.startup_visible()
            || self
                .single
                .is_some_and(|window| !privacy::manual::trigger::preview_allowed(window))
        {
            return Err(Stage::Paused);
        }
        Ok(())
    }
}

fn desktop() -> Result<(), Stage> {
    match conflict::check() {
        Conflict::Clear if !guard::available() => Err(Stage::Paused),
        Conflict::Clear => Ok(()),
        block => Err(Stage::Legacy(block)),
    }
}

// Recovery from a poisoned state always revokes the grant.
fn lock(state: &Mutex<Ledger>) -> MutexGuard<'_, Ledger> {
    state.lock().unwrap_or_else(|error| {
        let mut data = error.into_inner();
        data.halt(Stage::Paused);
        data
    })
}

/// An authorization decision is tied to a foreground window. A running
/// grant is independent of that window and retains only the session epoch.
pub struct Consent {
    pub scope: Scope,
    pub screen_interval: Option<u32>,
    pub epoch: u64,
    pub window: guard::Foreground,
    pub minutes: u32,
    pub startup: Option<(crate::vault::startup::Ticket, guard::PaintedArea)>,
}

impl Sharing {
    pub fn start(
        &mut self,
        origin: &str,
        key: &str,
        vault: Arc<Mutex<Vault>>,
        consent: Consent,
        profile: &Profile,
    ) -> bool {
        if !consent.valid_timing()
            || (consent.scope.screen
                && consent.screen_interval != profile.prefs.screenshot.interval())
        {
            return false;
        }
        let Consent {
            startup,
            scope,
            screen_interval,
            epoch,
            window,
            minutes,
        } = consent;
        if self.active()
            || epoch != guard::generation()
            || !crate::preferences::REPORT_SECONDS.contains(&profile.interval)
            || !matches!(minutes, 0 | 15 | 30 | 60)
            || protocol::origin(origin).as_deref() != Some(origin)
            || !protocol::valid_key(key)
            || (scope.any() && profile.rules_pending())
            || !profile.ready_to_share()
        {
            return false;
        }
        let Some(read_profile) = profile.share_reader() else {
            return false;
        };
        let startup = if let Some((ticket, area)) = startup {
            let Some(plan) = ticket.checked_plan(profile) else {
                return false;
            };
            if plan.minutes != minutes || plan.scope != scope || lock(&self.state).cooldown(origin)
            {
                return false;
            }
            // Device::start consumes the preflight for this exact ticket.
            // schedule() checks both records again before validation and dispatch.
            Some(Resume::new(ticket, plan.device_id, window, area))
        } else {
            None
        };
        let grant = Arc::new(Grant {
            startup,
            dispatched: AtomicBool::new(false),
            id: uuid::Uuid::new_v4(),
            scope,
            screen_timer: screen_interval.map(ScreenTimer::new),
            single: None,
            origin: origin.to_owned(),
            key: Zeroizing::new(key.to_owned()),
            vault,
            epoch,
            stop: Arc::new(AtomicBool::new(false)),
            scheduler: OnceLock::new(),
            start: Instant::now(),
            wall: SystemTime::now(),
            interval: profile.interval,
            rules: profile.rules.clone(),
            read_profile: Arc::new(read_profile),
            desktop,
            limit: (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60)),
        });
        // Even a local settings read can block while the user switches away.
        if !window.valid()
            || !guard::watch(&grant.stop, epoch)
            || !lock(&self.state).begin(grant.clone())
        {
            return false;
        }
        self.launch(grant)
    }

    fn launch(&mut self, grant: Arc<Grant>) -> bool {
        if grant.single.is_some() {
            return false;
        }
        if !publish_scope(&grant) {
            self.pause();
            return false;
        }
        let state = self.state.clone();
        if thread::Builder::new()
            .name("status-scheduler".into())
            .spawn(move || schedule(state, grant))
            .is_err()
        {
            self.pause();
            return false;
        }
        true
    }

    pub fn limited(&self, origin: &str) -> bool {
        lock(&self.state).cooldown(origin)
    }

    pub fn active(&self) -> bool {
        lock(&self.state).active()
    }

    pub fn snapshot(&self) -> Snapshot {
        lock(&self.state).snapshot()
    }

    pub fn retry(&mut self, id: uuid::Uuid) -> bool {
        lock(&self.state).retry(id)
    }

    pub fn cancel_unstarted(&mut self) {
        lock(&self.state).cancel_unstarted();
    }

    pub fn pause(&mut self) {
        lock(&self.state).pause();
    }

    pub fn clear(&mut self) {
        lock(&self.state).clear();
        #[cfg(windows)]
        crate::resident::notifications::forget();
    }

    /// User-requested exit only. Keep the original clocks and epoch, cancel the
    /// report first, then bound both preflight and the event to one total budget.
    pub fn exit(&mut self, tray: bool) {
        let started = Instant::now();
        #[cfg(windows)]
        crate::resident::notifications::shutdown();
        let Some(grant) = lock(&self.state).pause() else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        if !guard::watch(&stop, grant.epoch) {
            return;
        }
        if let Some(wait) = ExitWait::begin(grant, tray, stop, started) {
            wait.finish();
        }
    }
}

/// The shell may hand this bounded wait to GPUI. All credentials and the
/// actual operation stay on the worker, and dropping the wait cancels it.
pub(crate) struct ExitWait {
    deadline: Instant,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

impl ExitWait {
    fn begin(
        grant: Arc<Grant>,
        tray: bool,
        stop: Arc<AtomicBool>,
        started: Instant,
    ) -> Option<Self> {
        if grant.single.is_some() || !grant.dispatched.load(Ordering::Acquire) {
            return None;
        }
        let budget = grant.remaining().unwrap_or(EXIT_WAIT).min(EXIT_WAIT);
        let deadline = started + budget;
        if !grant.live(&stop) || Instant::now() >= deadline {
            return None;
        }
        let (done, wait) = mpsc::sync_channel(1);
        let signal = stop.clone();
        thread::Builder::new()
            .name("status-exit".into())
            .spawn(move || {
                if grant.live(&signal) && Instant::now() < deadline {
                    let _ = protocol::exit(&grant.origin, &grant.key, tray, &signal, || {
                        grant.check(&signal).is_ok() && Instant::now() < deadline
                    });
                }
                let _ = done.send(());
            })
            .ok()?;
        Some(Self {
            deadline,
            stop,
            done: wait,
        })
    }

    pub(crate) fn finish(self) {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let _ = self.done.recv_timeout(left);
    }
}

impl Drop for ExitWait {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.pause();
    }
}

// A new attempt is launched only once its predecessor has finished. During a
// slow request the scheduler still enforces expiry without a window or redraw.
fn schedule(state: Arc<Mutex<Ledger>>, grant: Arc<Grant>) {
    let _ = grant.scheduler.set(thread::current());
    if !allowed(&state, &grant, None) {
        return;
    }
    loop {
        let wait = {
            let mut data = lock(&state);
            if !data.current(&grant) {
                return;
            }
            data.wait()
        };
        let tick = || {
            grant
                .remaining()
                .unwrap_or(Duration::MAX)
                .min(Duration::from_secs(1))
        };
        if !wait.is_zero() {
            thread::park_timeout(wait.min(tick()));
            continue;
        }
        let (send, receive) = mpsc::sync_channel(1);
        let (shared, task) = (state.clone(), grant.clone());
        let _ = thread::Builder::new()
            .name("status-attempt".into())
            .spawn(move || {
                let result = attempt(&shared, &task);
                let _ = send.send(result);
            });
        loop {
            let response = receive.recv_timeout(tick());
            let mut data = lock(&state);
            if !data.current(&grant) {
                return;
            }
            match response {
                Ok(result) => {
                    data.finish(result);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    data.halt(Stage::Paused);
                    return;
                }
            }
        }
    }
}

fn allowed(
    state: &Mutex<Ledger>,
    grant: &Arc<Grant>,
    report: Option<(Inclusion, Instant)>,
) -> bool {
    let check = grant.check(&grant.stop);
    let mut data = lock(state);
    if !data.current(grant) {
        return false;
    }
    if let Err(reason) = check {
        data.halt(reason);
        return false;
    }
    if let Some((sent, sampled)) = report {
        // Recheck freshness after potentially slow local and client setup.
        if sampled.elapsed() >= Duration::from_secs(u64::from(grant.interval).min(10)) {
            data.halt(Stage::Blocked("读数已过期，请重新授权"));
            return false;
        }
        data.dispatch(sent);
    }
    true
}

fn attempt(state: &Mutex<Ledger>, g: &Arc<Grant>) -> Result<ImageStatus, Error> {
    let checked = || allowed(state, g, None);
    if !checked() {
        return Err(Error::Cancelled);
    }
    let result = g.validate_device(state, checked).and_then(|device_id| {
        let same_device = lock(state).accept_device(g, device_id);
        if !same_device || !checked() {
            return Err(Error::Cancelled);
        }
        let retry = lock(state).retrying();
        let base = basic()?;
        let sampled = Instant::now();
        let (extra, sent) = g
            .collect(retry, || lock(state).current(g))
            .ok_or(Error::Cancelled)?;
        protocol::report(&g.origin, &g.key, device_id, base, extra, &g.stop, || {
            allowed(state, g, Some((sent, sampled)))
        })
    });
    if checked() {
        result
    } else {
        Err(Error::Cancelled)
    }
}

#[cfg(all(windows, not(test)))]
fn basic() -> Result<Basic, Error> {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: the API writes to the sized output. Both input tick counts
    // use the same wrapping 32-bit millisecond clock.
    let away = unsafe {
        if GetLastInputInfo(&mut input) == 0 {
            return Err(Error::Identity);
        }
        GetTickCount().wrapping_sub(input.dwTime) >= 300_000
    };
    let status = crate::power_status::read();
    Ok(Basic {
        away,
        battery: status.battery,
        charging: status.charging,
        screen: status.screen,
    })
}

#[cfg(not(any(test, windows)))]
fn basic() -> Result<Basic, Error> {
    Err(Error::Identity)
}

#[cfg(test)]
fn basic() -> Result<Basic, Error> {
    Ok(Basic {
        away: false,
        battery: Some(73),
        charging: Some(true),
        screen: Some("on"),
    })
}
