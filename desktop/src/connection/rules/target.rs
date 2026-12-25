//! A drag belongs to one foreground editor. Only the release can ask for
//! an executable, and only its own draft can consume the result.
use super::*;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};

const MISSED: &str = "未识别到程序。请拖到其他应用的窗口，或用「从窗口选择」。";
const EXPIRED: &str = "点选已超时。请重新拖动准星。";
const HOLD: Duration = Duration::from_secs(20);
const LOOKUP: Duration = Duration::from_secs(3);

struct Request {
    owner: guard::Foreground,
    epoch: u64,
    start: Instant,
    wall: SystemTime,
    stop: AtomicBool,
}

impl Request {
    fn current(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.epoch == guard::generation()
            && self.start.elapsed() < HOLD
            && self.wall.elapsed().is_ok_and(|age| age < HOLD)
    }

    fn captured(&self) -> bool {
        #[cfg(all(windows, not(test)))]
        return privacy::point::captured(self.owner.handle());
        #[cfg(not(all(windows, not(test))))]
        false
    }
}

pub(super) struct Drag {
    request: Arc<Request>,
    reading: Option<(Instant, mpsc::Receiver<Picked>)>,
}

impl Drop for Drag {
    fn drop(&mut self) {
        self.request.stop.store(true, Ordering::Release);
        #[cfg(all(windows, not(test)))]
        if self.reading.is_none() {
            privacy::point::cancel(self.request.owner.handle());
        }
    }
}

impl Drag {
    pub(super) fn prompt(&self) -> &'static str {
        if self.reading.is_some() {
            "正在核对程序名…"
        } else {
            "拖到要排除的窗口后松开，按 Esc 取消。"
        }
    }

    fn release(&mut self, event: &MouseUpEvent, w: &Window) -> Result<(), &'static str> {
        if !self.request.current() {
            return Err(EXPIRED);
        }
        #[cfg(all(windows, not(test)))]
        {
            let client = [event.position.x, event.position.y]
                .map(|p| (p.as_f32() * w.scale_factor()).round() as i32);
            let target = privacy::point::Target::at_release(self.request.owner.handle(), client)
                .ok_or(MISSED)?;
            let (sender, receiver) = mpsc::sync_channel(1);
            let request = self.request.clone();
            let start = Instant::now();
            std::thread::Builder::new()
                .name("privacy-target".into())
                .spawn(move || {
                    let current = || {
                        start.elapsed() < LOOKUP
                            && request.current()
                            && request.owner.valid()
                            && request.current()
                            && start.elapsed() < LOOKUP
                    };
                    let result = target.name(current);
                    if current() {
                        let _ = sender.send(result.map(Some).ok_or(MISSED));
                    }
                })
                .map_err(|_| MISSED)?;
            self.reading = Some((start, receiver));
            Ok(())
        }
        #[cfg(not(all(windows, not(test))))]
        {
            let _ = (event, w);
            Err(MISSED)
        }
    }

    fn poll(&self) -> Option<Picked> {
        if !self.request.current() {
            return Some(Err(EXPIRED));
        }
        let Some((start, receiver)) = &self.reading else {
            return (!self.request.captured()).then_some(Err(MISSED));
        };
        if start.elapsed() >= LOOKUP {
            return Some(Err(EXPIRED));
        }
        match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(MISSED)),
            Ok(result) => Some(result),
        }
    }
}

