//! WinCred calls can block indefinitely. Keep at most one live call chain
//! even if its window closes. Never queue an edit behind a stale operation.
use super::{Book, Change, Problem, guard};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};

pub(super) enum Job {
    Open,
    Choose(Book, usize),
    Apply(Book, Change),
}

pub(super) enum Reply {
    Read(Book),
    Selected(String),
    Saved(Book, &'static str),
}

type Answer = Result<Reply, Problem>;

struct Slot;
static BUSY: AtomicBool = AtomicBool::new(false);

impl Drop for Slot {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

const READY: u8 = 0;
const SENT: u8 = 1;
const CANCELLED: u8 = 2;
const LIMIT: Duration = Duration::from_secs(8);

struct Permit {
    state: AtomicU8,
    clock: Instant,
    wall: SystemTime,
}

impl Permit {
    fn fresh(&self) -> bool {
        self.clock.elapsed() < LIMIT && self.wall.elapsed().is_ok_and(|age| age < LIMIT)
    }

    // Book::apply calls this once, after rereading the original version
    // and immediately before writing. Cancellation wins until this edge.
    fn commit(&self) -> bool {
        self.fresh()
            && self
                .state
                .compare_exchange(READY, SENT, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    fn cancel(&self, otherwise: Problem) -> Problem {
        match self
            .state
            .compare_exchange(READY, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
        {
            Err(SENT) => Problem::Unconfirmed,
            _ => otherwise,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open,
    Choose,
    Save,
    Remove,
    Clear,
}

impl Operation {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Open => "正在读取常用服务器…",
            Self::Choose => "正在核对地址…",
            Self::Save => "正在保存地址…",
            Self::Remove => "正在移除地址…",
            Self::Clear => "正在清除列表…",
        }
    }

    pub(super) fn editing(self) -> bool {
        matches!(self, Self::Save | Self::Remove | Self::Clear)
    }

    pub(super) fn keeps_address(self, issue: &Problem) -> bool {
        matches!(self, Self::Open)
            && matches!(
                issue,
                Problem::Expired | Problem::Interrupted | Problem::Unavailable | Problem::Busy
            )
    }
}

pub(super) struct Pending {
    permit: Arc<Permit>,
    reply: mpsc::Receiver<Answer>,
    pub(super) operation: Operation,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Pending {
    pub(super) fn start(job: Job, epoch: u64, window: guard::Foreground) -> Result<Self, Problem> {
        let operation = match &job {
            Job::Open => Operation::Open,
            Job::Choose(..) => Operation::Choose,
            Job::Apply(_, Change::Save(..)) => Operation::Save,
            Job::Apply(_, Change::Remove(..)) => Operation::Remove,
            Job::Apply(_, Change::ClearDamaged) => Operation::Clear,
        };
        Self::spawn(operation, move |permit| {
            let foreground = || window.valid() && epoch == guard::generation();
            if !foreground() || !permit.fresh() || permit.state.load(Ordering::Acquire) != READY {
                return Err(Problem::Interrupted);
            }
            match job {
                Job::Open => Book::open().map(Reply::Read),
                Job::Choose(book, index) => book.choose(index).map(Reply::Selected),
                Job::Apply(mut book, change) => {
                    book.apply(&change, || foreground() && permit.commit())?;
                    let note = match change {
                        Change::Save(..) => "地址已保存。",
                        Change::Remove(_) => "已从常用服务器移除。",
                        Change::ClearDamaged => "已清除损坏的列表。",
                    };
                    Ok(Reply::Saved(book, note))
                }
            }
        })
    }

    fn spawn(
        operation: Operation,
        run: impl FnOnce(&Permit) -> Answer + Send + 'static,
    ) -> Result<Self, Problem> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err(Problem::Busy);
        }
        let slot = Slot;
        let permit = Arc::new(Permit {
            state: AtomicU8::new(READY),
            clock: Instant::now(),
            wall: SystemTime::now(),
        });
        let signal = permit.clone();
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("neko-server-list".into())
            .spawn(move || {
                let result = run(&signal);
                drop(slot);
                let _ = send.send(result);
            })
            .map_err(|_| Problem::Unavailable)?;
        Ok(Self {
            permit,
            reply,
            operation,
        })
    }

    pub(super) fn cancel(&self) -> Problem {
        self.permit.cancel(Problem::Interrupted)
    }

    pub(super) fn poll(&self) -> Option<Answer> {
        if !self.permit.fresh() {
            return Some(Err(self.permit.cancel(Problem::Expired)));
        }
        match self.reply.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(self.permit.cancel(Problem::Unavailable)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_wins_before_commit_and_never_claims_to_undo_it() {
        let permit = || Permit {
            state: AtomicU8::new(READY),
            clock: Instant::now(),
            wall: SystemTime::now(),
        };
        let cancelled = permit();
        assert_eq!(cancelled.cancel(Problem::Interrupted), Problem::Interrupted);
        assert!(!cancelled.commit());
        let submitted = permit();
        assert!(submitted.commit());
        assert!(!submitted.commit());
        assert_eq!(submitted.cancel(Problem::Expired), Problem::Unconfirmed);
        assert_eq!(submitted.cancel(Problem::Interrupted), Problem::Unconfirmed);
        let mut expired = permit();
        expired.wall -= LIMIT;
        assert!(!expired.commit());
        let mut expired = permit();
        expired.clock -= LIMIT;
        assert!(!expired.commit());
        let mut adjusted = permit();
        adjusted.wall += LIMIT;
        assert!(!adjusted.commit());
    }

    #[test]
    fn only_opening_an_unavailable_list_keeps_the_unsubmitted_address() {
        for issue in [Problem::Unavailable, Problem::Expired, Problem::Interrupted] {
            assert!(Operation::Open.keeps_address(&issue));
            for job in [
                Operation::Choose,
                Operation::Save,
                Operation::Remove,
                Operation::Clear,
            ] {
                assert!(!job.keeps_address(&issue));
            }
        }
        assert!(!Operation::Open.keeps_address(&Problem::Changed));
        assert!(!Operation::Open.keeps_address(&Problem::Unconfirmed));
    }

    #[test]
    fn a_stalled_operation_cannot_queue_a_second_call_or_commit_after_dismissal() {
        let (entered, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let (report, result) = mpsc::channel();
        let pending = Pending::spawn(Operation::Save, move |permit| {
            entered.send(()).unwrap();
            resume.recv_timeout(LIMIT).unwrap();
            report.send(permit.commit()).unwrap();
            Err(Problem::Interrupted)
        })
        .unwrap();
        started.recv_timeout(LIMIT).unwrap();
        assert!(pending.poll().is_none());
        drop(pending);
        assert!(matches!(
            Pending::spawn(Operation::Open, |_| unreachable!()),
            Err(Problem::Busy)
        ));
        release.send(()).unwrap();
        assert!(!result.recv_timeout(LIMIT).unwrap());
    }

    #[test]
    fn even_a_buffered_success_expires_before_it_reaches_the_ui() {
        for (state, problem) in [(READY, Problem::Expired), (SENT, Problem::Unconfirmed)] {
            let (send, reply) = mpsc::sync_channel(1);
            assert!(send.send(Ok(Reply::Selected(String::new()))).is_ok());
            let pending = Pending {
                permit: Arc::new(Permit {
                    state: AtomicU8::new(state),
                    clock: Instant::now(),
                    wall: SystemTime::now() - LIMIT,
                }),
                reply,
                operation: if state == SENT {
                    Operation::Save
                } else {
                    Operation::Choose
                },
            };
            assert!(matches!(pending.poll(),Some(Err(why)) if why == problem));
        }
    }
}
