//! A clear picture only lives in this foreground window. Its worker may
//! outlive the window but has no authority to display or send anything.
use super::*;
use crate::{
    desktop_guard as guard,
    privacy::manual::{
        self,
        trigger::{self, Method},
    },
    sharing::single,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};
use zeroize::Zeroizing;
mod monitor;
mod view;
mod visibility;
use visibility::Visibility;
pub(super) use visibility::action_visible;

const UNAVAILABLE: &str = "本机设置或桌面不可用。请先检查隐私规则和锁屏状态。";
const DISCARD: &str = "已丢弃截图，请重新截取。";
const SECONDS: u64 = 90;

#[derive(Clone, Copy)]
struct Start {
    at: Instant,
    wall: SystemTime,
}
impl Start {
    fn now() -> Self {
        Self {
            at: Instant::now(),
            wall: SystemTime::now(),
        }
    }
    fn remaining(self, seconds: u64) -> u64 {
        self.wall.elapsed().map_or(0, |elapsed| {
            seconds.saturating_sub(elapsed.max(self.at.elapsed()).as_secs())
        })
    }
}

type PixelsBgra = Zeroizing<Vec<u8>>;
type Captured = Result<(manual::Frame, PixelsBgra), &'static str>;
struct Taking {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Captured>,
    start: Start,
}
impl Drop for Taking {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct Preview {
    start: Start,
    frame: manual::Frame,
    display: Arc<RenderImage>,
    visibility: Rc<Cell<Visibility>>,
    area: Rc<Cell<Option<guard::PaintedArea>>>,
    scroll: gpui::ScrollHandle,
    zoom: bool,
    confirm: Option<Instant>,
    confirm_area: Rc<Cell<Option<guard::PaintedArea>>>,
    blocked: Option<&'static str>,
    zoomable: Rc<Cell<bool>>,
}

impl Preview {
    fn new(frame: manual::Frame, mut pixels: PixelsBgra) -> Option<Self> {
        let (width, height) = frame.size();
        if pixels.len() != width as usize * height as usize * 4 {
            return None;
        }
        let rgba = image::RgbaImage::from_raw(width, height, std::mem::take(&mut *pixels))?;
        let display = Arc::new(RenderImage::new([image::Frame::new(rgba)]));
        Some(Self {
            frame,
            display,
            start: Start::now(),
            visibility: Default::default(),
            area: Default::default(),
            scroll: Default::default(),
            zoom: false,
            confirm: None,
            confirm_area: Default::default(),
            blocked: None,
            zoomable: Default::default(),
        })
    }

    fn reviewed(&self) -> bool {
        self.visibility.get() == Visibility::Reviewed
    }

    fn can_send(&self) -> bool {
        self.reviewed()
            && !self.zoom
            && self.start.remaining(SECONDS) > 0
            && self
                .confirm
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(700))
    }
}

#[derive(Default)]
enum Step {
    #[default]
    Closed,
    Choose,
    Preparing(preferences::FileCheck, Method),
    Capture(Taking),
    Restoring {
        since: Start,
        result: Captured,
    },
    Inspecting(preferences::FileCheck, (manual::Frame, PixelsBgra), Start),
    Review(Preview),
    Checking(device::preflight::ShareCheck, Box<single::Request>, Start),
    Sending(single::Transfer, Start),
    Done(single::Feedback),
}
#[derive(Default)]
pub(super) struct Panel {
    step: Step,
    epoch: u64,
    hwnd: isize,
    recipient: Option<(uuid::Uuid, String)>,
    source: Option<preferences::SettingsSource>,
    task: Option<Task<()>>,
}

impl Panel {
    pub fn open(&self) -> bool {
        !matches!(self.step, Step::Closed)
    }
    pub(crate) fn preparing(&self) -> bool {
        matches!(self.step, Step::Preparing(..))
    }
    pub(super) fn sending(&self) -> bool {
        matches!(self.step, Step::Checking(..) | Step::Sending(..))
    }

    pub(super) fn review_scroll(&self) -> Option<&gpui::ScrollHandle> {
        match &self.step {
            Step::Review(view) => Some(&view.scroll),
            _ => None,
        }
    }

