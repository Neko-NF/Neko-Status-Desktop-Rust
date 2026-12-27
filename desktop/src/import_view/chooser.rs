//! Discovery only lists metadata. Reading one choice, reviewing it and
//! committing it are separate steps. No user-supplied paths reach the reader.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
enum Choice {
    Existing(migration::Source),
    Example { backup: bool },
}

impl Choice {
    fn label(&self) -> &'static str {
        match self {
            Self::Existing(source) => source.label,
            Self::Example { backup: false } => "演示 · v1 主文件",
            Self::Example { backup: true } => "演示 · Electron v2 备份",
        }
    }

    fn backup(&self) -> bool {
        match self {
            Self::Existing(source) => source.backup,
            Self::Example { backup } => *backup,
        }
    }
}

pub(super) fn modified(timestamp: Option<SystemTime>) -> String {
    let time = timestamp
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok());
    let Some(utc) = time else {
        return "修改时间未知".to_string();
    };
    let (date, zone) = time::UtcOffset::local_offset_at(utc)
        .ok()
        .and_then(|zone| utc.checked_to_offset(zone))
        .map_or((utc, " UTC"), |t| (t, ""));
    format!(
        "修改于 {:04}-{:02}-{:02}  {:02}:{:02}{}",
        date.year(),
        date.month() as u8,
        date.day(),
        date.hour(),
        date.minute(),
        zone
    )
}

struct Item {
    choice: Choice,
    when: Option<String>,
    handle: FocusHandle,
}

pub(super) struct Choices {
    items: Vec<Item>,
    epoch: u64,
    opened: Instant,
    error: Option<String>,
}

impl Choices {
    fn new(list: Vec<Choice>, epoch: u64, cx: &mut Context<Desktop>) -> Self {
        let items = list
            .into_iter()
            .map(|choice| Item {
                when: match &choice {
                    Choice::Existing(s) => Some(modified(s.modified)),
                    _ => None,
                },
                choice,
                handle: cx.focus_handle().tab_stop(true),
            })
            .collect();
        Self {
            items,
            epoch,
            opened: Instant::now(),
            error: None,
        }
    }
    fn live(&self) -> bool {
        self.epoch == guard::generation() && self.opened.elapsed() < TIMEOUT
    }
}

enum Request {
    Cleanup,
    Local,
    Discover,
    Read(Choice),
    Revert,
}

enum Found {
    Cleanup,
    Local(Box<preferences::Backups>),
    Options(Vec<Choice>),
    Preview(Option<migration::Preview>, bool),
}

impl Request {
    fn run(
        self,
        demo: bool,
        local: Option<&preferences::Profile>,
        fonts: &[preferences::UiFont],
        live: impl Fn() -> bool,
    ) -> Result<Found, &'static str> {
        match self {
            Self::Cleanup if !demo && local.is_some() => Ok(Found::Cleanup),
            Self::Local if !demo => Ok(Found::Local(Box::new(local.ok_or(EXPIRED)?.backups()?))),
            Self::Discover if demo => Ok(Found::Options(vec![
                Choice::Example { backup: false },
                Choice::Example { backup: true },
            ])),
            Self::Discover => {
                let choices = migration::sources(&live)?;
                if choices.is_empty() || choices.len() > migration::MAX_SOURCES {
                    return Err("找不到可安全预览的旧版配置。");
                }
                Ok(Found::Options(
                    choices.into_iter().map(Choice::Existing).collect(),
                ))
            }
            Self::Read(Choice::Existing(source)) if !demo => Ok(Found::Preview(
                Some(source.preview_while(fonts, live)?),
                source.backup,
            )),
            Self::Read(Choice::Example { backup }) if demo => Ok(Found::Preview(None, backup)),
            Self::Revert => Ok(Found::Preview(None, false)),
            _ => Err(EXPIRED),
        }
    }
}

impl Transfer {
    pub fn scroll_step(&self) -> usize {
        if !self.busy() {
            0
        } else if self.reading {
            1
        } else if let Some(draft) = &self.cleanup {
            draft.phase()
        } else if let Some(s) = &self.shelf {
            s.phase()
        } else if self.review.is_some() {
            2
        } else {
            3
        }
    }
    pub fn choosing(&self) -> bool {
        self.choices.is_some() && !self.reading && self.review.is_none()
    }
}

