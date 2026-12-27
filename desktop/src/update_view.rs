use super::*;
mod licenses;
mod links;
mod maintenance;
pub(super) use maintenance::Maintenance;
mod startup;
use crate::{
    desktop_guard as guard,
    update::{self, Archive, Failure, Offer, Outcome, Progress, Version},
};
use gpui_kit::component::live_region::LiveRegion;
pub(super) use startup::Startup;
use std::{sync::mpsc, thread};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Check,
    Find(Archive),
    Signature,
    Download,
    Locate,
}

enum Reply {
    Checked(Outcome),
    Downloaded(Result<(), Failure>),
    Located(Result<(), Failure>),
    Signature(Result<update::Signature, Failure>),
}

struct Request {
    progress: Arc<Progress>,
    step: Step,
    since: Instant,
    epoch: u64,
    response: mpsc::Receiver<Reply>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

#[derive(Default)]
pub(super) struct Panel {
    reader: Option<licenses::Reader>,
    browser: links::Browser,
    pending: Option<Request>,
    signature: Option<Result<update::Signature, Failure>>,
    result: Option<Outcome>,
    archive: Option<Archive>,
    checked: Option<String>,
    saved: Option<Result<(), Failure>>,
    located: Option<Result<(), Failure>>,
    received: u64,
    publishing: bool,
    seconds: u64,
    task: Option<Task<()>>,
}

impl Panel {
    pub(super) fn checking(&self) -> bool {
        self.pending.is_some()
    }

    fn offer(&self) -> Option<&Offer> {
        match &self.result {
            Some(Ok(Version::Newer(offer) | Version::Archive(Some(offer)))) => Some(offer),
            _ => None,
        }
    }

    pub(super) fn can_download(&self) -> bool {
        !self.checking()
            && self.seconds == 0
            && self.offer().is_some()
            && !matches!(
                self.saved,
                Some(
                    Ok(())
                        | Err(Failure::Exists
                            | Failure::Changed
                            | Failure::Integrity
                            | Failure::Invalid)
                )
            )
    }

    fn downloading(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|job| job.step == Step::Download)
    }

    fn can_locate(&self) -> bool {
        !self.checking()
            && self.offer().is_some()
            && matches!(self.saved, Some(Ok(()) | Err(Failure::Exists)))
    }

    fn has_action(&self) -> bool {
        !self.publishing && (self.seconds == 0 || self.checking())
    }

    pub(super) fn cancel(&mut self) {
        self.browser.stop_handoff();
        if let Some(job) = &self.pending {
            if job.progress.cancel() {
                self.complete(job.failure(Failure::Cancelled));
            } else {
                self.publishing = job.progress.saving();
            }
        }
    }

    fn complete(&mut self, result: Reply) {
        self.pending = None;
        self.publishing = false;
        self.seconds = update::remaining();
        match result {
            Reply::Checked(reply) => {
                self.checked = reply.is_ok().then(checked_at);
                self.result = Some(reply);
            }
            Reply::Downloaded(result) => self.saved = Some(result),
            Reply::Located(result) => self.located = Some(result),
            Reply::Signature(status) => self.signature = Some(status),
        }
    }

    fn start(&mut self, step: Step, window: guard::Foreground) {
        match step {
            Step::Check | Step::Find(_) if self.checking() || update::remaining() > 0 => return,
            Step::Download if !self.can_download() => return,
            Step::Locate if !self.can_locate() => return,
            Step::Signature if self.checking() => return,
            _ => (),
        }
        if matches!(step, Step::Check | Step::Find(_)) {
            self.archive = match step {
                Step::Find(kind) => Some(kind),
                _ => None,
            };
            self.checked = None;
            self.result = None;
        }
        let package = self.offer().cloned();
        if step == Step::Signature {
            self.signature = None;
        } else {
            if step != Step::Locate {
                self.saved = None;
            }
            self.located = None;
            self.received = 0;
        }
        let epoch = guard::generation();
        let progress = Arc::new(Progress::default());
        let signal = progress.clone();
        let (send, response) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name(
                match step {
                    Step::Download => "download-update",
                    Step::Check => "check-update",
                    Step::Find(_) => "find-portable",
                    Step::Locate => "locate-update",
                    Step::Signature => "current-signature",
                }
                .into(),
            )
            .spawn(move || {
                let session = || epoch == guard::generation() && window.valid();
                let result = if step == Step::Signature {
                    Reply::Signature(update::signature(|| signal.active() && session()))
                } else if let Some(package) = package {
                    if step == Step::Locate {
                        Reply::Located(update::locate(&package, || signal.active() && session()))
                    } else {
                        Reply::Downloaded(update::download(&package, &signal, session))
                    }
                } else if session() {
                    let live = || signal.active() && session();
                    Reply::Checked(match step {
                        Step::Find(kind) => update::find_archive(kind, live),
                        _ => update::check(live),
                    })
                } else {
                    Reply::Checked(Err(Failure::Session))
                };
                let _ = send.send(result);
            });
        let job = Request {
            since: Instant::now(),
            progress,
            step,
            epoch,
            response,
        };
        if worker.is_ok() {
            self.pending = Some(job);
        } else {
            self.complete(job.failure(Failure::Unavailable));
        }
    }