    pub fn scroll_step(&self) -> usize {
        match self.step {
            Step::Closed => 0,
            Step::Choose => 1,
            Step::Preparing(..)
            | Step::Capture(_)
            | Step::Restoring { .. }
            | Step::Inspecting(..) => 2,
            Step::Review(_) => 3,
            Step::Checking(..) | Step::Sending(..) => 4,
            Step::Done(_) => 5,
        }
    }
    fn take(&mut self, w: &mut Window) -> Step {
        let step = std::mem::take(&mut self.step);
        if let Step::Review(view) = &step {
            let _ = w.drop_image(view.display.clone());
        }
        step
    }
    fn fail(&mut self, reason: &'static str, w: &mut Window) {
        self.take(w);
        self.step = Step::Done(single::Feedback {
            stored: false,
            message: reason,
        });
    }
}

impl Desktop {
    #[cfg(windows)]
    pub(super) fn pause_picture(&mut self, w: &mut Window) -> bool {
        match &self.picture.step {
            // Leave restoration to the capture worker's normal completion path.
            Step::Capture(worker) => {
                worker.cancel.store(true, Ordering::Release);
                false
            }
            // A transfer has its own receipt and may already have reached the server.
            Step::Sending(..) | Step::Done(_) | Step::Closed => false,
            _ => {
                self.picture.fail("已取消本次截图。", w);
                true
            }
        }
    }

    pub(super) fn clear_picture(&mut self, w: &mut Window) {
        self.picture.take(w);
        self.picture = Panel::default();
    }