impl Desktop {
    pub(super) fn start_cleanup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.read_source(Request::Cleanup, w, cx);
    }

    pub(super) fn start_backups(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.read_source(Request::Local, w, cx);
    }
    pub(super) fn start_transfer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let revert = self.profile.can_undo() || self.transfer.sample_before.is_some();
        self.read_source(
            if revert {
                Request::Revert
            } else {
                Request::Discover
            },
            w,
            cx,
        );
    }

    fn choose_source(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.transfer.choosing() {
            return;
        }
        let Some(choices) = &self.transfer.choices else {
            return;
        };
        let Some(item) = choices.items.get(index) else {
            return;
        };
        if !choices.live() {
            self.expire_import(EXPIRED, w, cx);
            return;
        }
        self.read_source(Request::Read(item.choice.clone()), w, cx);
    }

    pub(super) fn expire_import(
        &mut self,
        message: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_import_focus(w, cx);
        self.transfer.dismiss();
        self.transfer.notice = Some(message);
        cx.notify();
    }

    fn read_source(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        let demo = flag("--demo");
        if self.page != Page::Settings
            || !w.is_window_active()
            || !w.is_visible()
            || self.ask_close
            || self.rehearse
            || self.host.borrow().snapshot().active
            || !(demo || (cfg!(windows) && self.persist))
            || (self.storage_unavailable()
                && (!matches!(request, Request::Local) || self.profile.saving()))
        {
            return;
        }
        let window = guard::Foreground::read(w);
        let epoch = guard::generation();
        if !demo && !window.valid() {
            self.expire_import("请在桌面解锁后重新预览。", w, cx);
            return;
        }
        let selected = if let Request::Read(choice) = &request {
            Some(choice.label())
        } else {
            self.transfer.dismiss();
            None
        };
        self.transfer.review = None;
        self.transfer.notice = None;
        self.transfer.reading = true;
        let fonts = self.fonts.families.clone();
        let revision = self.profile.settings_source();
        let local =
            (!demo && !matches!(request, Request::Discover)).then(|| self.profile.snapshot());
        let started = Instant::now();
        self.keys[CancelImport as usize].focus(w, cx);
        self.transfer.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let valid = move || {
                epoch == guard::generation()
                    && started.elapsed() < TIMEOUT
                    && (demo || window.valid())
            };
            // A file read may already be in progress when the user leaves.
            // Dropping the UI task must also stop subsequent file reads.
            let reading = std::sync::Arc::new(());
            let ticket = std::sync::Arc::downgrade(&reading);
            let result = cx
                .background_executor()
                .spawn(async move {
                    let live = || ticket.strong_count() != 0 && valid();
                    if !live() {
                        return Err(EXPIRED);
                    }
                    let found = request.run(demo, local.as_ref(), &fonts, &live)?;
                    if let Some(profile) = local
                        && (!live()
                            || ((profile.available() || !matches!(found, Found::Local(_)))
                                && !profile.current()))
                    {
                        return Err("本机设置尚未保存或已更改，请重新打开窗口核对。");
                    }
                    Ok(found)
                })
                .await;
            drop(reading);
            if !weak
                .update_in(cx, |s, w, cx| {
                    if !valid()
                        || !w.is_visible()
                        || !w.is_window_active()
                        || s.page != Page::Settings
                        || s.host.borrow().snapshot().active
                    {
                        s.expire_import(EXPIRED, w, cx);
                        return false;
                    }
                    s.transfer.reading = false;
                    let result = result.and_then(|found| {
                        match found {
                            Found::Cleanup => {
                                if !revision.matches(&s.profile) || !s.cleanup_available() {
                                    return Err(EXPIRED);
                                }
                                s.transfer.cleanup = Some(cleanup::Draft::new(revision, epoch));
                            }
                            Found::Local(slots) => {
                                if !revision.matches(&s.profile) {
                                    return Err(EXPIRED);
                                }
                                s.transfer.shelf = Some(backup::Shelf::new(slots, epoch));
                            }
                            Found::Options(list) => {
                                s.transfer.choices = Some(Choices::new(list, epoch, cx))
                            }
                            Found::Preview(file, backup) => {
                                if !demo && !revision.matches(&s.profile) {
                                    return Err(EXPIRED);
                                }
                                let review = s.make_review(file, backup, epoch)?;
                                s.transfer.choices = None;
                                s.transfer.review = Some(review);
                            }
                        }
                        Ok(())
                    });
                    if let Err(error) = result {
                        if let Some(choices) =
                            s.transfer.choices.as_mut().filter(|list| list.live())
                        {
                            choices.error = Some(match selected {
                                Some(label) => format!("「{label}」{error}"),
                                None => error.to_string(),
                            });
                        } else {
                            s.expire_import(error, w, cx);
                            return false;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false)
            {
                return;
            }
            let mut ready = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| {
                        if let Some(draft) = &s.transfer.cleanup {
                            if !draft.live(&s.profile)
                                || !s.cleanup_available()
                                || !w.is_visible()
                                || !w.is_window_active()
                                || !window.valid()
                                || s.page != Page::Settings
                            {
                                s.expire_import(EXPIRED, w, cx);
                                return false;
                            }
                            if ready != draft.ready() {
                                ready = draft.ready();
                                cx.notify();
                            }
                            return true;
                        }
                        if let Some(shelf) = &s.transfer.shelf
                            && shelf.live()
                        {
                            if ready != shelf.ready() {
                                ready = shelf.ready();
                                cx.notify();
                            }
                            return true;
                        }
                        if s.transfer.choices.as_ref().is_some_and(Choices::live) {
                            return true;
                        }
                        let Some(review) = s.transfer.review.as_ref().filter(|r| r.live()) else {
                            s.expire_import(EXPIRED, w, cx);
                            return false;
                        };
                        if ready != review.ready() {
                            ready = review.ready();
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub(super) fn choose_panel(&self, mut panel: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let Some(choices) = &self.transfer.choices else {
            return panel;
        };
        panel = panel
            .child(bold("选择旧版配置", 18., p.text))
            .child(text(
                if flag("--demo") {
                    "只预览示例，不读取本机文件。"
                } else {
                    "只导入所选配置，其他文件里的排除项不会合并。旧文件保持不变。"
                },
                14.,
                p.quiet,
            ))
            .when(choices.items.iter().any(|item| item.choice.backup()), |e| {
                e.child(text("备份可能缺少最近添加的排除项。", 13., p.warning))
            })
            .when_some(choices.error.as_ref(), |e, problem| {
                e.child(text(problem.clone(), 14., p.danger))
            });
        for (i, item) in choices.items.iter().enumerate() {
            let label = item.choice.label();
            panel = panel.child(
                row()
                    .w_full()
                    .p(dp(12.))
                    .rounded(dp(8.))
                    .gap(dp(8.))
                    .bg(rgb(p.base))
                    .id(("source", i))
                    .role(Role::Button)
                    .aria_label(format!(
                        "预览 {label} {}",
                        item.when.as_deref().unwrap_or("")
                    ))
                    .track_focus(&item.handle)
                    .cursor_pointer()
                    .hover(move |e| e.bg(rgb(p.selected)))
                    .focus_visible(move |e| {
                        e.shadow(vec![
                            BoxShadow::new(px(0.), px(0.), rgb(p.focus).into())
                                .spread_radius(px(2.)),
                        ])
                    })
                    .child(
                        col()
                            .flex_1()
                            .gap(dp(3.))
                            .child(bold(label, 14., p.text))
                            .when_some(item.when.as_ref(), |e, time| {
                                e.child(text(time.clone(), 13., p.quiet))
                            }),
                    )
                    .child(
                        row()
                            .gap(dp(4.))
                            .flex_none()
                            .child(text("预览", 14., p.accent))
                            .child(Icon::Next.draw(p.accent, 16.)),
                    )
                    .on_click(cx.listener(move |s, event, w, cx| {
                        s.clicks.protect(event);
                        s.choose_source(i, w, cx);
                    }))
                    .a11y_disabled(false),
            );
        }
        panel.child(
            row()
                .gap(dp(8.))
                .child(
                    self.button(CancelImport, "取消", false, cx)
                        .child("取消")
                        .a11y_disabled(false),
                )
                .when(!flag("--demo"), |e| {
                    e.child(
                        self.button(ChooseSource, "刷新列表", false, cx)
                            .child("刷新列表")
                            .a11y_disabled(false),
                    )
                }),
        )
    }
}
