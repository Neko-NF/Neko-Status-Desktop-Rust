//! User-initiated account operations are independent of pairing and reporting.
//! The resident owns one identity. A worker borrows it by move, so a refresh
//! credential can never be offered to two concurrent operations.
use crate::protocol::account::follows::manage;
use crate::{
    desktop_guard::{self as guard, Foreground},
    protocol::account::{Access, Edit, Operation, Profile, Renewal, follows::Listing},
    vault::account::AccountVault,
};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

pub(crate) mod alerts;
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
    Follows(mpsc::Sender<Listing>),
    Manage(manage::Task, mpsc::Sender<manage::Delivery>),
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
            Self::Follows(_) => Operation::Follows,
            Self::Manage(manage::Task::Confirm(_), _) => Operation::FollowChange,
            Self::Manage(_, _) => Operation::FollowLookup,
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
    deadline_ms: Arc<AtomicU64>,
}

const LIMIT_MS: u64 = 45_000;
const STORAGE_MS: u64 = 8_000;

impl Permit {
    fn new(stop: Arc<AtomicBool>, epoch: u64, window: Foreground) -> Self {
        Self {
            stop,
            epoch,
            window,
            clock: Instant::now(),
            wall: SystemTime::now(),
            deadline_ms: Arc::new(AtomicU64::new(LIMIT_MS)),
        }
    }

    fn timely(&self) -> bool {
        let limit = Duration::from_millis(self.deadline_ms.load(Ordering::Acquire));
        self.clock.elapsed() < limit && self.wall.elapsed().is_ok_and(|age| age < limit)
    }

    fn current(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && self.epoch == guard::generation() && self.timely()
    }

    fn valid(&self) -> bool {
        self.current() && self.window.valid() && self.current()
    }

    // Only the worker adjusts this deadline. Bound individual WinCred waits
    // without giving a multi-request operation extra time.
    fn storage<T>(&self, work: impl FnOnce() -> T) -> T {
        let start = self.clock.elapsed().as_millis().min(u128::from(LIMIT_MS)) as u64;
        self.deadline_ms
            .fetch_min(start + STORAGE_MS, Ordering::Release);
        let result = work();
        if self.timely() {
            self.deadline_ms.store(LIMIT_MS, Ordering::Release);
        }
        result
    }
}

struct Pending {
    job: Job,
    permit: Permit,
    rx: Receiver<Outcome>,
    stopping: Option<Instant>,
}

impl Pending {
    fn waiting(&mut self) -> bool {
        if !self.permit.timely() {
            return false;
        }
        if self.permit.current() {
            return true;
        }
        // A cancelled profile request can return the previous session by
        // move. Give that reply a short chance to preserve a temporary login.
        matches!(
            self.job,
            Job::Remote(
                Operation::Me
                    | Operation::Edit
                    | Operation::Password
                    | Operation::Follows
                    | Operation::FollowLookup
                    | Operation::FollowChange
            )
        ) && self.stopping.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(500)
    }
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
    Follows(mpsc::Sender<Listing>, Listing),
    Managed(mpsc::Sender<manage::Delivery>, manage::Delivery),
}

#[derive(Default)]
pub struct Account {
    // A view bound to this revision cannot outlive a new login, even
    // if the UID and the access deadline happen to be identical.
    revision: u64,
    state: State,
    pending: Option<Pending>,
    retired: Vec<(Job, Weak<AtomicBool>)>,
    pub message: Option<Message>,
    alerts: alerts::Hub,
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

    fn can_retry(&mut self) -> bool {
        // Never race a possibly incomplete write or reuse a one-use renewal.
        // An abandoned read is inert. Allow one retry even if it never returns.
        self.retired.retain(|(_, worker)| worker.strong_count() > 0);
        self.retired.len() < 2 && self.retired.iter().all(|(job, _)| *job == Job::Read)
    }

