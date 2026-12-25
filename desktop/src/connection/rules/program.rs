//! The file dialog is the only expected focus transfer. Its receiver belongs
//! to this exact draft, so a later editor cannot consume an earlier result.
#[cfg(windows)]
mod native;
use super::*;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "无法选择程序。请重试，或手动填写程序文件名。";
const TIMEOUT: Duration = Duration::from_secs(120);
type Picked = Result<Option<Zeroizing<String>>, &'static str>;

pub(super) fn supported(preview: bool) -> bool {
    cfg!(all(windows, not(test)))
        && !preview
        && !flag("--demo")
        && !flag("--pair-lab")
        && std::env::var_os("NEKO_NEXT_HOME").is_none()
}

pub(super) struct Program {
    request: Arc<Request>,
    receiver: mpsc::Receiver<Picked>,
}

struct Request {
    owner: guard::Foreground,
    epoch: u64,
    start: Instant,
    wall: SystemTime,
    stop: AtomicBool,
    #[cfg(windows)]
    worker: std::sync::atomic::AtomicU32,
    #[cfg(any(windows, test))]
    handoff: std::sync::atomic::AtomicU32,
}

impl Drop for Program {
    fn drop(&mut self) {
        self.request.stop.store(true, Ordering::Release);
    }
}

impl Request {
    fn current(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.epoch == guard::generation()
            && self.start.elapsed() < TIMEOUT
            && self.wall.elapsed().is_ok_and(|age| age < TIMEOUT)
    }

    // The shell can briefly report no active window (or its just-hidden
    // dialog) before Show returns. This grace period cannot authorize a
    // result. Applying it still requires the actual owner to be active.
    #[cfg(any(windows, test))]
    fn transferring(&self) -> bool {
        let now = self.start.elapsed().as_millis() as u32;
        match self.handoff.compare_exchange(
            0,
            now.saturating_add(500),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(deadline) => now < deadline,
        }
    }

    fn focused(&self) -> bool {
        #[cfg(windows)]
        if self.current() && guard::available() && !guard::closing() {
            return native::focused(self);
        }
        false
    }
}

impl Program {
    pub(super) fn open(w: &Window, epoch: u64) -> Result<Self, &'static str> {
        let owner = guard::Foreground::read(w);
        if !owner.valid() || epoch != guard::generation() {
            return Err(UNAVAILABLE);
        }
        #[cfg(windows)]
        {
            let request = Arc::new(Request {
                owner,
                epoch,
                start: Instant::now(),
                wall: SystemTime::now(),
                stop: AtomicBool::new(false),
                worker: Default::default(),
                handoff: Default::default(),
            });
            let (sender, receiver) = mpsc::sync_channel(1);
            let token = request.clone();
            std::thread::Builder::new()
                .name("privacy-program".into())
                .spawn(move || {
                    let result = native::select(&token);
                    if token.current() {
                        let _ = sender.send(result);
                    }
                })
                .map_err(|_| UNAVAILABLE)?;
            Ok(Self { request, receiver })
        }
        #[cfg(not(windows))]
        Err(UNAVAILABLE)
    }
}

impl Desktop {
    fn program(&self) -> Option<&Program> {
        match self.connect.editor.as_ref()?.picker.as_ref()? {
            Picker::Program(op) => Some(op),
            _ => None,
        }
    }

    pub(crate) fn program_dialog(&self, w: &Window) -> bool {
        self.program().is_some_and(|op| {
            self.page == Page::Privacy
                && w.is_visible()
                && !self.storage_unavailable()
                && !self.rehearse
                && !self.host.borrow().snapshot().active
                && self.connect.can_edit_rules()
                && self.connect.epoch == op.request.epoch
                && guard::Foreground::read(w).handle() == op.request.owner.handle()
                && op.request.current()
                && op.request.focused()
        })
    }

    pub(in crate::connection) fn poll_program(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(op) = self.program() else {
            return false;
        };
        if !self.program_dialog(w) {
            self.connect.fail("程序选择已取消。请重新核对排除名单。");
            if w.is_window_active() {
                self.keys[Privacy as usize].focus(w, cx);
            }
            cx.notify();
            return true;
        }
        if !w.is_window_active() || !op.request.owner.valid() {
            return true;
        }
        let result = match op.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => Err(UNAVAILABLE),
            Ok(result) => result,
        };
        if !op.request.current() || !op.request.owner.valid() {
            self.connect.abandon();
            cx.notify();
            return true;
        }
        if let Some(editor) = &mut self.connect.editor {
            editor.picker = None;
            editor.save_delay = Some(Instant::now());
            editor.warning = match result {
                Ok(Some(mut name)) => {
                    let key = privacy::exclusion_key(&name);
                    let result = edit(&mut editor.names, std::mem::take(&mut *name), true);
                    if result.is_ok() {
                        editor.retain_originals();
                    }
                    // Re-adding a saved row restores its original page.
                    let row = editor
                        .rows()
                        .position(|n| editor.names.contains(n) && privacy::exclusion_key(n) == key);
                    if let Some(row) = row {
                        editor.page = row / PAGE;
                    }
                    result.err()
                }
                Ok(None) => None,
                Err(message) => Some(message),
            };
            self.keys[PickProgram as usize].focus(w, cx);
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, AtomicBool, Duration, Instant, Ordering, Program, Request, SystemTime, TIMEOUT,
        Zeroizing, guard, mpsc, supported,
    };

    fn request() -> Request {
        Request {
            owner: guard::Foreground::fixture(),
            epoch: guard::generation(),
            start: Instant::now(),
            wall: SystemTime::now(),
            stop: AtomicBool::new(false),
            #[cfg(windows)]
            worker: Default::default(),
            handoff: Default::default(),
        }
    }

    #[test]
    fn an_old_session_or_unreliable_clock_never_accepts_a_name() {
        let mut op = request();
        op.epoch = op.epoch.wrapping_sub(1);
        assert!(!op.current());
        let mut op = request();
        op.wall += Duration::from_secs(120);
        assert!(!op.current());
        op.wall -= TIMEOUT + TIMEOUT;
        assert!(!op.current());
        if let Some(then) = op.start.checked_sub(TIMEOUT) {
            op.wall = SystemTime::now();
            op.start = then;
            assert!(!op.current());
        }
    }

    #[test]
    fn a_modal_transition_is_bounded_and_cancellation_disconnects_the_picker() {
        let mut op = request();
        assert!(op.transferring());
        op.start -= Duration::from_millis(501);
        assert!(!op.transferring());
        assert!(!supported(false));
        assert!(!supported(true));
        let (sender, receiver) = mpsc::sync_channel(1);
        let op = Arc::new(op);
        drop(Program {
            receiver,
            request: op.clone(),
        });
        assert!(op.stop.load(Ordering::Acquire));
        assert!(
            sender
                .send(Ok(Some(Zeroizing::new("Notes.exe".into()))))
                .is_err()
        );
    }
}
