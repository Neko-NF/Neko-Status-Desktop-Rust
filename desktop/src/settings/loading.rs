//! No permissions are restored until both local reads belong to this
//! window. Closing a window drops its result, never the current settings.
use super::*;
use crate::{
    desktop_guard as guard,
    device::State,
    preferences::{Profile, Recovered},
    vault::startup::{Plan, Ticket},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::SystemTime,
};

const TIMEOUT: Duration = Duration::from_secs(8);
const SLOW: &str = "读取超时。请稍后重试，本次不会自动上报。";
const FAILED: &str = "无法读取本机设置。请检查文件和权限后重试。";
const CANCELLED: &str = "已取消读取，本次不会自动上报。";
const INTERRUPTED: &str = "桌面状态已变化，请重新读取设置。";
static READING: AtomicBool = AtomicBool::new(false);

struct Reader;
impl Drop for Reader {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

enum Loaded {
    Settings {
        profile: Profile,
        first: bool,
        matching: bool,
        confirmed: Option<(Ticket, Plan)>,
    },
    Reopened(Recovered),
}

struct Job {
    request: Option<SyncSender<Option<Ticket>>>,
    reply: Receiver<Result<Loaded, &'static str>>,
}

struct Pending {
    since: Instant,
    wall: SystemTime,
    epoch: u64,
    untouched: bool,
    job: Option<Job>,
}

#[derive(Default)]
pub(crate) struct Opening {
    pending: Option<Pending>,
    problem: Option<&'static str>,
    task: Option<Task<()>>,
}

impl Opening {
    pub(crate) fn visible(&self) -> bool {
        self.pending.is_some() || self.problem.is_some()
    }

    pub(crate) fn interrupt(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.untouched = false;
        }
    }

    pub(crate) fn focus(&self) -> Intent {
        if self.problem.is_some() {
            RetryRestore
        } else {
            CancelRestore
        }
    }
}

impl Pending {
    fn read(
        &mut self,
        profile: &Profile,
        host: &device::Device,
        welcome: bool,
        visible: bool,
    ) -> Result<Option<Loaded>, &'static str> {
        let elapsed = self.since.elapsed();
        if self.epoch != guard::generation() {
            return Err(INTERRUPTED);
        }
        if elapsed >= TIMEOUT
            || !self.wall.elapsed().is_ok_and(|age| {
                age < TIMEOUT && age.abs_diff(elapsed) <= Duration::from_millis(500)
            })
        {
            return Err(SLOW);
        }
        if self.job.is_none() {
            if host.revisions.writing_preferences() {
                return Ok(None);
            }
            let recover = profile.recovery();
            if profile.saving() && recover.is_none() {
                return Ok(None);
            }
            if READING.swap(true, Ordering::AcqRel) {
                return Ok(None);
            }
            let reader = Reader;
            let revisions = host.revisions.clone();
            let (request, ticket) = mpsc::sync_channel::<Option<Ticket>>(1);
            let (send, reply) = mpsc::sync_channel(1);
            let start = self.since;
            std::thread::Builder::new()
                .name("read-settings".into())
                .spawn(move || {
                    let read = || {
                        if let Some(load) = recover {
                            return Ok(Loaded::Reopened(load()));
                        }
                        let profile = Profile::load(revisions);
                        if !profile.available() {
                            return Err(FAILED);
                        }
                        let first = welcome && profile.first_window();
                        // Pairing may still be reading WinCred. Wait only on
                        // this thread. A closed channel cannot offer a plan.
                        let ticket = ticket
                            .recv_timeout(TIMEOUT.saturating_sub(start.elapsed()))
                            .map_err(|_| SLOW)?;
                        let confirmed = ticket.and_then(|t| t.plan(&profile).map(|p| (t, p)));
                        let matching = profile.matches_grant();
                        Ok(Loaded::Settings {
                            profile,
                            first,
                            matching,
                            confirmed,
                        })
                    };
                    let result = read();
                    drop(reader);
                    let _ = send.send(result);
                })
                .map_err(|_| FAILED)?;
            self.job = Some(Job {
                request: Some(request),
                reply,
            });
        }
        let Some(job) = self.job.as_mut() else {
            return Ok(None);
        };
        // The first Windows activation can follow window creation. A real
        // blur consumes the opportunity immediately, even on a quick return.
        if self.untouched && !visible && elapsed < Duration::from_millis(750) {
            return Ok(None);
        }
        if host.state() != State::Reading
            && let Some(request) = job.request.take()
        {
            let ticket = host
                .cold_start
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|cold| cold.ticket.clone());
            let _ = request.send(ticket);
        }
        match job.reply.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(FAILED),
        }
    }
}

