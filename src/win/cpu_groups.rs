//! On systems with more than 64 processors GetSystemTimes covers just the
//! caller's primary group. Only this private worker ever changes groups.
use super::{CPU_READY, Times, now, times};
use crate::monitor::{History, INTERVAL};
use std::{
    cell::RefCell,
    mem::offset_of,
    ptr::null_mut,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    thread,
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{SystemInformation::*, Threading::*},
    UI::WindowsAndMessaging::PostMessageW,
};

#[derive(Clone, Copy)]
struct Group {
    mask: usize,
    times: Times,
}

fn topology(processors: u32) -> Option<Vec<usize>> {
    // SAFETY: no input pointers and no state retained by these calls.
    let count = usize::from(unsafe { GetActiveProcessorGroupCount() });
    if count < 2 || count > processors as usize || usize::BITS != 64 {
        return None;
    }
    type Info = SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
    const OFFSET: usize = offset_of!(Info, Anonymous) + offset_of!(GROUP_RELATIONSHIP, GroupInfo);
    let size = OFFSET + count * size_of::<PROCESSOR_GROUP_INFO>();
    let mut bytes = u32::try_from(size).ok()?;
    let mut buffer = vec![Info::default(); size.div_ceil(size_of::<Info>())];
    let ptr = buffer.as_mut_ptr();
    // SAFETY: the vector is aligned for Info and allocated for the complete
    // variable-length array. RelationGroup returns one group relationship.
    let groups = unsafe {
        if GetLogicalProcessorInformationEx(RelationGroup, ptr, &mut bytes) == 0
            || bytes as usize != size
            || (*ptr).Relationship != RelationGroup
            || (*ptr).Size != bytes
            || usize::from((*ptr).Anonymous.Group.ActiveGroupCount) != count
        {
            return None;
        }
        std::slice::from_raw_parts(ptr.byte_add(OFFSET).cast::<PROCESSOR_GROUP_INFO>(), count)
    };
    let mut masks = Vec::with_capacity(count);
    let mut total = 0;
    for group in groups {
        let active = group.ActiveProcessorMask.count_ones();
        if active == 0 || active != u32::from(group.ActiveProcessorCount) {
            return None;
        }
        total += active;
        masks.push(group.ActiveProcessorMask);
    }
    (total == processors).then_some(masks)
}

fn collect(processors: u32, masks: &[usize]) -> Option<Vec<Group>> {
    let mut readings = Vec::with_capacity(masks.len());
    for (index, &mask) in masks.iter().enumerate() {
        let target = GROUP_AFFINITY {
            Group: u16::try_from(index).ok()?,
            Mask: mask,
            ..Default::default()
        };
        // SAFETY: the mask belongs to this group. The pseudo-handle is
        // always this sampler thread; its caller restores the original group.
        if unsafe { SetThreadGroupAffinity(GetCurrentThread(), &target, null_mut()) } == 0 {
            return None;
        }
        readings.push(Group {
            mask,
            times: times(mask.count_ones())?,
        });
    }
    (topology(processors)?.as_slice() == masks).then_some(readings)
}

type Readings = Option<Vec<Group>>;

struct Job {
    processors: u32,
    sink: usize,
    response: SyncSender<Readings>,
}

fn run(requests: Receiver<Job>) {
    for job in requests {
        let mut restored = true;
        let readings = topology(job.processors).and_then(|masks| {
            let mut previous = GROUP_AFFINITY::default();
            // SAFETY: previous is an initialized, writable GROUP_AFFINITY.
            if unsafe { GetThreadGroupAffinity(GetCurrentThread(), &mut previous) } == 0 {
                return None;
            }
            let result = collect(job.processors, &masks);
            // SAFETY: the original group came from the same dedicated thread.
            // Always restore, even if a later group could not be sampled.
            restored =
                unsafe { SetThreadGroupAffinity(GetCurrentThread(), &previous, null_mut()) != 0 };
            if restored { result } else { None }
        });
        if job.response.try_send(readings).is_ok() {
            // SAFETY: wake the owner only. No addresses or samples in the message.
            unsafe { PostMessageW(job.sink as HWND, CPU_READY, 0, 0) };
        }
        if !restored {
            break;
        }
    }
}

fn total(groups: &[Group]) -> Option<Times> {
    let mut sum = Times {
        idle: 0,
        kernel: 0,
        user: 0,
        processors: 0,
    };
    for g in groups {
        sum.idle = sum.idle.checked_add(g.times.idle)?;
        sum.kernel = sum.kernel.checked_add(g.times.kernel)?;
        sum.user = sum.user.checked_add(g.times.user)?;
        sum.processors = sum.processors.checked_add(g.times.processors)?;
    }
    Some(sum)
}

struct Pending {
    at: Option<u64>,
    response: Receiver<Readings>,
}

#[derive(Default)]
struct Worker {
    sender: Option<SyncSender<Job>>,
    pending: Option<Pending>,
    previous: Readings,
}

thread_local! {
    static WORKER: RefCell<Worker> = RefCell::new(Worker::default());
}

impl Worker {
    fn start(&mut self, sink: HWND, processors: u32) -> bool {
        if let Some(pending) = self.pending.take() {
            self.previous = None;
            if matches!(pending.response.try_recv(), Err(TryRecvError::Empty)) {
                self.pending = Some(Pending {
                    at: None,
                    ..pending
                });
                return false;
            }
        }
        if self.sender.is_none() {
            let (sender, receiver) = mpsc::sync_channel(1);
            if thread::Builder::new()
                .name("neko-cpu-groups".into())
                .spawn(move || run(receiver))
                .is_err()
            {
                return false;
            }
            self.sender = Some(sender);
        }
        let (response, receiver) = mpsc::sync_channel(1);
        let job = Job {
            processors,
            sink: sink as usize,
            response,
        };
        let at = Some(now());
        match self.sender.as_ref().unwrap().try_send(job) {
            Ok(()) => {
                self.pending = Some(Pending {
                    at,
                    response: receiver,
                });
                true
            }
            Err(TrySendError::Disconnected(_)) => {
                self.sender = None;
                false
            }
            Err(TrySendError::Full(_)) => false,
        }
    }

    fn finish(&mut self, history: &mut History) -> Option<Option<Times>> {
        let pending = self.pending.as_ref()?;
        let groups = match pending.response.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(groups) => groups,
        };
        let started = self.pending.take()?.at?;
        let groups = groups.filter(|_| {
            now()
                .checked_sub(started)
                .is_some_and(|elapsed| elapsed < INTERVAL / 2)
        });
        let compatible = self
            .previous
            .as_ref()
            .zip(groups.as_ref())
            .is_some_and(|(old, new)| {
                old.len() == new.len()
                    && old
                        .iter()
                        .zip(new)
                        .all(|(a, b)| a.mask == b.mask && b.times.usage(a.times).is_some())
            });
        if !compatible {
            history.reset_cpu();
        }
        let sample = groups.as_deref().and_then(total);
        self.previous = groups;
        Some(sample)
    }
}

pub(super) fn start(sink: HWND, processors: u32) -> bool {
    WORKER.with_borrow_mut(|worker| worker.start(sink, processors))
}

pub(super) fn finish(history: &mut History) -> Option<Option<Times>> {
    WORKER.with_borrow_mut(|worker| worker.finish(history))
}

pub(super) fn interrupt() {
    WORKER.with_borrow_mut(|worker| {
        worker.previous = None;
        if let Some(pending) = &mut worker.pending {
            pending.at = None;
        }
    });
}
