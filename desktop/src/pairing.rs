//! Isolated pairing rehearsal. The only possible peer is our own synthetic fixture.
//! No input fields, real identity, persistent store, report or grant are involved.
#[path = "pairing/fixture.rs"]
mod fixture;

use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use uuid::Uuid;

const LOGIN: &str = "/api/auth/login";
const KEY: &str = "/api/auth/device-key";
const LOGOUT: &str = "/api/auth/logout";
// SHA-256 of the fixed handbook fixture, never derived from the current computer.
const FINGERPRINT: &str = "c0aaa52662e17ef850a5e047c91a0bfd7741ba109c485f0aff02bcca3037e2fd";
const WAIT: Duration = Duration::from_secs(20);
const CLICK_GUARD: Duration = Duration::from_millis(500);
type Result<T> = std::result::Result<T, ()>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    Local,
    Checking,
    Candidate,
    Paired,
    Expired,
    Failed,
}

struct Device {
    origin: SocketAddr,
    // Deliberately no Debug, serialization, public accessor or sharing operation.
    _key: String,
}

enum Event {
    Verified(SocketAddr),
    Accepted(Device),
    Expired,
}

struct Operation {
    stopped: Arc<AtomicBool>,
    confirm: Sender<()>,
    events: Receiver<Event>,
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // Dropping the channels also releases a waiting worker and discards late replies.
    }
}

#[derive(Default)]
pub struct Lab {
    status: Status,
    op: Option<Operation>,
    pending_origin: Option<SocketAddr>,
    paired: Option<(Device, Instant)>,
}

impl Lab {
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn origin(&self) -> Option<String> {
        self.paired
            .as_ref()
            .map(|(device, _)| device.origin)
            .or(self.pending_origin)
            .map(|addr| format!("http://{addr}"))
    }

    pub fn start(&mut self) {
        if self.op.is_some() || self.paired.is_some() {
            return;
        }
        let (confirm, decision) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stopped);
        let worker = thread::Builder::new()
            .name("pair-lab".into())
            .spawn(move || {
                let _ = run(&cancel, out, decision);
            });
        if worker.is_ok() {
            self.op = Some(Operation {
                stopped,
                confirm,
                events,
            });
            self.status = Status::Checking;
        } else {
            self.status = Status::Failed;
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(op) = &self.op else { return false };
        let mut changed = false;
        loop {
            match op.events.try_recv() {
                Ok(Event::Verified(origin)) => {
                    self.pending_origin = Some(origin);
                    self.status = Status::Candidate;
                    changed = true;
                }
                Ok(Event::Accepted(device)) => {
                    self.paired = Some((device, Instant::now()));
                    self.status = Status::Paired;
                    break;
                }
                Ok(Event::Expired) => {
                    self.status = Status::Expired;
                    break;
                }
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Disconnected) => {
                    self.status = Status::Failed;
                    break;
                }
            }
        }
        self.op = None;
        self.pending_origin = None;
        true
    }

    pub fn confirm(&mut self) {
        if let Some(op) = &self.op
            && self.status == Status::Candidate
        {
            // A single decision goes to this operation only. The worker rechecks both clocks.
            self.status = Status::Checking;
            let _ = op.confirm.send(());
        }
    }

    pub fn cancel(&mut self) {
        if self
            .paired
            .as_ref()
            .is_some_and(|(_, accepted)| accepted.elapsed() < CLICK_GUARD)
        {
            return;
        }
        *self = Self::default();
    }
}

struct Window {
    monotonic: Instant,
    wall: SystemTime,
}

impl Window {
    fn current(&self) -> bool {
        self.monotonic.elapsed() < WAIT && self.wall.elapsed().is_ok_and(|age| age < WAIT)
    }
}

fn run(stop: &AtomicBool, out: Sender<Event>, decision: Receiver<()>) -> Result<()> {
    static INSTANCE: OnceLock<Uuid> = OnceLock::new();
    let id = INSTANCE.get_or_init(Uuid::new_v4).to_string();
    let password = Uuid::new_v4().to_string();
    let mut server = fixture::Server::new(&id, &password, stop)?;
    let device = Device {
        origin: server.address(),
        _key: exchange(&id, &password, stop, |path, bearer, body| {
            server.post(path, bearer, body)
        })?,
    };
    drop(server);
    drop(password);
    let window = Window {
        monotonic: Instant::now(),
        wall: SystemTime::now(),
    };
    if stop.load(Ordering::Acquire) {
        return Err(());
    }
    out.send(Event::Verified(device.origin)).map_err(|_| ())?;
    // Expire even if the UI stops polling. The candidate secret never enters a view.
    let outcome = loop {
        let decision = decision.recv_timeout(Duration::from_millis(100));
        if stop.load(Ordering::Acquire) {
            return Err(());
        }
        if !window.current() {
            break Event::Expired;
        }
        match decision {
            Ok(()) => break Event::Accepted(device),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(()),
        }
    };
    out.send(outcome).map_err(|_| ())
}

