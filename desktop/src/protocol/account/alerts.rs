//! A short-lived, receive-only transport. Enrollment and removal use the
//! signed-in account. The agent credential can call only two fixed GETs.
use super::{Access, Cooldown, Error, Request, follows::Problem, token};
use serde::Deserialize;
use serde_json::value::RawValue as Raw;
use std::{
    sync::{Arc, Weak, atomic::AtomicBool},
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

mod receive;
use receive::{Binding, Fault, Progress, Receiver};

pub(in crate::protocol) const MAX_REPLY: usize = receive::MAX_BODY;

#[derive(Clone, Copy)]
pub(in crate::protocol) enum Route {
    Enroll(Uuid),
    Revoke(Uuid),
    Bootstrap,
    Events(u64),
}

impl Route {
    pub(in crate::protocol) fn cooldown(self) -> &'static Cooldown {
        static ENROLL: Cooldown = Cooldown::new();
        static REVOKE: Cooldown = Cooldown::new();
        static READ: Cooldown = Cooldown::new();
        match self {
            Self::Enroll(_) => &ENROLL,
            Self::Revoke(_) => &REVOKE,
            Self::Bootstrap | Self::Events(_) => &READ,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    Session,
    Denied,
    Disabled,
    Invalid,
    Network(u64),
    Limited(u64),
    Reset,
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Unauthorized => Self::Denied,
            Fault::Disabled | Fault::Unsupported => Self::Disabled,
            Fault::Stale => Self::Reset,
            Fault::Limited => Self::Limited(60),
            Fault::Offline => Self::Network(0),
            Fault::Limit | Fault::Invalid => Self::Invalid,
        }
    }
}

fn failed(issue: Problem) -> Failure {
    match issue {
        Problem::Transport(Error::Cancelled) => Failure::Cancelled,
        Problem::Transport(Error::Network) => Failure::Network(0),
        Problem::Transport(Error::Unavailable(wait)) => Failure::Network(wait),
        Problem::Transport(Error::Limited(wait)) => Failure::Limited(wait),
        Problem::Forbidden | Problem::Expired => Failure::Denied,
        Problem::Disabled | Problem::Unsupported => Failure::Disabled,
        _ => Failure::Invalid,
    }
}

fn object<'a, T: Deserialize<'a>>(raw: &'a Raw) -> Result<T, Failure> {
    if !raw.get().starts_with('{') {
        return Err(Failure::Invalid);
    }
    serde_json::from_str(raw.get()).map_err(|_| Failure::Invalid)
}

fn data(body: &[u8]) -> Result<&Raw, Failure> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope<'a> {
        success: bool,
        #[serde(borrow)]
        data: &'a Raw,
    }
    let envelope: Envelope =
        object(serde_json::from_slice::<&Raw>(body).map_err(|_| Failure::Invalid)?)?;
    envelope
        .success
        .then_some(envelope.data)
        .ok_or(Failure::Invalid)
}

pub struct Login {
    site: String,
    uid: i32,
    expires: i64,
    since: Instant,
    lifetime: Duration,
    access: Weak<Zeroizing<String>>,
}

impl Access {
    pub(crate) fn alert_login(&self) -> Login {
        let remaining = self.expires.saturating_sub(crate::account::now()).max(0) as u64;
        Login {
            site: self.origin.clone(),
            uid: self.uid,
            expires: self.expires,
            since: Instant::now(),
            lifetime: Duration::from_secs(remaining),
            access: Arc::downgrade(&self.secret),
        }
    }
}

impl Login {
    pub fn current(&self, margin: u64) -> bool {
        self.access.strong_count() > 0
            && self.expires > crate::account::now().saturating_add(margin as i64)
            && self
                .since
                .elapsed()
                .saturating_add(Duration::from_secs(margin))
                < self.lifetime
    }

