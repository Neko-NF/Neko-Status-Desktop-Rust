use super::*;
use crate::{
    desktop_guard as guard,
    update::{self, Failure, Outcome, Version},
};
use gpui_kit::component::live_region::LiveRegion;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

struct Request {
    stop: Arc<AtomicBool>,
    epoch: u64,
    response: mpsc::Receiver<Outcome>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pending: Option<Request>,
    result: Option<Outcome>,
    checked: Option<String>,
    seconds: u64,
    task: Option<Task<()>>,
}

impl Panel {
    pub(super) fn checking(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.result = Some(Err(Failure::Cancelled));
        }
    }

    fn start(&mut self, window: guard::Foreground) {
        if self.checking() || update::remaining() > 0 {
            return;
        }
        self.checked = None;
        let epoch = guard::generation();
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let (send, response) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("check-update".into())
            .spawn(move || {
                let result = if window.valid() {
                    update::check(|| {
                        !signal.load(Ordering::Acquire) && epoch == guard::generation()
                    })
                } else {
                    Err(Failure::Session)
                };
                let _ = send.send(result);
            });
        if worker.is_ok() {
            self.pending = Some(Request {
                stop,
                epoch,
                response,
            });
            self.result = None;
        } else {
            self.result = Some(Err(Failure::Unavailable));
        }
    }

    fn poll(&mut self) -> bool {
        if let Some(request) = &self.pending {
            let result = match request.response.try_recv() {
                _ if request.epoch != guard::generation() => Err(Failure::Cancelled),
                Ok(reply) => reply,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => Err(Failure::Unavailable),
            };
            self.pending = None;
            self.checked = result.is_ok().then(checked_at);
            self.result = Some(result);
            self.seconds = update::remaining();
            return true;
        }
        let next = update::remaining();
        let changed = self.seconds != next;
        self.seconds = next;
        changed
    }
}

fn checked_at() -> String {
    let (when, suffix) = time::OffsetDateTime::now_local().map_or_else(
        |_| (time::OffsetDateTime::now_utc(), " UTC"),
        |local| (local, ""),
    );
    format!(
        "检查于 {:02}-{:02} {:02}:{:02}{suffix}",
        when.month() as u8,
        when.day(),
        when.hour(),
        when.minute()
    )
}

