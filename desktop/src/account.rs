//! User-initiated account operations are independent of pairing and reporting.
//! The resident owns one identity. A worker borrows it by move, so a refresh
//! credential can never be offered to two concurrent operations.
use crate::{
    desktop_guard::{self as guard, Foreground},
    protocol::account::{Access, Edit, Operation, Profile, Renewal},
    vault::account::AccountVault,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

mod session;

pub enum Action {
    Read,
    Login {
        site: String,
        name: Zeroizing<String>,
        password: Zeroizing<String>,
        remember: bool,
    },
    Register {
        site: String,
        name: Zeroizing<String>,
        password: Zeroizing<String>,
    },
    Profile,
    EditProfile {
        site: String,
        change: Edit,
    },
    Refresh,
    Password {
        current: Zeroizing<String>,
        next: Zeroizing<String>,
    },
    Logout,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Read,
    Register,
    Remote(Operation),
    Remove,
}

impl Action {
    fn job(&self) -> Job {
        Job::Remote(match self {
            Self::Read => return Job::Read,
            Self::Login { .. } => Operation::Login,
            Self::Register { .. } => return Job::Register,
            Self::Profile => Operation::Me,
            Self::EditProfile { .. } => Operation::Edit,
            Self::Refresh => Operation::Refresh,
            Self::Password { .. } => Operation::Password,
            Self::Logout => Operation::Logout,
            Self::Remove => return Job::Remove,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Message {
    CurrentPassword,
    ProfileSaved,
    ProfileField(usize, &'static str),
    Done(&'static str),
    Problem(&'static str),
}

enum Material {
    Saved(AccountVault),
    Temporary(Renewal),
}

struct Member {
    origin: String,
    uid: i32,
    renewal_until: i64,
    material: Material,
    profile: Option<Profile>,
    access: Option<Access>,
    check_password: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Unopened,
    Locked,
    Empty(AccountVault),
    Known(Box<Member>),
}

pub struct Identity<'a> {
    pub revision: u64,
    pub site: &'a str,
    pub uid: i32,
    pub saved: bool,
    pub profile: Option<&'a Profile>,
    pub expires: Option<i64>,
    pub renewal_until: i64,
    pub check_password: bool,
}

pub enum Status<'a> {
    Pending(Job),
    Unopened,
    Locked,
    Empty,
    Known(Identity<'a>),
}

#[derive(Clone)]
struct Permit {
    stop: Arc<AtomicBool>,
    epoch: u64,
    window: Foreground,
    clock: Instant,
    wall: SystemTime,
}

impl Permit {
    fn valid(&self) -> bool {
        const LIMIT: Duration = Duration::from_secs(45);
        !self.stop.load(Ordering::Acquire)
            && self.clock.elapsed() < LIMIT
            && self.wall.elapsed().is_ok_and(|age| age < LIMIT)
            && self.epoch == guard::generation()
            && self.window.valid()
    }
}

struct Pending {
    job: Job,
    permit: Permit,
    rx: Receiver<Outcome>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.permit.stop.store(true, Ordering::Release);
    }
}

struct Outcome {
    state: State,
    message: Option<Message>,
    delivery: Delivery,
}

enum Delivery {
    Existing,
    NewSession,
    LocalRead,
    Profile(Profile),
}

#[derive(Default)]
pub struct Account {
    // A view bound to this revision cannot outlive a new login, even
    // if the UID and the access deadline happen to be identical.
    revision: u64,
    state: State,
    pending: Option<Pending>,
    pub message: Option<Message>,
}

pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

impl Account {
    pub fn status(&self) -> Status<'_> {
        if let Some(p) = &self.pending {
            return Status::Pending(p.job);
        }
        match &self.state {
            State::Unopened => Status::Unopened,
            State::Locked => Status::Locked,
            State::Empty(_) => Status::Empty,
            State::Known(m) => Status::Known(Identity {
                revision: self.revision,
                site: &m.origin,
                uid: m.uid,
                saved: matches!(m.material, Material::Saved(_)),
                profile: m.profile.as_ref(),
                expires: m.access.as_ref().map(Access::expires),
                renewal_until: m.renewal_until,
                check_password: m.check_password,
            }),
        }
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn cancel(&self) {
        if let Some(p) = &self.pending {
            p.permit.stop.store(true, Ordering::Release);
        }
    }

    pub fn start(&mut self, action: Action, window: Foreground) -> Result<(), &'static str> {
        if self.busy() {
            return Err("上一次操作尚未结束。");
        }
        let job = action.job();
        let epoch = guard::generation();
        let stop = Arc::new(AtomicBool::new(false));
        if !window.valid() || !guard::watch_account(&stop, epoch) {
            return Err("请在桌面解锁后重试。");
        }
        let permit = Permit {
            stop: stop.clone(),
            epoch,
            window,
            clock: Instant::now(),
            wall: SystemTime::now(),
        };
        // Hand over the identity only after the thread exists.
        let (give, take) = mpsc::channel::<State>();
        let (tx, rx) = mpsc::channel();
        let dispatch = permit.clone();
        std::thread::Builder::new()
            .name("neko-account".into())
            .spawn(move || {
                if let Ok(state) = take.recv() {
                    let _ = tx.send(state.run(action, &dispatch));
                }
            })
            .map_err(|_| "无法开始账号操作，请稍后重试。")?;
        if let Err(state) = give.send(std::mem::take(&mut self.state)) {
            self.state = state.0;
            return Err("未能开始操作，请重试。");
        }
        self.revision = self.revision.wrapping_add(1);
        self.pending = Some(Pending { job, permit, rx });
        self.message = None;
        Ok(())
    }

    pub fn drain_cancelled(&mut self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.permit.stop.load(Ordering::Acquire))
            && !self.poll()
    }

    pub fn poll(&mut self) -> bool {
        let Some(p) = &self.pending else { return false };
        let result = match p.rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Outcome::interrupted(p.job),
            Ok(result) => result,
        };
        let result = result.publish(p.job, p.permit.valid());
        self.pending = None;
        self.state = result.state;
        self.message = result.message;
        true
    }
}
