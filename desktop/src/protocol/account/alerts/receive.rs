//! Receive-only Activity v1 state. The caller owns transport, cancellation,
//! the current account and permission checks. No account, device or agent
//! credential, display string, thumbnail or raw event is kept here.
mod wire;

use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

pub use wire::MAX_BODY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Invalid,
    Limit,
    Disabled,
    Unsupported,
    Unauthorized,
    Limited,
    Offline,
    Stale,
}

type Result<T> = std::result::Result<T, Fault>;

/// Mint only after explicit opt-in and a new enrollment or sign-in. A later
/// sign-in at the same origin with the same numeric ids gets a distinct nonce.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    account: i32,
    device: i32,
    site: [u8; 32],
    generation: Uuid,
}

impl Binding {
    /// The transport has already validated and canonicalized the origin.
    pub fn new(origin: &str, account: i32, activity_device: i32) -> Result<Self> {
        if origin.is_empty() || account <= 0 || activity_device <= 0 {
            return Err(Fault::Invalid);
        }
        Ok(Self {
            account,
            device: activity_device,
            site: Sha256::digest(origin).into(),
            generation: Uuid::new_v4(),
        })
    }

    pub fn matches(&self, origin: &str, account: i32, activity_device: i32) -> bool {
        self.account == account
            && self.device == activity_device
            && self.site == <[u8; 32]>::from(Sha256::digest(origin))
    }
}

/// Capture before starting a request. Never relabel a late callback.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Connection(Uuid);

pub struct Review {
    connection: Connection,
    cursor: u64,
    issued: Instant,
    wall: SystemTime,
}

pub enum Progress {
    Idle,
    More,
    Verify(Review),
    Reset,
}

/// Hand directly to the local notification gate. No externally supplied
/// text, URLs or launch arguments are passed through.
pub struct Notice {
    pub target_id: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Rule {
    target: i32,
    id: Uuid,
    app: [u8; 32],
}

struct Candidate {
    session: Uuid,
    created: u64,
}

struct Snapshot {
    cursor: u64,
    now: u64,
    rules: HashSet<Rule>,
    active: HashSet<(i32, [u8; 32], Uuid)>,
}

pub struct Receiver {
    binding: Binding,
    connection: Option<Connection>,
    cursor: u64,
    server_time: u64,
    rules: HashSet<Rule>,
    pending: HashMap<Rule, Candidate>,
    more: bool,
    muted: bool,
}

impl Receiver {
    /// Start at the server's current head. Never toast bootstrap.latestEvent.
    pub fn start(binding: Binding, status: u16, body: &[u8]) -> Result<Self> {
        let snapshot = wire::bootstrap(binding, status, body)?;
        Ok(Self {
            binding,
            connection: Some(Connection(Uuid::new_v4())),
            cursor: snapshot.cursor,
            server_time: snapshot.now,
            rules: snapshot.rules,
            pending: HashMap::new(),
            more: false,
            muted: false,
        })
    }

    pub fn connection(&self) -> Option<Connection> {
        self.connection
    }
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    pub fn renew_rules(&mut self, body: &[u8]) -> Result<()> {
        let snapshot = wire::bootstrap(self.binding, 200, body)?;
        if snapshot.cursor < self.cursor || snapshot.now < self.server_time {
            self.stop();
            return Err(Fault::Stale);
        }
        self.rules = snapshot.rules;
        self.server_time = snapshot.now;
        self.pending.retain(|rule, _| self.rules.contains(rule));
        Ok(())
    }

    /// Muting still consumes checkpoints. Unmute via an explicit fresh start
    /// to avoid notifying for events queued during silence.
    pub fn mute(&mut self) {
        self.muted = true;
        self.pending.clear();
    }

    /// Call before logout, account/site or rule changes, disabling, or lock.
    pub fn stop(&mut self) {
        self.mute();
        self.connection = None;
        self.rules.clear();
        self.cursor = 0;
        self.more = false;
    }