    pub fn enroll(
        &self,
        installation: Uuid,
        stop: &AtomicBool,
        dispatch: impl FnOnce() -> bool,
        sent: &mut bool,
    ) -> Result<Agent, Failure> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Grant<'a> {
            #[serde(borrow)]
            device: &'a Raw,
            agent_token: &'a str,
            scopes: [&'a str; 4],
        }
        #[derive(Deserialize)]
        struct Device<'a> {
            id: i32,
            purpose: &'a str,
        }
        let access = self.access.upgrade().ok_or(Failure::Session)?;
        let reply = Request::alert(
            &access,
            &self.site,
            Route::Enroll(installation),
            stop,
            || {
                *sent = self.current(20) && dispatch();
                *sent
            },
        );
        drop(access);
        if matches!(
            reply,
            Err(Problem::Disabled | Problem::Transport(Error::Limited(_)))
        ) {
            *sent = false;
        }
        let reply = reply.map_err(failed)?;
        if matches!(reply.status, 400 | 401 | 403 | 404 | 405 | 409 | 410) {
            *sent = false;
            return Err(if matches!(reply.status, 404 | 405 | 410) {
                Failure::Disabled
            } else {
                Failure::Denied
            });
        }
        if reply.status != 201 {
            return Err(Failure::Invalid);
        }
        let grant: Grant = object(data(&reply.body)?)?;
        let device: Device = object(grant.device)?;
        if device.id <= 0
            || device.purpose != "activity"
            || !token(grant.agent_token, 4096)
            || ![
                "events:read",
                "bootstrap:read",
                "presence:write",
                "snapshot:write",
            ]
            .iter()
            .all(|scope| grant.scopes.contains(scope))
        {
            return Err(Failure::Invalid);
        }
        let binding = Binding::new(&self.site, self.uid, device.id)?;
        Ok(Agent {
            site: self.site.clone(),
            binding,
            device: device.id,
            key: Zeroizing::new(grant.agent_token.to_owned()),
        })
    }

    pub fn revoke(
        &self,
        installation: Uuid,
        stop: &AtomicBool,
        dispatch: impl FnOnce() -> bool,
    ) -> Result<(), Failure> {
        #[derive(Deserialize)]
        struct Removed {
            revoked: u32,
        }
        let access = self.access.upgrade().ok_or(Failure::Session)?;
        let reply = Request::alert(
            &access,
            &self.site,
            Route::Revoke(installation),
            stop,
            || self.current(0) && dispatch(),
        )
        .map_err(failed)?;
        drop(access);
        if reply.status == 401 || reply.status == 403 {
            return Err(Failure::Session);
        }
        let removed: Removed = object(data(&reply.body)?)?;
        if reply.status == 200 && removed.revoked == 1 {
            Ok(())
        } else {
            Err(Failure::Invalid)
        }
    }
}

pub struct Agent {
    site: String,
    binding: Binding,
    pub device: i32,
    key: Zeroizing<String>,
}

pub struct Stream(Receiver);

impl Agent {
    pub fn belongs(&self, login: &Login) -> bool {
        self.binding.matches(&login.site, login.uid, self.device)
    }

    fn read(
        &self,
        route: Route,
        stop: &AtomicBool,
        valid: impl Fn() -> bool,
    ) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let reply = Request::alert(&self.key, &self.site, route, stop, valid).map_err(failed)?;
        match reply.status {
            200 => Ok(reply.body),
            401 | 403 => Err(Failure::Denied),
            404 | 405 | 410 => Err(Failure::Disabled),
            _ => Err(Failure::Invalid),
        }
    }

    pub fn start(&self, stop: &AtomicBool, valid: impl Fn() -> bool) -> Result<Stream, Failure> {
        let body = self.read(Route::Bootstrap, stop, valid)?;
        Ok(Stream(Receiver::start(self.binding, 200, &body)?))
    }

    pub fn poll(
        &self,
        stream: &mut Stream,
        stop: &AtomicBool,
        valid: impl Fn() -> bool,
        refresh_rules: bool,
        mut announce: impl FnMut(i32),
    ) -> Result<(), Failure> {
        let receiver = &mut stream.0;
        let connection = receiver.connection().ok_or(Failure::Reset)?;
        if refresh_rules {
            let body = self.read(Route::Bootstrap, stop, &valid)?;
            receiver.renew_rules(&body)?;
        }
        // Bound one catch-up pass, even if a remote page always promises more.
        for _ in 0..8 {
            let body = self.read(Route::Events(receiver.cursor()), stop, &valid)?;
            match receiver.poll(connection, 200, &body)? {
                Progress::Idle => return Ok(()),
                Progress::Reset => return Err(Failure::Reset),
                Progress::More => continue,
                Progress::Verify(review) => {
                    let latest = self.read(Route::Bootstrap, stop, &valid)?;
                    receiver.verify(review, 200, &latest, |notice| {
                        if valid() {
                            announce(notice.target_id);
                        }
                    })?;
                    return Ok(());
                }
            }
        }
        Err(Failure::Reset)
    }
}
