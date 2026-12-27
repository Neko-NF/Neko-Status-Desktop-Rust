//! Explorer calls stay on the notification icon's owner thread. Never hold
//! the mailbox lock across a system call or while waiting for the UI.
use super::{Delivery, Entry, FRESH, Feed, Notice, Request};
use crate::{
    desktop_guard as guard,
    monitor::{Metric, Sample},
    resident::tray::ICON_ID,
};
use std::{
    sync::{Mutex, MutexGuard, mpsc},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::HWND, UI::Shell::*};

static FEED: Mutex<Feed> = Mutex::new(Feed::new());

fn feed() -> MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn configure(enabled: bool, quiet: bool) {
    if feed().configure(enabled, quiet) {
        wake();
    }
}

pub fn shutdown() {
    // Never wait for Explorer before cancelling an outgoing report.
    feed().configure(false, false);
}

pub fn recent() -> Vec<Entry> {
    feed().recent(Instant::now())
}

pub fn changed() -> bool {
    feed().changed
}

pub fn hold() {
    feed().hold();
    wake();
}

pub fn forget() {
    feed().forget();
    wake();
}

pub fn service(notice: Notice, epoch: u64) {
    feed().transition(Instant::now(), epoch, guard::generation(), notice);
}

pub fn received_activity(tag: uuid::Uuid, epoch: u64, current: impl FnOnce() -> bool) {
    if guard::closing() || !guard::available() {
        return;
    }
    {
        let mut f = feed();
        if epoch != guard::generation() || !current() {
            return;
        }
        f.receive(Instant::now(), epoch, tag);
    }
    wake();
}

pub fn withdraw_activity(tag: uuid::Uuid) {
    feed().withdraw_activity(tag);
    wake();
}

pub fn pause_from_tray() {
    feed().tray_pause = Some((guard::generation(), Instant::now()));
    guard::interrupt();
}

fn wake() {
    #[cfg(not(test))]
    crate::resident::tray_changed();
}

pub fn observe(sample: &Sample) {
    feed().observe(
        Instant::now(),
        guard::generation(),
        sample.value(Metric::Cpu),
        sample.value(Metric::Memory),
    );
}

pub fn clicked(lp: isize) -> bool {
    lp == ((ICON_ID << 16) | NIN_BALLOONUSERCLICK) as isize
}

fn policy(query_result: i32, state: QUERY_USER_NOTIFICATION_STATE) -> Result<(), Delivery> {
    if query_result != 0 {
        return Err(Delivery::Unknown);
    }
    match state {
        QUNS_ACCEPTS_NOTIFICATIONS => Ok(()),
        QUNS_NOT_PRESENT
        | QUNS_BUSY
        | QUNS_QUIET_TIME
        | QUNS_RUNNING_D3D_FULL_SCREEN
        | QUNS_PRESENTATION_MODE
        | QUNS_APP => Err(Delivery::Quiet),
        _ => Err(Delivery::Unknown),
    }
}

fn payload(sink: HWND, notice: Option<Notice>) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: sink,
        uID: ICON_ID,
        uFlags: NIF_INFO,
        ..Default::default()
    };
    if let Some(notice) = notice {
        data.uFlags |= NIF_REALTIME;
        data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME | NIIF_NOSOUND;
        let (title, body) = notice.text();
        for (slot, unit) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
            *slot = unit;
        }
        for (slot, unit) in data.szInfo.iter_mut().zip(body.encode_utf16()) {
            *slot = unit;
        }
    }
    data
}

fn submit(sink: HWND, notice: Option<Notice>) -> bool {
    let data = payload(sink, notice);
    // SAFETY: only the icon owner calls this on its thread. Fixed, terminated
    // UTF-16 fields live across the synchronous call. An empty body withdraws.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
}

#[derive(Clone, Copy)]
pub struct Click(Request);

impl Click {
    pub fn activity(self) -> Option<uuid::Uuid> {
        self.0.notice.activity()
    }

    pub fn valid(self) -> bool {
        !guard::closing() && guard::available() && self.current()
    }

    fn current(self) -> bool {
        feed().current(
            self.0,
            Instant::now(),
            guard::generation(),
            Duration::from_secs(120),
        )
    }
}

// Recheck another session's opt-out without holding up WTS, Pause or Quit.
// One bounded read at a time, only when a notification would be submitted.
struct Check {
    request: Request,
    done: mpsc::Receiver<Option<bool>>,
}

impl Check {
    fn start(request: Request) -> Option<Self> {
        let (send, done) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("notice-settings".into())
            .spawn(move || {
                let result = crate::preferences::Profile::notifications_allowed();
                if send.send(result).is_ok() {
                    wake();
                }
            })
            .ok()?;
        Some(Self { request, done })
    }
}