    pub(super) fn picture_blur(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.picture.step,
            Step::Choose
                | Step::Preparing(..)
                | Step::Inspecting(..)
                | Step::Review(_)
                | Step::Checking(..)
                | Step::Sending(..)
        ) {
            self.clear_picture(w);
            self.keys[Privacy as usize].focus(w, cx);
            cx.notify();
        }
    }

    fn ready_for_picture(&self) -> bool {
        self.persist
            && !self.rehearse
            && !self.host.borrow().preview()
            && self.page == Page::Privacy
            && !self.ask_close
            && !self.storage_unavailable()
            && !self.save_failed
            && !self.connect.busy()
            && !self.connect.draft_rules()
            && !self.profile.rules_pending()
            && !self.host.borrow().snapshot().active
            && guard::monitor_ready()
    }

    fn target(&self) -> Option<(uuid::Uuid, String)> {
        self.host
            .borrow()
            .recipient()
            .map(|(id, site)| (id, site.to_owned()))
    }

    fn start_picture(&mut self, method: Method, w: &Window) -> Result<(), &'static str> {
        let window = guard::Foreground::read(w);
        let epoch = self.picture.epoch;
        if !self.ready_for_picture()
            || !trigger::preview_allowed(window)
            || epoch != guard::generation()
        {
            return Err(UNAVAILABLE);
        }
        let check = self.profile.prepare_file(move || {
            trigger::preview_allowed(window) && epoch == guard::generation()
        })?;
        self.picture.hwnd = window.handle();
        self.picture.recipient = self.target();
        self.picture.step = Step::Preparing(check, method);
        Ok(())
    }

    fn take_picture(
        &mut self,
        method: Method,
        file: preferences::FileProof,
        window: guard::Foreground,
    ) -> Result<(), &'static str> {
        let epoch = self.picture.epoch;
        let hwnd = self.picture.hwnd;
        if !self.ready_for_picture()
            || self.target() != self.picture.recipient
            || !trigger::preview_allowed(window)
            || window.handle() != hwnd
            || epoch != guard::generation()
            || !file.matches(&self.profile)
        {
            return Err(UNAVAILABLE);
        }
        let read = self.profile.share_reader().ok_or(UNAVAILABLE)?;
        let rules = self.profile.rules.clone();
        self.picture.source = Some(self.profile.settings_source());
        let start = Start::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("capture-main-display".into())
            .spawn(move || {
                let current = || {
                    !stop.load(Ordering::Acquire)
                        && !crate::sharing::pause_key_pending()
                        && start.remaining(20) > 0
                };
                let unchanged = || read().is_some_and(|p| p.rules == rules && !p.rules_pending());
                let result = if start.at.elapsed() >= Duration::from_millis(100) {
                    Err("未能及时开始截图，请重试。")
                } else {
                    trigger::run(method, hwnd, &rules, epoch, current, unchanged).and_then(
                        |frame| {
                            if !current() {
                                return Err(DISCARD);
                            }
                            let pixels = frame.preview_bgra().ok_or("无法预览成图，已丢弃。")?;
                            Ok((frame, pixels))
                        },
                    )
                };
                let _ = tx.send(result);
            })
            .map_err(|_| "无法开始截图，请稍后再试。")?;
        self.picture.step = Step::Capture(Taking { cancel, rx, start });
        Ok(())
    }

    fn submit_picture(&mut self, w: &mut Window) -> Result<(), &'static str> {
        let window = guard::Foreground::read(w);
        if !self.ready_for_picture()
            || !trigger::preview_allowed(window)
            || window.handle() != self.picture.hwnd
            || self.picture.epoch != guard::generation()
            || self.target() != self.picture.recipient
            || !self
                .picture
                .source
                .as_ref()
                .is_some_and(|s| s.matches(&self.profile))
        {
            return Err(DISCARD);
        }
        let recipient = self.picture.recipient.as_ref().ok_or(DISCARD)?.0;
        let Step::Review(view) = self.picture.take(w) else {
            return Err(DISCARD);
        };
        if !view.can_send() {
            return Err(DISCARD);
        }
        let start = Start::now();
        let request = single::Request {
            recipient,
            epoch: self.picture.epoch,
            window,
            image: view.frame.confirm().ok_or(DISCARD)?,
            at: start.at,
            wall: start.wall,
        };
        // Keep the approved image in the window until the OS has replied.
        // Leaving the view can still drop it immediately during a stalled read.
        let check = device::preflight::ShareCheck::begin(&self.host.borrow(), request.epoch, None)?;
        self.picture.step = Step::Checking(check, Box::new(request), start);
        Ok(())
    }

    pub(super) fn picture_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Privacy || self.ask_close || !w.is_visible() || !w.is_window_active()
        {
            return;
        }
        let mut focus = CancelPicture;
        match id {
            CancelPicture if matches!(self.picture.step, Step::Checking(..)) => {
                self.picture.fail("发送已取消。截图未发出。", w);
            }
            CancelPicture if matches!(self.picture.step, Step::Sending(..)) => {
                self.picture
                    .fail("已停止发送。若截图已发出，服务器仍可能保留。", w);
            }
            CancelPicture if self.picture.open() => {
                self.clear_picture(w);
                focus = Privacy;
            }
            OpenPicture if !self.picture.open() && self.ready_for_picture() => {
                self.picture.epoch = guard::generation();
                self.picture.step = Step::Choose;
            }
            PictureLater | PictureKey if matches!(self.picture.step, Step::Choose) => {
                let method = if id == PictureLater {
                    Method::Delay
                } else {
                    Method::Shortcut
                };
                if let Err(reason) = self.start_picture(method, w) {
                    self.picture.fail(reason, w)
                } else {
                    self.watch_picture(w, cx)
                }
            }
            ZoomPicture => {
                let Step::Review(view) = &mut self.picture.step else {
                    return;
                };
                if !view.reviewed() || view.confirm.is_some() {
                    return;
                }
                view.blocked = None;
                view.zoom = !view.zoom;
                if !view.zoom {
                    view.visibility.set(Visibility::Waiting);
                    view.area.set(None);
                    focus = OpenPicture;
                } else {
                    focus = ZoomPicture;
                }
            }
            SendPicture | BackToPicture | ConfirmPicture => {
                let Step::Review(view) = &mut self.picture.step else {
                    return;
                };
                if view.zoom || !view.reviewed() || self.picture.recipient.is_none() {
                    return;
                }
                match id {
                    SendPicture if view.confirm.is_none() => {
                        view.blocked = None;
                        view.confirm = Some(Instant::now());
                    }
                    BackToPicture => view.confirm = None,
                    ConfirmPicture if view.can_send() => {
                        let foreground = guard::Foreground::read(w);
                        view.blocked = if !guard::screen_on() {
                            Some("未发送。暂时无法确认屏幕已点亮，请稍后重试。")
                        } else if !view
                            .confirm_area
                            .get()
                            .is_some_and(|area| area.fits(foreground))
                        {
                            Some("未发送。请让确认按钮完整显示在同一屏幕上，移开遮挡的窗口后重试。")
                        } else {
                            None
                        };
                        if view.blocked.is_some() {
                            view.confirm = None;
                            view.scroll.scroll_to_bottom();
                        } else if let Err(reason) = self.submit_picture(w) {
                            self.picture.fail(reason, w)
                        }
                    }
                    _ => return,
                }
            }
            _ => return,
        }
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }
}