    fn check(&self, connection: Connection) -> Result<()> {
        (self.connection == Some(connection))
            .then_some(())
            .ok_or(Fault::Stale)
    }

    fn failed<T>(&mut self, why: Fault) -> Result<T> {
        if !matches!(why, Fault::Offline | Fault::Limited | Fault::Stale) {
            self.stop();
        }
        Err(why)
    }

    pub fn poll(&mut self, connection: Connection, status: u16, body: &[u8]) -> Result<Progress> {
        self.check(connection)?;
        self.accept(wire::page(status, body))
    }

    fn accept(&mut self, packet: Result<wire::Packet>) -> Result<Progress> {
        use wire::{Change, Packet};
        let batch = match packet {
            Err(reason) => return self.failed(reason),
            Ok(Packet::Reset) => {
                self.stop();
                return Ok(Progress::Reset);
            }
            Ok(Packet::Events(batch)) => batch,
        };
        if batch.cursor < self.cursor || (batch.more && batch.cursor == self.cursor) {
            return Err(Fault::Stale);
        }
        // Every item, order constraint and envelope was parsed before mutation.
        for (id, change) in batch.items {
            if id <= self.cursor {
                continue;
            }
            match change {
                Change::Entered(rule, candidate) if !self.muted && self.rules.contains(&rule) => {
                    self.pending.insert(rule, candidate);
                }
                Change::Entered(..) | Change::Skip => (),
                Change::Ended(rule, session) => {
                    if self
                        .pending
                        .get(&rule)
                        .is_some_and(|item| item.session == session)
                    {
                        self.pending.remove(&rule);
                    }
                }
                Change::Hidden(target, app) => {
                    self.pending
                        .retain(|rule, _| rule.target != target || rule.app != app);
                }
                Change::Revoked(target) => {
                    self.pending.retain(|rule, _| rule.target != target);
                    self.rules.retain(|rule| rule.target != target);
                }
            }
        }
        self.cursor = batch.cursor;
        self.more = batch.more;
        Ok(self.next_step())
    }

    pub fn next_step(&self) -> Progress {
        if self.more {
            return Progress::More;
        }
        if let Some(connection) = self.connection
            && !self.pending.is_empty()
        {
            return Progress::Verify(Review {
                connection,
                cursor: self.cursor,
                issued: Instant::now(),
                wall: SystemTime::now(),
            });
        }
        Progress::Idle
    }

    /// Check just the pending entries against a *new* bootstrap before display.
    /// A rule deletion can be silent. Never use latestEventId to skip events
    /// that arrived while this request was outstanding.
    pub fn verify(
        &mut self,
        review: Review,
        status: u16,
        body: &[u8],
        mut notify: impl FnMut(Notice),
    ) -> Result<usize> {
        self.check(review.connection)?;
        let fresh = || {
            let limit = Duration::from_secs(10);
            review.issued.elapsed() < limit && review.wall.elapsed().is_ok_and(|d| d < limit)
        };
        if self.more
            || self.muted
            || self.pending.is_empty()
            || self.cursor != review.cursor
            || !fresh()
        {
            return Err(Fault::Stale);
        }
        let snapshot = match wire::bootstrap(self.binding, status, body) {
            Ok(s) => s,
            Err(e) => return self.failed(e),
        };
        if snapshot.cursor < review.cursor || snapshot.now < self.server_time {
            self.stop();
            return Err(Fault::Stale);
        }
        self.server_time = snapshot.now;
        self.rules.retain(|rule| snapshot.rules.contains(rule));
        let mut count = 0;
        for (rule, item) in self.pending.drain() {
            if fresh()
                && self.rules.contains(&rule)
                && snapshot
                    .now
                    .checked_sub(item.created)
                    .is_some_and(|age| age <= 120_000)
                && snapshot
                    .active
                    .contains(&(rule.target, rule.app, item.session))
            {
                notify(Notice {
                    target_id: rule.target,
                });
                count += 1;
            }
        }
        Ok(count)
    }
}