impl Desktop {
    pub(crate) fn open_settings_file(
        &mut self,
        initial: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !initial {
            let mut host = self.host.borrow_mut();
            host.skip_launch();
            host.retry_restore();
        }
        self.opening = Opening {
            pending: Some(Pending {
                since: Instant::now(),
                wall: SystemTime::now(),
                epoch: guard::generation(),
                untouched: initial && !self.profile.saving(),
                job: None,
            }),
            ..Default::default()
        };
        self.keys[CancelRestore as usize].focus(w, cx);
        self.opening.task = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                if !weak
                    .update_in(cx, |s, w, cx| s.poll_opening(w, cx))
                    .unwrap_or(false)
                {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
        }));
        cx.notify();
    }

    fn fail_opening(&mut self, reason: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        self.opening = Opening {
            problem: Some(reason),
            ..Default::default()
        };
        let mut host = self.host.borrow_mut();
        host.cancel_restore();
        host.pause();
        drop(host);
        if !self.ask_close {
            self.keys[RetryRestore as usize].focus(w, cx);
        }
        cx.notify();
    }

    fn poll_opening(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(read) = self.opening.pending.as_mut() else {
            return false;
        };
        let reading_pair = self.host.borrow().state() == State::Reading;
        if reading_pair && let Some(launch) = self.host.borrow_mut().poll_restore() {
            read.untouched &= launch;
            cx.notify();
        }
        let welcome = self.fixed.is_none() && !flag("--background");
        let visible = w.is_window_active() && w.is_visible() && !self.ask_close;
        let starting = read.job.is_none();
        let result = read.read(&self.profile, &self.host.borrow(), welcome, visible);
        if starting && read.job.is_some() {
            cx.notify();
        }
        let loaded = match result {
            Ok(Some(loaded)) => loaded,
            Ok(None) => return true,
            Err(reason) => {
                self.fail_opening(reason, w, cx);
                return false;
            }
        };
        let mut launch = read.untouched && visible;
        self.opening = Opening::default();
        let confirmed = match loaded {
            Loaded::Settings {
                profile,
                first,
                matching,
                confirmed,
            } => {
                if !matching && self.host.borrow().snapshot().active {
                    self.host.borrow_mut().pause();
                }
                self.offer_pending = launch && first;
                self.profile = profile;
                confirmed
            }
            Loaded::Reopened(saved) => {
                launch = false;
                self.save_notice = saved.apply(&mut self.profile);
                if self.save_notice.is_none() || !self.profile.available() {
                    self.fail_opening(FAILED, w, cx);
                    return false;
                }
                None
            }
        };
        if !launch {
            self.host.borrow_mut().skip_launch();
        }
        let mut missed = self.save_failed;
        if let Some(saved) = self.profile.reopened_preferences() {
            missed |= !saved;
            self.save_notice = Some(if saved {
                "上次更改的偏好已保存。"
            } else {
                "上次偏好未保存，请重新设置。"
            });
        }
        self.sync_local_settings(initial_prefs(self.profile.prefs), w, cx);
        self.save_failed = missed;
        #[cfg(windows)]
        {
            self.finish_notice_limit();
            if self.profile.notices_muted() && self.profile.requested_limit().is_none() {
                self.save_notice = Some("本次仍静音，请在「本机提醒」核对通知偏好。");
            }
            notice_view::sync(&self.profile);
        }
        if !self.ask_close {
            self.keys[Home as usize].focus(w, cx);
        }
        self.finish_restore(launch, confirmed, w, cx);
        cx.notify();
        false
    }

    pub(crate) fn opening_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_window_active() || !w.is_visible() || self.ask_close {
            return;
        }
        match id {
            CancelRestore if self.opening.pending.is_some() => self.fail_opening(CANCELLED, w, cx),
            RetryRestore if self.opening.problem.is_some() => self.open_settings_file(false, w, cx),
            LocalBackups
                if self.opening.problem == Some(FAILED)
                    && !self.profile.saving()
                    && cfg!(windows)
                    && self.persist
                    && !self.rehearse =>
            {
                self.opening = Opening::default();
                self.host.borrow_mut().skip_launch();
                self.page = Page::Settings;
                self.settings_section = Section::Backups;
                self.keys[Back as usize].focus(w, cx);
                self.transfer_action(LocalBackups, w, cx);
                cx.notify();
            }
            Home if self.opening.problem.is_some() && !self.profile.saving() => {
                self.opening = Opening::default();
                self.keys[Home as usize].focus(w, cx);
                cx.notify();
            }
            Pause => {
                self.host.borrow_mut().pause();
                self.keys[self.opening.focus() as usize].focus(w, cx);
                cx.notify();
            }
            QuitNow => {
                self.opening = Opening::default();
                self.host.borrow_mut().exit(false);
                cx.quit();
            }
            _ => (),
        }
    }

    pub(crate) fn opening_view(&self, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let active = self.host.borrow().snapshot().active;
        let problem = self.opening.problem;
        let button = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .child(label)
                .a11y_disabled(false)
        };
        let message = problem.unwrap_or(if self.host.borrow().revisions.writing_preferences() {
            "正在保存上次更改的偏好…"
        } else if self.profile.saving() {
            "正在核对上次保存…"
        } else if self
            .opening
            .pending
            .as_ref()
            .is_some_and(|r| r.job.is_none())
            && READING.load(Ordering::Acquire)
        {
            "正在等待上次读取结束…"
        } else if self.host.borrow().state() == State::Reading {
            "正在读取本机设置和设备配对…"
        } else {
            "正在读取本机设置…"
        });
        let controls = row()
            .flex_wrap()
            .gap(dp(8.))
            .when(active, |e| e.child(button(Pause, "暂停上报")))
            .child(if problem.is_some() {
                button(RetryRestore, "重新读取")
            } else {
                button(CancelRestore, "取消读取")
            })
            .when(
                problem == Some(FAILED)
                    && !self.profile.saving()
                    && cfg!(windows)
                    && self.persist
                    && !self.rehearse,
                |e| e.child(button(LocalBackups, "查看备份")),
            )
            .when(problem.is_some() && !self.profile.saving(), |e| {
                e.child(button(Home, "仅查看本机"))
            })
            .child(button(QuitNow, "退出程序"));
        col()
            .size_full()
            .font(self.fonts.active.clone())
            .bg(rgb(p.base))
            .text_color(rgb(p.text))
            .p(dp(20.))
            .items_center()
            .justify_center()
            .capture_any_mouse_down(cx.listener(|s, _, _, _| {
                s.opening.interrupt();
                s.host.borrow_mut().skip_launch();
            }))
            .capture_key_down(cx.listener(Self::capture_key))
            .on_key_down(cx.listener(Self::key))
            .child(
                col()
                    .gap(dp(15.))
                    .w_full()
                    .max_w(dp(520.))
                    .child(row().gap(dp(10.)).child(logo(p.accent)).child(bold(
                        "Neko Desktop",
                        20.,
                        p.text,
                    )))
                    .child(
                        gpui_kit::component::live_region::LiveRegion::new(
                            "opening-settings",
                            message,
                        )
                        .text_size(dp(15.))
                        .line_height(dp(21.))
                        .text_color(rgb(if problem.is_some() { p.warning } else { p.text })),
                    )
                    .when(active, |e| {
                        e.child(text("设备状态正在后台上报。", 14., p.quiet))
                    })
                    .child(controls),
            )
    }
}