    pub fn start(&mut self, action: Action, window: Foreground) -> Result<u64, &'static str> {
        if self.busy() {
            return Err("上一次操作尚未结束。");
        }
        if !self.can_retry() {
            return Err("系统仍在处理登录记录，请稍后重试。若一直无响应，请重开 Neko。");
        }
        let job = action.job();
        let epoch = guard::generation();
        let stop = Arc::new(AtomicBool::new(false));
        if !window.valid() || !guard::watch_account(&stop, epoch) {
            return Err("请在桌面解锁后重试。");
        }
        let permit = Permit::new(stop, epoch, window);
        // Hand over the identity only after the thread exists.
        let (give, take) = mpsc::channel::<State>();
        let (tx, rx) = mpsc::channel();
        let dispatch = permit.clone();
        let transition = self.alerts.before(job);
        std::thread::Builder::new()
            .name("neko-account".into())
            .spawn(move || {
                if let Ok(state) = take.recv() {
                    transition.settle();
                    let _ = tx.send(state.run(action, &dispatch));
                }
            })
            .map_err(|_| "无法开始账号操作，请稍后重试。")?;
        if let Err(state) = give.send(std::mem::take(&mut self.state)) {
            self.state = state.0;
            return Err("未能开始操作，请重试。");
        }
        self.revision = self.revision.wrapping_add(1);
        self.pending = Some(Pending {
            job,
            permit,
            rx,
            stopping: None,
        });
        self.message = None;
        Ok(self.revision)
    }

    pub fn drain_cancelled(&mut self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.permit.stop.load(Ordering::Acquire))
            && !self.poll()
    }

    pub fn poll(&mut self) -> bool {
        let Some(p) = &mut self.pending else {
            return false;
        };
        let result = match p.rx.try_recv() {
            Err(TryRecvError::Empty) if p.waiting() => return false,
            Err(TryRecvError::Empty) => {
                self.retired.push((p.job, Arc::downgrade(&p.permit.stop)));
                Outcome::stopped(p.job, !p.permit.timely())
            }
            Err(TryRecvError::Disconnected) => Outcome::interrupted(p.job),
            Ok(_) if !p.permit.timely() => Outcome::stopped(p.job, true),
            Ok(result) => result.publish(p.job, p.permit.valid()),
        };
        self.pending = None;
        if !matches!(&result.state, State::Known(member) if member.access.is_some()) {
            self.stop_alerts();
        }
        self.state = result.state;
        self.message = result.message;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(job: Job) -> (Account, Permit, mpsc::Sender<Outcome>) {
        let worker = Permit::new(
            Arc::new(AtomicBool::new(false)),
            guard::generation(),
            Foreground::fixture(),
        );
        let (tx, rx) = mpsc::channel();
        let user = Account {
            pending: Some(Pending {
                job,
                permit: worker.clone(),
                rx,
                stopping: None,
            }),
            ..Default::default()
        };
        (user, worker, tx)
    }

    #[test]
    fn cancelled_or_timed_out_reads_detach_without_a_result() {
        for timeout in [false, true] {
            let (mut user, worker, send) = pending(Job::Read);
            if timeout {
                worker.deadline_ms.store(0, Ordering::Release);
                assert!(user.poll());
            } else {
                user.cancel();
                assert!(!user.drain_cancelled());
            }
            assert!(matches!(user.status(), Status::Unopened));
            assert!(worker.stop.load(Ordering::Acquire));
            assert!(send.send(Outcome::interrupted(Job::Read)).is_err());
            let Some(Message::Problem(message)) = user.message else {
                panic!("no recovery message")
            };
            assert_eq!(message.contains("超时"), timeout);
        }
    }

    #[test]
    fn one_retry_can_bypass_a_stalled_read_but_cannot_spawn_unbounded_workers() {
        let (mut user, first, _a) = pending(Job::Read);
        user.cancel();
        assert!(user.poll() && user.can_retry());
        let (next, _other, _b) = pending(Job::Read);
        user.pending = next.pending;
        user.cancel();
        assert!(user.poll() && !user.can_retry());
        drop(first);
        assert!(user.can_retry());
    }

    #[test]
    fn late_writer_forbids_another_attempt_until_it_finishes() {
        let (mut user, worker, tx) = pending(Job::Remote(Operation::Refresh));
        user.cancel();
        assert!(user.poll());
        assert!(!user.busy());
        assert!(!user.can_retry());
        assert!(!worker.current());
        drop((tx, worker));
        assert!(user.can_retry());
    }

    #[test]
    fn slow_storage_cannot_extend_the_operation_or_reopen_a_session() {
        let (mut user, worker, send) = pending(Job::Remote(Operation::Login));
        worker.storage(|| {
            assert!(worker.deadline_ms.load(Ordering::Acquire) < LIMIT_MS);
            worker.deadline_ms.store(0, Ordering::Release);
        });
        assert!(!worker.timely());
        assert!(
            send.send(Outcome {
                state: State::Locked,
                message: Some(Message::Done("ok")),
                delivery: Delivery::Existing,
            })
            .is_ok()
        );
        assert!(user.poll());
        assert!(matches!(user.status(), Status::Unopened));
        assert!(matches!(user.message, Some(Message::Problem(_))));
    }
}