impl Desktop {
    pub(super) fn update_title(&self) -> &'static str {
        if self.updates_enabled() {
            "更新中心"
        } else {
            "关于"
        }
    }

    fn updates_enabled(&self) -> bool {
        cfg!(windows) && !self.rehearse && self.persist && !self.host.borrow().preview()
    }

    pub(super) fn update_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Updates
            || self.ask_close
            || !self.updates_enabled()
            || !w.is_window_active()
            || !w.is_visible()
        {
            return;
        }
        match id {
            CheckUpdate => self.updates.start(guard::Foreground::read(w)),
            StopUpdate => self.updates.cancel(),
            _ => return,
        }
        self.keys[CheckUpdate as usize].focus(w, cx);
        cx.notify();
    }

    // A deadline belongs to the host, but work and results belong to this view.
    pub(super) fn sync_updates(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.page != Page::Updates || self.ask_close {
            self.updates = Panel::default();
            return;
        }
        if !w.is_visible() || !w.is_window_active() {
            self.updates.cancel();
            self.updates.task = None;
            return;
        }
        let panel = &mut self.updates;
        panel.seconds = update::remaining();
        if panel.task.is_some() || !panel.checking() && panel.seconds == 0 {
            return;
        }
        panel.task = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                let Ok(Some(interval)) = weak.update_in(cx, |s, w, cx| {
                    let panel = &mut s.updates;
                    if panel.poll() {
                        if panel.seconds != 0 && s.keys[CheckUpdate as usize].is_focused(w) {
                            s.keys[Back as usize].focus(w, cx);
                        }
                        cx.notify();
                    }
                    if panel.checking() {
                        Some(Duration::from_millis(75))
                    } else if panel.seconds != 0 {
                        Some(Duration::from_secs(1))
                    } else {
                        panel.task = None;
                        None
                    }
                }) else {
                    break;
                };
                cx.background_executor().timer(interval).await;
            }
        }));
    }

    pub(super) fn updates_view(
        &self,
        body: Div,
        card: Div,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let track = match env!("CARGO_PKG_VERSION_PRE") {
            "" => "稳定版",
            pre if pre.starts_with("dev.") => "开发版",
            _ => "预发布版",
        };
        let card = card
            .gap(px(if narrow { 10. } else { 14. }))
            .py(px(if narrow { 12. } else { 20. }))
            .child(
                row().gap(px(12.)).child(logo(p.accent)).child(
                    col()
                        .gap(px(4.))
                        .child(bold("Neko Status Desktop", 18., p.text))
                        .child(text(
                            format!("当前版本 v{} · {track}", update::CURRENT),
                            14.,
                            p.quiet,
                        )),
                ),
            );
        if !self.updates_enabled() {
            return body.child(card);
        }
        let panel = &self.updates;
        let controls = row().justify_between().flex_wrap();
        let controls = controls.gap(px(8.)).child(
            col()
                .gap(px(4.))
                .child(bold("更新通道", 15., p.text))
                .child(text("稳定版 · GitHub", 14., p.quiet)),
        );
        let (id, label) = match (&panel.pending, &panel.result) {
            (Some(_), _) => (StopUpdate, "取消检查"),
            (_, Some(Err(Failure::Cancelled)) | None) => (CheckUpdate, "检查更新"),
            (_, Some(Err(_))) => (CheckUpdate, "重试"),
            _ => (CheckUpdate, "重新检查"),
        };
        let controls = if panel.seconds == 0 || panel.checking() {
            controls.child(
                self.button(id, label, false, cx)
                    .child(label)
                    .a11y_disabled(false),
            )
        } else {
            let wait = if panel.seconds >= 60 {
                format!("{} 分钟后可重试", panel.seconds.div_ceil(60))
            } else {
                format!("{} 秒后可重试", panel.seconds)
            };
            controls.child(text(wait, 14., p.quiet).a11y_disabled(true))
        };
        let card = card
            .child(div().w_full().h(px(1.)).bg(rgb(p.line)))
            .child(controls);
        let (message, color) = match &panel.result {
            None if panel.checking() => ("正在检查更新…".into(), p.accent),
            None if panel.seconds != 0 => ("GitHub 暂时无法检查更新。".into(), p.warning),
            None => return body.child(card),
            Some(Ok(Version::NoStable)) => ("暂未发布稳定版。".into(), p.quiet),
            Some(Ok(Version::Current)) => ("已是最新稳定版。".into(), p.success),
            Some(Ok(Version::Newer(v))) => (format!("发现新版本 {v}，尚未下载。"), p.accent),
            Some(Ok(Version::Earlier(v))) => (format!("当前版本较新，最新稳定版为 {v}。"), p.quiet),
            Some(Err(Failure::Cancelled)) => ("已取消检查。".into(), p.quiet),
            Some(Err(Failure::Session)) => {
                ("暂时无法确认 Windows 会话，请稍后重试。".into(), p.warning)
            }
            Some(Err(Failure::Network)) => ("无法连接 GitHub，请检查网络。".into(), p.danger),
            Some(Err(Failure::Timeout)) => ("检查超时，请稍后重试。".into(), p.danger),
            Some(Err(Failure::Limited)) => ("GitHub 暂时限制了检查频率。".into(), p.warning),
            Some(Err(Failure::Invalid)) => ("无法核对稳定版信息，请稍后重试。".into(), p.danger),
            Some(Err(Failure::Unavailable)) => ("暂时无法获取更新，请稍后重试。".into(), p.danger),
        };
        body.child(
            card.child(
                row()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        LiveRegion::new("update-status", message)
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(rgb(color)),
                    )
                    .when_some(panel.checked.clone(), |e, stamp| {
                        e.child(text(stamp, 13., p.quiet))
                    }),
            ),
        )
    }
}