impl Desktop {
    pub(super) fn target_handle(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.ink;
        row()
            .id("target-window")
            .flex_none()
            .h(dp(36.))
            .px(dp(10.))
            .gap(dp(6.))
            .rounded(dp(8.))
            .role(Role::Image)
            .aria_label("点选屏幕窗口，键盘可用「从窗口选择」")
            .cursor(CursorStyle::Crosshair)
            .hover(move |e| e.bg(rgb(p.selected)))
            .child(Icon::Crosshair.draw(p.accent, 18.))
            .child(text("拖到目标窗口", 14., p.text))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::begin_target))
    }

    fn can_target(&self, w: &Window, request: &Request) -> bool {
        self.page == Page::Privacy
            && !self.rehearse
            && !self.ask_close
            && self.connect.can_edit_rules()
            && program::supported(self.host.borrow().preview())
            && !self.storage_unavailable()
            && !self.host.borrow().snapshot().active
            && w.is_visible()
            && w.is_window_active()
            && guard::Foreground::read(w).handle() == request.owner.handle()
            && request.owner.valid()
            && self.connect.epoch == request.epoch
            && request.epoch == guard::generation()
    }

    fn begin_target(&mut self, _: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.prevent_default();
        cx.stop_propagation();
        let request = Arc::new(Request {
            owner: guard::Foreground::read(w),
            epoch: self.connect.epoch,
            start: Instant::now(),
            wall: SystemTime::now(),
            stop: AtomicBool::new(false),
        });
        let ready = self.can_target(w, &request) && request.captured();
        let Some(editor) = self.connect.editor.as_mut().filter(|e| e.picker.is_none()) else {
            return;
        };
        if !ready {
            editor.warning = Some("暂时无法点选窗口。请重试，或用「选择程序」。");
        } else if editor.names.len() >= 64 {
            editor.warning = Some("名单已满。请先移除不再需要的程序。");
        } else {
            editor.warning = None;
            editor.picker = Some(Picker::Target(Drag {
                request,
                reading: None,
            }));
            self.keys[CancelPicker as usize].focus(w, cx);
        }
        cx.notify();
    }

    pub(super) fn finish_target(
        &mut self,
        e: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_target(Some(e), w, cx);
    }

    pub(in crate::connection) fn poll_target(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_target(None, w, cx)
    }

    fn update_target(
        &mut self,
        release: Option<&MouseUpEvent>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Picker::Target(drag)) =
            self.connect.editor.as_ref().and_then(|e| e.picker.as_ref())
        else {
            return false;
        };
        if release.is_some() {
            if drag.reading.is_some() {
                return true;
            }
            w.prevent_default();
            cx.stop_propagation();
        }
        if !self.can_target(w, &drag.request) {
            self.connect.abandon();
            cx.notify();
            return true;
        }
        let Some(editor) = self.connect.editor.as_mut() else {
            return false;
        };
        let Some(Picker::Target(drag)) = &mut editor.picker else {
            return false;
        };
        let result = match release {
            Some(event) if event.button == MouseButton::Left => {
                cx.notify();
                match drag.release(event, w) {
                    Ok(()) => return true,
                    Err(message) => Err(message),
                }
            }
            Some(_) => Ok(None),
            None => match drag.poll() {
                Some(result) => result,
                None => return true,
            },
        };
        editor.finish_pick(result);
        self.keys[PickApps as usize].focus(w, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, AtomicBool, Drag, EXPIRED, HOLD, Instant, LOOKUP, Ordering, Request, SystemTime,
        Zeroizing, guard, mpsc,
    };

    #[test]
    fn late_or_cancelled_drops_never_reach_the_editor() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut request = Request {
            owner: guard::Foreground::fixture(),
            epoch: guard::generation(),
            start: Instant::now(),
            wall: SystemTime::now(),
            stop: AtomicBool::new(false),
        };
        request.wall += HOLD;
        assert!(!request.current());
        request.wall = SystemTime::now();
        request.epoch = request.epoch.wrapping_sub(1);
        assert!(!request.current());
        request.epoch = guard::generation();
        let request = Arc::new(request);
        sender
            .send(Ok(Some(Zeroizing::new("Notes.exe".into()))))
            .unwrap();
        let drag = Drag {
            request: request.clone(),
            reading: Some((Instant::now() - LOOKUP, receiver)),
        };
        assert!(matches!(drag.poll(), Some(Err(EXPIRED))));
        drop(drag);
        assert!(request.stop.load(Ordering::Acquire));
        assert!(sender.send(Ok(None)).is_err());
    }
}