    fn poll(&mut self) -> bool {
        if let Some(job) = &self.pending {
            if job.epoch != guard::generation() && !job.progress.saving() {
                self.cancel();
                return true;
            }
            if job.step == Step::Signature && job.since.elapsed() > Duration::from_secs(12) {
                self.complete(Reply::Signature(Err(Failure::Timeout)));
                return true;
            }
            let result = match job.response.try_recv() {
                Ok(reply) => reply,
                Err(mpsc::TryRecvError::Empty) => {
                    let next = job.progress.received();
                    let saving = job.progress.saving();
                    let changed = self.received != next || self.publishing != saving;
                    self.received = next;
                    self.publishing = saving;
                    return changed;
                }
                Err(mpsc::TryRecvError::Disconnected) => job.failure(Failure::Unavailable),
            };
            self.complete(result);
            return true;
        }
        let next = update::remaining();
        let changed = self.seconds != next;
        self.seconds = next;
        changed
    }
}

impl Request {
    fn failure(&self, reason: Failure) -> Reply {
        match self.step {
            Step::Check | Step::Find(_) => Reply::Checked(Err(reason)),
            Step::Download => Reply::Downloaded(Err(reason)),
            Step::Locate => Reply::Located(Err(reason)),
            Step::Signature => Reply::Signature(Err(reason)),
        }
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
        if let Some(reader) = &self.updates.reader {
            reader.title()
        } else if self.maintaining() {
            "版本维护"
        } else if self.updates_enabled() {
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
            || self.maintaining()
            || self.ask_close
            || !self.updates_enabled()
            || !w.is_window_active()
            || !w.is_visible()
        {
            return;
        }
        if matches!(id, ThirdParty | IconLicense | FindLicense) {
            self.updates.browser.stop_handoff();
            return self.license_action(id, w, cx);
        }
        if self.updates.reading() {
            return;
        }
        match id {
            VerifyApp | CheckUpdate | DownloadUpdate | LocateUpdate => self.updates.start(
                match id {
                    DownloadUpdate => Step::Download,
                    LocateUpdate => Step::Locate,
                    VerifyApp => Step::Signature,
                    _ => Step::Check,
                },
                guard::Foreground::read(w),
            ),
            StopUpdate => self.updates.cancel(),
            AutoUpdates | DisableAutoUpdates => {
                return self.change_auto_updates(id == AutoUpdates, w, cx);
            }
            ProjectHome | ReleaseNotes => return self.open_project(id, w, cx),
            _ => return,
        }
        let focus = if self.updates.has_action() {
            CheckUpdate
        } else {
            Back
        };
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }

    // A deadline belongs to the host, but work and results belong to this view.
    pub(super) fn sync_updates(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.sync_startup_updates(w, cx);
        if self.page != Page::Updates {
            if self.maintenance_section().is_none() {
                self.updates = Panel::default();
            }
            return;
        }
        if self.ask_close || !w.is_visible() || !w.is_window_active() {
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
                    let changed = panel.poll();
                    if !panel.has_action() && s.keys[CheckUpdate as usize].is_focused(w) {
                        s.keys[Back as usize].focus(w, cx);
                    }
                    if changed {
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
        if let Some(reader) = &self.updates.reader {
            return body.child(self.reader_view(reader, card, narrow, cx));
        }
        if self.maintaining() {
            return self.maintenance_view(body, card, narrow, cx);
        }
        let track = match env!("CARGO_PKG_VERSION_PRE") {
            "" => "稳定版",
            pre if pre.starts_with("dev.") => "开发版",
            _ => "预发布版",
        };
        let card = card
            .gap(dp(if narrow { 10. } else { 14. }))
            .py(dp(if narrow { 12. } else { 20. }))
            .child(
                row().gap(dp(12.)).child(logo(p.accent)).child(
                    col()
                        .gap(dp(4.))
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
        let verifying = panel
            .pending
            .as_ref()
            .is_some_and(|r| r.step == Step::Signature);
        let signature = match &panel.signature {
            _ if verifying => Some(("正在用 Windows 本机证书信息核对程序签名…", p.quiet)),
            Some(Ok(s)) => Some((s.message, if s.warning { p.warning } else { p.text })),
            Some(Err(Failure::Cancelled)) => Some(("已取消签名检查。", p.quiet)),
            Some(Err(Failure::Timeout)) => Some(("检查签名超时，请稍后重试。", p.warning)),
            Some(Err(Failure::Storage)) => {
                Some(("无法读取程序文件，请确认位于本机 NTFS 磁盘。", p.warning))
            }
            Some(Err(_)) => Some(("暂时无法检查程序签名，请稍后重试。", p.warning)),
            None => None,
        };
        let card = card
            .when(!panel.checking(), |e| {
                e.child(
                    row().child(
                        self.button(
                            VerifyApp,
                            "使用 Windows 本机证书信息检查当前程序签名",
                            false,
                            cx,
                        )
                        .child("检查当前程序签名")
                        .a11y_disabled(false),
                    ),
                )
            })
            .when_some(signature, |e, (message, color)| {
                e.child(
                    LiveRegion::new("program-signature", message)
                        .text_size(dp(14.))
                        .line_height(dp(20.))
                        .text_color(rgb(color)),
                )
            });
        let controls = row().justify_between().flex_wrap();
        let controls = controls.gap(dp(8.)).child(
            col()
                .gap(dp(4.))
                .child(bold("更新通道", 15., p.text))
                .child(text("稳定版 · GitHub", 14., p.quiet)),
        );
        let (id, label) = match (&panel.pending, &panel.result) {
            _ if verifying => (StopUpdate, "取消签名检查"),
            (Some(job), _) if job.step == Step::Locate => (StopUpdate, "取消定位"),
            (Some(job), _) if job.step == Step::Download => (StopUpdate, "取消下载"),
            (Some(_), _) => (StopUpdate, "取消检查"),
            _ if panel.archive.is_some() => (CheckUpdate, "检查更新"),
            (_, Some(Err(Failure::Cancelled)) | None) => (CheckUpdate, "检查更新"),
            (_, Some(Err(_))) => (CheckUpdate, "重试"),
            _ => (CheckUpdate, "重新检查"),
        };
        let controls = if panel.publishing {
            controls.child(text("正在保存…", 14., p.quiet).a11y_disabled(true))
        } else if panel.has_action() {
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
            .child(div().w_full().h(dp(1.)).bg(rgb(p.line)))
            .child(controls)
            .child(self.auto_updates_control(cx))
            .when(!panel.checking(), |e| {
                e.child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .justify_between()
                        .gap(dp(8.))
                        .child(text("升级、回退与卸载", 14., p.text))
                        .child(
                            self.button(VersionMaintenance, "版本维护", false, cx)
                                .child("版本维护")
                                .a11y_disabled(false),
                        ),
                )
            })
            .when(!panel.checking(), |e| {
                e.child(
                    row()
                        .gap(dp(8.))
                        .flex_wrap()
                        .child(
                            self.button(ProjectHome, "在浏览器打开 GitHub 项目主页", false, cx)
                                .child("GitHub 项目主页")
                                .a11y_disabled(false),
                        )
                        .child(
                            self.button(ReleaseNotes, "在浏览器打开发行说明", false, cx)
                                .child("发行说明")
                                .a11y_disabled(false),
                        )
                        .child(
                            self.button(ThirdParty, "第三方声明", false, cx)
                                .child("第三方声明")
                                .a11y_disabled(false),
                        )
                        .child(
                            self.button(IconLicense, "PulsoIcon 开源协议", false, cx)
                                .child("PulsoIcon 开源协议")
                                .a11y_disabled(false),
                        ),
                )
                .when_some(panel.browser.message(), |e, message| {
                    e.child(
                        LiveRegion::new("browser-status", message)
                            .text_size(dp(14.))
                            .line_height(dp(20.))
                            .text_color(rgb(
                                if matches!(panel.browser, links::Browser::Pending { .. }) {
                                    p.quiet
                                } else {
                                    p.warning
                                },
                            )),
                    )
                })
            });
        let (message, color) = match &panel.result {
            None if verifying => return body.child(card),
            None if panel.checking() && panel.archive.is_some() => {
                ("正在查找便携版…".into(), p.accent)
            }
            None if panel.checking() => ("正在检查更新…".into(), p.accent),
            Some(Ok(Version::Archive(None))) => {
                ("最近 10 条发布记录中没有符合条件的便携版。".into(), p.quiet)
            }
            Some(Ok(Version::Archive(Some(offer)))) => {
                if panel.archive == Some(Archive::Previous) {
                    (
                        format!(
                            "找到较早的稳定版 {}。旧版可能缺少安全修复，请先备份设置。",
                            offer.version()
                        ),
                        p.warning,
                    )
                } else {
                    (
                        format!("当前稳定版 {}，可在升级前留存。", offer.version()),
                        p.text,
                    )
                }
            }
            None if panel.seconds != 0 => ("GitHub 暂时无法检查更新。".into(), p.warning),
            None => return body.child(card),
            Some(Ok(Version::NoStable)) => ("暂未发布稳定版。".into(), p.quiet),
            Some(Ok(Version::Current)) => ("已是最新稳定版。".into(), p.success),
            Some(Ok(Version::Newer(offer))) => {
                (format!("发现新版本 {}", offer.version()), p.accent)
            }
            Some(Ok(Version::Earlier(v))) => (format!("当前版本较新，最新稳定版为 {v}。"), p.quiet),
            Some(Err(Failure::Cancelled)) => ("已取消检查。".into(), p.quiet),
            Some(Err(Failure::Session)) => {
                ("暂时无法确认 Windows 会话，请稍后重试。".into(), p.warning)
            }
            Some(Err(Failure::Network)) => ("无法连接 GitHub，请检查网络。".into(), p.danger),
            Some(Err(Failure::Timeout)) => ("检查超时，请稍后重试。".into(), p.danger),
            Some(Err(Failure::Limited)) => {
                ("暂时无法从 GitHub 检查更新，请稍后重试。".into(), p.warning)
            }
            Some(Err(Failure::Invalid)) => ("无法核对稳定版信息，请稍后重试。".into(), p.danger),
            Some(Err(Failure::Storage)) => ("无法核对自动检查时间，请手动检查。".into(), p.warning),
            Some(Err(
                Failure::Integrity | Failure::Exists | Failure::Changed | Failure::Unavailable,
            )) => ("暂时无法获取更新，请稍后重试。".into(), p.danger),
        };
        let card = card.child(
            row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(dp(6.))
                .child(
                    LiveRegion::new("update-status", message)
                        .text_size(dp(14.))
                        .line_height(dp(20.))
                        .text_color(rgb(color)),
                )
                .when_some(panel.checked.clone(), |e, stamp| {
                    e.child(text(stamp, 13., p.quiet))
                }),
        );
        match panel.offer() {
            Some(offer) => body.child(self.offer_view(card, offer, cx)),
            None => body.child(card),
        }
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1_048_576 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.)
    }
}

impl Desktop {
    fn offer_view(&self, card: Div, offer: &Offer, cx: &Context<Self>) -> Div {
        let panel = &self.updates;
        let p = self.ink;
        let can_save = panel.can_download();
        let saving = panel.downloading();
        let total = offer.size();
        let status = match panel.saved {
            None if panel.publishing => ("核对完成，正在保存便携版…", p.accent),
            None if saving && panel.received >= total => ("正在核对文件与发布记录…", p.accent),
            None if saving && panel.received == 0 => ("正在获取更新包…", p.accent),
            None if saving => ("正在下载便携版。切换窗口会取消下载。", p.accent),
            None => ("下载后自动校验，不会安装或运行。", p.quiet),
            Some(Ok(())) => (
                "已保存到「下载」。SHA-256 与发布记录一致，未验证发布者签名。",
                p.success,
            ),
            Some(Err(Failure::Cancelled)) => ("已取消下载。", p.quiet),
            Some(Err(Failure::Exists)) => (
                "「下载」中已有同名文件，未覆盖。移走后可重新检查。",
                p.warning,
            ),
            Some(Err(Failure::Changed)) if panel.archive.is_some() => {
                ("发布记录已变化，请从「版本维护」重新查找。", p.warning)
            }
            Some(Err(Failure::Changed)) => ("发布记录已更改，请重新检查更新。", p.warning),
            Some(Err(Failure::Limited)) => ("下载服务暂时不可用，请稍后重试。", p.warning),
            Some(Err(Failure::Timeout)) => ("下载超时，请检查网络后重试。", p.danger),
            Some(Err(Failure::Storage)) => (
                "无法保存。请确认「下载」位于本机 NTFS 磁盘，空间充足且可以写入。",
                p.danger,
            ),
            Some(Err(Failure::Invalid | Failure::Integrity)) => {
                ("无法核对更新包，已停止下载。请重新检查更新。", p.danger)
            }
            Some(Err(Failure::Network | Failure::Unavailable | Failure::Session)) => {
                ("未能下载更新，请稍后重试。", p.danger)
            }
        };
        let status = if panel
            .pending
            .as_ref()
            .is_some_and(|r| r.step == Step::Locate)
        {
            ("正在核对「下载」中的便携包…", p.accent)
        } else {
            match panel.located {
                None => status,
                Some(Ok(())) => (
                    "文件与发布记录一致，已请求在资源管理器中显示。尚未验证发布者签名。",
                    p.success,
                ),
                Some(Err(Failure::Integrity)) => (
                    "同名文件与发布记录不符，请勿使用。请移走后重新下载。",
                    p.danger,
                ),
                Some(Err(Failure::Cancelled)) => ("已停止定位。可以在「下载」中查看。", p.quiet),
                Some(Err(Failure::Timeout)) => ("定位超时，请稍后重试。", p.warning),
                Some(Err(Failure::Storage)) => (
                    "无法读取同名文件。若已移动或删除，可重新检查更新。",
                    p.warning,
                ),
                Some(Err(_)) => ("资源管理器未响应，请稍后重试。", p.warning),
            }
        };
        let caption = if saving {
            format!(
                "{} / {}  ·  {}%",
                size(panel.received),
                size(total),
                panel.received * 100 / total
            )
        } else {
            format!("便携版 ZIP  ·  {}", size(total))
        };
        card.child(
            col()
                .w_full()
                .gap(dp(8.))
                .child(bold(caption, 15., p.text))
                .child(text(offer.filename().replace('-', "-\u{200b}"), 13., p.quiet).w_full())
                .when(saving, |view| {
                    view.child(
                        div()
                            .w_full()
                            .h(dp(5.))
                            .rounded_full()
                            .bg(rgb(p.line))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(p.accent))
                                    .w(relative(panel.received as f32 / total as f32)),
                            ),
                    )
                })
                .child(
                    LiveRegion::new("portable-transfer", status.0)
                        .text_size(dp(14.))
                        .line_height(dp(20.))
                        .text_color(rgb(status.1)),
                )
                .when(panel.can_locate(), |view| {
                    let locate = if matches!(panel.saved, Some(Err(Failure::Exists))) {
                        "核对并定位同名文件"
                    } else {
                        "在文件夹中显示"
                    };
                    view.child(
                        row().child(
                            self.button(LocateUpdate, locate, false, cx)
                                .child(locate)
                                .a11y_disabled(false),
                        ),
                    )
                })
                .when(can_save, |view| {
                    view.child(
                        row()
                            .flex_wrap()
                            .gap(dp(10.))
                            .child(
                                self.button(DownloadUpdate, "下载便携版", false, cx)
                                    .child("下载便携版")
                                    .a11y_disabled(false),
                            )
                            .child(text(
                                "保存到 Windows「下载」文件夹，不覆盖已有文件。",
                                13.,
                                p.quiet,
                            )),
                    )
                }),
        )
    }
}