#[derive(Default)]
pub struct Shell {
    active: Option<Click>,
    check: Option<Check>,
}

impl Shell {
    pub fn restart(&mut self) {
        self.active = None;
        feed().invalidate();
    }

    pub fn disconnect(&mut self) {
        self.active = None;
    }

    pub fn click(&mut self) -> Option<Click> {
        self.active.take().filter(|click| click.valid())
    }

    pub fn pump(&mut self, sink: HWND, tray: bool) {
        if self.active.is_some_and(|click| !click.valid()) {
            self.active = None;
            submit(sink, None);
        }
        if let Some(check) = self.check.take() {
            let req = check.request;
            let current = feed().can_check(req, Instant::now(), guard::generation());
            let result = match check.done.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.check = Some(check);
                    // One read and at most one waiting event. A newer service
                    // error gets its own check once this worker returns.
                    let mut feed = feed();
                    if !current || !tray {
                        feed.result(req, Delivery::Local);
                    }
                    feed.expire(Instant::now(), guard::generation());
                    return;
                }
                _ if !current => Delivery::Local,
                _ if !tray => Delivery::Unavailable,
                result => {
                    let decision = feed().review(
                        req,
                        Instant::now(),
                        guard::generation(),
                        result.ok().flatten(),
                    );
                    match decision {
                        Ok(()) => self.request(sink, req),
                        Err(reason) => reason,
                    }
                }
            };
            feed().result(req, result);
        }
        let Some(req) = feed().take(Instant::now(), guard::generation()) else {
            return;
        };
        if !tray {
            feed().result(req, Delivery::Unavailable);
        } else if guard::closing() || !guard::available() {
            feed().result(req, Delivery::Quiet);
        } else {
            self.check = Check::start(req);
            if self.check.is_none() {
                feed().result(req, Delivery::Unknown);
            }
        }
    }

    fn request(&mut self, sink: HWND, req: Request) -> Delivery {
        let mut state = 0;
        // SAFETY: the shell writes a single enum into an initialized local.
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        if let Err(outcome) = policy(hr, state) {
            return outcome;
        }
        if guard::closing() || !guard::available() {
            return Delivery::Quiet;
        }
        if !feed().current(req, Instant::now(), guard::generation(), FRESH) {
            return Delivery::Local;
        }
        if !submit(sink, Some(req.notice)) {
            return Delivery::Failed;
        }
        // Explorer accepted the request. This does not prove display. A lock,
        // pause or opt-out can arrive while Explorer is processing it.
        let click = Click(req);
        if click.valid() {
            self.active = Some(click);
        } else {
            self.active = None;
            submit(sink, None);
        }
        Delivery::Submitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accept_known_ready_state_and_icon_v4_user_click() {
        assert_eq!(policy(0, QUNS_ACCEPTS_NOTIFICATIONS), Ok(()));
        for state in [
            QUNS_NOT_PRESENT,
            QUNS_BUSY,
            QUNS_QUIET_TIME,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
            QUNS_APP,
        ] {
            assert_eq!(policy(0, state), Err(Delivery::Quiet));
        }
        assert_eq!(policy(0, 0), Err(Delivery::Unknown));
        assert_eq!(
            policy(-1, QUNS_ACCEPTS_NOTIFICATIONS),
            Err(Delivery::Unknown)
        );
        assert!(clicked(((ICON_ID << 16) | NIN_BALLOONUSERCLICK) as isize));
        assert!(!clicked(NIN_BALLOONUSERCLICK as isize));
        for msg in [
            NIN_SELECT,
            NIN_BALLOONSHOW,
            NIN_BALLOONHIDE,
            NIN_BALLOONTIMEOUT,
        ] {
            assert!(!clicked(((ICON_ID << 16) | msg) as isize));
        }
    }

    #[test]
    fn requests_are_quiet_and_never_modify_icon_state() {
        let sink = std::ptr::null_mut();
        let data = payload(sink, Some(Notice::Memory));
        assert_eq!(data.uFlags, NIF_INFO | NIF_REALTIME);
        assert_eq!(
            data.dwInfoFlags,
            NIIF_INFO | NIIF_RESPECT_QUIET_TIME | NIIF_NOSOUND
        );
        assert_eq!(data.uID, ICON_ID);
        assert_eq!(data.szInfoTitle[0], '内' as u16);
        let clear = payload(sink, None);
        assert_eq!(clear.uFlags, NIF_INFO);
        assert!(clear.szInfo.iter().all(|v| *v == 0));
    }
}