fn token(value: &Value, limit: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| (1..=limit).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic()))
}

fn positive(reply: &Value) -> bool {
    reply["success"] == true
        && ["ok", "accepted"]
            .iter()
            .all(|key| reply.get(key).is_none_or(|v| v == true))
}

fn exchange(
    instance: &str,
    password: &str,
    stop: &AtomicBool,
    mut post: impl FnMut(&'static str, Option<&str>, Value) -> Result<Value>,
) -> Result<String> {
    if stop.load(Ordering::Acquire) {
        return Err(());
    }
    let login = post(
        LOGIN,
        None,
        json!({
            "username": "Fixture", "password": password,
            "clientInstanceId": instance, "clientVersion": env!("CARGO_PKG_VERSION"),
        }),
    )?;
    let result = (|| {
        if !positive(&login) || login["user"]["id"].is_null() || stop.load(Ordering::Acquire) {
            return Err(());
        }
        let access = if login["accessToken"].is_null() {
            &login["token"]
        } else {
            &login["accessToken"]
        };
        let key = post(
            KEY,
            Some(token(access, 8192).ok_or(())?),
            json!({
                "deviceName": "Fixture", "platform": "Windows", "deviceFingerprint": FINGERPRINT,
            }),
        )?;
        if !positive(&key) || !key["warning"].is_null() || !key["takeoverRequired"].is_null() {
            return Err(());
        }
        token(&key["deviceKey"], 2048).map(str::to_owned).ok_or(())
    })();
    if let Some(refresh) = token(&login["refreshToken"], 8192)
        && !stop.load(Ordering::Acquire)
    {
        let _ = post(LOGOUT, None, json!({ "refreshToken": refresh }));
    }
    if stop.load(Ordering::Acquire) {
        Err(())
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(lab: &mut Lab, goal: Status) {
        let until = Instant::now() + Duration::from_secs(5);
        while lab.status() != goal && Instant::now() < until {
            lab.poll();
            assert_ne!(lab.status(), Status::Failed);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lab.status(), goal);
    }

    #[test]
    fn loopback_requires_explicit_confirmation_and_never_resumes() {
        let mut lab = Lab::default();
        lab.start();
        lab.confirm(); // Cannot confirm an unseen result.
        wait(&mut lab, Status::Candidate);
        assert!(lab.origin().unwrap().starts_with("http://127.0.0.1:"));
        assert!(lab.paired.is_none());
        lab.confirm();
        lab.confirm();
        wait(&mut lab, Status::Paired);
        lab.cancel(); // Same button location still protected against a double click.
        assert_eq!(lab.status(), Status::Paired);
        lab.paired.as_mut().unwrap().1 -= CLICK_GUARD;
        lab.cancel();
        assert_eq!(lab.status(), Status::Local);
        assert!(lab.origin().is_none());
        assert_eq!(Lab::default().status(), Status::Local);
    }

    #[test]
    fn old_accept_cannot_complete_a_reopened_form() {
        let mut lab = Lab::default();
        lab.start();
        wait(&mut lab, Status::Candidate);
        lab.confirm();
        lab.cancel();
        lab.start();
        wait(&mut lab, Status::Candidate);
        assert!(lab.paired.is_none());
        lab.cancel();
        assert!(!lab.poll());
        assert_eq!(lab.status(), Status::Local);
    }

    #[test]
    fn either_deadline_or_clock_rollback_invalidates_the_candidate() {
        let mut window = Window {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        };
        assert!(window.current());
        window.wall -= WAIT;
        assert!(!window.current());
        window.wall = SystemTime::now() + WAIT;
        assert!(!window.current());
        window.wall = SystemTime::now();
        window.monotonic -= WAIT;
        assert!(!window.current());
    }

    #[test]
    fn invalid_key_still_logs_out_but_cancellation_stops_all_later_requests() {
        for cancel in [false, true] {
            let stop = AtomicBool::new(false);
            let mut calls = Vec::new();
            let result = exchange("fixture", "fixture", &stop, |path, bearer, body| {
                calls.push(path);
                match path {
                    LOGIN => Ok(
                        json!({"success":true,"token":"fixture","refreshToken":"temporary","user":{"id":7}}),
                    ),
                    KEY => {
                        assert!(bearer.is_some());
                        stop.store(cancel, Ordering::Release);
                        Ok(json!({"success":true,"deviceKey":"fixture","warning":"conflict"}))
                    }
                    LOGOUT => {
                        assert!(bearer.is_none() && body.get("refreshToken").is_some());
                        Err(())
                    }
                    _ => unreachable!(),
                }
            });
            assert!(result.is_err());
            if cancel {
                assert_eq!(calls, [LOGIN, KEY]);
            } else {
                assert_eq!(calls, [LOGIN, KEY, LOGOUT]);
            }
        }
        assert!(!positive(&json!({"success":"true"})));
        assert!(!positive(&json!({"success":true,"accepted":false})));
        assert!(!positive(&json!({"success":true,"ok":1})));
        assert!(token(&json!("one two"), 2048).is_none());
    }
}
