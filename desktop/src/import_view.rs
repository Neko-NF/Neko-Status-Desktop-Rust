//! A local review has its own lifetime and never grants permission to report.
use super::*;
use crate::desktop_guard as guard;
mod backup;
mod chooser;
mod cleanup;
mod groups;

const PERIODS: [(Intent, u32, &str); 7] = [
    (Every5, 5, "5 秒"),
    (Every10, 10, "10 秒"),
    (Every15, 15, "15 秒"),
    (Every30, 30, "30 秒"),
    (Every60, 60, "1 分"),
    (Every120, 120, "2 分"),
    (Every300, 300, "5 分"),
];
const EXPIRED: &str = "本次预览已失效，请重新核对。";
const TIMEOUT: Duration = Duration::from_secs(120);

enum Source {
    File(migration::Preview),
    Local(Box<preferences::Backup>),
    Revert,
    Sample,
    RevertSample,
}

struct Review {
    source: Source,
    backup: bool,
    label: &'static str,
    next: Preferences,
    selection: migration::Selection,
    changed: Option<Instant>,
    rules_confirmed: bool,
    seconds: u32,
    rules: Vec<String>,
    since: Instant,
    epoch: u64,
}

impl Review {
    fn selected(&self, current: Preferences, seconds: u32) -> (Preferences, u32) {
        self.selection
            .apply((current, seconds), (self.next, self.seconds))
    }

    fn missing_original(&self) -> bool {
        matches!(&self.source, Source::Local(slot) if slot.missing_original())
    }

    fn repairing(&self) -> bool {
        matches!(&self.source,Source::Local(slot) if slot.repairs())
    }
    fn actionable(&self, current: Preferences, seconds: u32, rules: &[String]) -> bool {
        if self.repairing() {
            return self.rules_confirmed;
        }
        self.reverting()
            || self.selected(current, seconds) != (current, seconds)
            || self.rules != rules
    }

    fn live(&self) -> bool {
        self.epoch == guard::generation() && self.since.elapsed() < TIMEOUT
    }
    fn ready(&self) -> bool {
        self.live() && self.changed.unwrap_or(self.since).elapsed() >= Duration::from_millis(600)
    }
    fn reverting(&self) -> bool {
        matches!(self.source, Source::Revert | Source::RevertSample)
    }
}

#[derive(Default)]
pub(super) struct Transfer {
    review: Option<Review>,
    choices: Option<chooser::Choices>,
    shelf: Option<backup::Shelf>,
    cleanup: Option<cleanup::Draft>,
    reading: bool,
    task: Option<Task<()>>,
    notice: Option<&'static str>,
    sample_before: Option<(Preferences, u32, usize)>,
    pub(super) startup_note: Option<&'static str>,
}

impl Transfer {
    pub(super) fn feedback(&self) -> Option<String> {
        match (self.notice, self.startup_note) {
            (Some(result), Some(startup)) => Some(format!("{result} {startup}")),
            (result, startup) => result.or(startup).map(str::to_owned),
        }
    }

    pub(super) fn edit_sample(&mut self, current: &[String], next: &mut Vec<String>) {
        if let Some((_, _, count)) = &mut self.sample_before {
            *count = preferences::Profile::retain_import_suffix(next, &current[*count..]);
        }
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub fn dismiss(&mut self) {
        self.review = None;
        self.choices = None;
        self.shelf = None;
        self.cleanup = None;
        self.reading = false;
        self.task = None;
        self.notice = None;
        self.startup_note = None;
    }
}

fn mode(value: Mode) -> String {
    match value {
        Mode::System => "跟随系统".into(),
        Mode::Dark => "深色".into(),
        Mode::Light => "浅色".into(),
        Mode::Scheduled => "定时深色".into(),
    }
}

fn accent(value: Accent) -> String {
    match value {
        Accent::System => "跟随 Windows".into(),
        Accent::Preset(index) => PRESETS[index].0.into(),
        Accent::Custom(rgb) => format!("#{rgb:06X}"),
    }
}

fn period(input: &str) -> Option<u32> {
    let input = input.trim();
    if input.len() > 4 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    input
        .parse()
        .ok()
        .filter(|s| preferences::REPORT_SECONDS.contains(s))
}

impl Desktop {
    fn sync_period(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.period_error = None;
        self.seconds.update(cx, |input, cx| {
            input.set_value(self.interval.to_string(), w, cx)
        });
    }

    pub(super) fn change_interval(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings
            || self.transfer.busy()
            || self.storage_unavailable()
            || self.host.borrow().snapshot().active
        {
            return;
        }
        let requested = if id == ApplyPeriod {
            period(&self.seconds.read(cx).value())
        } else {
            PERIODS
                .iter()
                .find(|(action, _, _)| *action == id)
                .map(|v| v.1)
        };
        self.period_error = requested
            .is_none()
            .then_some("请输入 5 到 3600 之间的整数。");
        let Some(seconds) = requested else {
            cx.notify();
            return;
        };
        let prefs = self.prefs;
        self.with_settings_edit(
            seconds != self.profile.interval,
            id,
            None,
            w,
            cx,
            move |profile, live| {
                profile
                    .save_if(prefs, seconds, live)
                    .then_some(())
                    .ok_or("无法确认上报间隔已保存。请重新打开窗口核对。")
            },
            move |s, result, w, cx| {
                if let Err(reason) = result {
                    s.period_error = Some(reason);
                } else {
                    s.interval = seconds;
                    s.sync_period(w, cx);
                    s.save_failed = false;
                }
            },
        );
    }

    pub(super) fn report_preferences(&self, panel: Div, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let sharing = self.host.borrow().snapshot().active;
        let demo = flag("--demo");
        let panel = panel.child(
            row()
                .w_full()
                .justify_between()
                .child(bold("上报间隔", 15., p.text))
                .when(!self.storage_unavailable(), |e| {
                    e.child(bold(format!("当前 {} 秒", self.interval), 14., p.accent))
                }),
        );
        if self.storage_unavailable() {
            return panel.child(text("无法读取间隔，暂不能更改。", 13., p.warning));
        }
        if sharing {
            return panel.child(text(
                format!(
                    "每 {} 秒上报一次。暂停上报后可更改间隔或导入设置。",
                    self.interval
                ),
                13.,
                p.quiet,
            ));
        }
        // Keep the same line before the controls while the vault read finishes.
        let (hint, color) = if demo {
            ("演示期间不会上报。", p.quiet)
        } else if self.automatic.configured() {
            ("若已开启启动上报，改间隔会先关闭。", p.warning)
        } else {
            ("可设 5–3600 秒，下次上报时生效。", p.quiet)
        };
        let panel = panel.child(text(hint, 13., color));
        let mut times = row().flex_wrap().gap(dp(3.));
        for (action, seconds, label) in PERIODS {
            times = times.child(
                self.button(action, label, self.interval == seconds, cx)
                    .h(dp(32.))
                    .px(dp(if narrow { 8. } else { 11. }))
                    .child(label)
                    .a11y_disabled(false),
            );
        }
        let custom = row()
            .gap(dp(8.))
            .flex_wrap()
            .child(
                div()
                    .w(dp(102.))
                    .child(Input::new(&self.seconds).aria_label("自定义上报间隔，5 至 3600 秒")),
            )
            .child(text("秒", 14., p.quiet))
            .child(
                self.button(ApplyPeriod, "应用上报间隔", false, cx)
                    .h(dp(32.))
                    .border_color(rgb(p.muted))
                    .child("应用间隔")
                    .a11y_disabled(false),
            );
        panel
            .child(times)
            .child(custom)
            .when_some(self.period_error, |e, error| {
                e.child(text(error, 13., p.danger))
            })
            .when(self.interval >= 300, |e| {
                e.child(text(
                    "间隔达到 5 分钟，服务可能在下次上报前显示离线。",
                    13.,
                    p.warning,
                ))
            })
    }

    pub(super) fn import_options(&self, panel: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        if self.storage_unavailable() {
            return panel
                .child(bold("备份与迁移", 15., p.text))
                .child(text(
                    "排除名单不可读。恢复本机配置后才能迁移。",
                    14.,
                    p.warning,
                ))
                .when(
                    cfg!(windows)
                        && self.persist
                        && !self.rehearse
                        && !self.profile.saving()
                        && !self.host.borrow().snapshot().active,
                    |e| {
                        e.child(
                            row().child(
                                self.button(LocalBackups, "查看本机备份", false, cx)
                                    .child("查看本机备份")
                                    .a11y_disabled(false),
                            ),
                        )
                    },
                );
        }
        let demo = flag("--demo");
        let undo = self.profile.can_undo() || self.transfer.sample_before.is_some();
        let label = match (demo, undo) {
            (true, false) => "预览示例配置",
            (true, true) => "还原示例设置",
            (_, true) => "还原导入前设置",
            _ => "预览旧版配置",
        };
        let mut heading = row()
            .justify_between()
            .w_full()
            .child(bold("备份与迁移", 15., p.text));
        if !self.host.borrow().snapshot().active
            && !self.rehearse
            && (demo || (cfg!(windows) && self.persist))
        {
            heading = heading.child(
                self.button(PreviewSettings, label, false, cx)
                    .h(dp(32.))
                    .child(text(label, 13., p.accent))
                    .a11y_disabled(false),
            );
        }
        let panel = panel.child(heading);

        let prompt = if self.host.borrow().snapshot().active {
            "暂停上报后可备份、导入、还原或清理设置。"
        } else if self.rehearse || (!demo && (!cfg!(windows) || !self.persist)) {
            "请在 Windows 上导入旧版设置。"
        } else if demo {
            "可预览示例，原设置不受影响。"
        } else if undo {
            "可还原外观、窗口与通知偏好、上报与截图间隔，移除导入的排除项。"
        } else {
            "导入外观、窗口与通知偏好、上报与截图间隔和排除名单，保留原文件。"
        };
        panel
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(text("已排除应用", 14., p.quiet))
                    .child(bold(
                        format!("{} 条", self.profile.rules.len()),
                        14.,
                        p.text,
                    )),
            )
            .child(text(prompt, 13., p.quiet))
            .when(
                !demo
                    && cfg!(windows)
                    && self.persist
                    && !self.rehearse
                    && !self.host.borrow().snapshot().active,
                |e| {
                    e.child(
                        row()
                            .w_full()
                            .justify_between()
                            .flex_wrap()
                            .gap(dp(6.))
                            .child(text("保留当前设置和排除名单", 14., p.quiet))
                            .child(
                                self.button(LocalBackups, "本机备份", false, cx)
                                    .child("本机备份")
                                    .a11y_disabled(false),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .flex_wrap()
                            .gap(dp(6.))
                            .child(text("卸载前可选择清理范围", 14., p.quiet))
                            .child(
                                self.button(OpenCleanup, "清理本机偏好", false, cx)
                                    .child("清理本机偏好")
                                    .a11y_disabled(false),
                            ),
                    )
                },
            )
    }

    fn make_review(
        &self,
        file: Option<migration::Preview>,
        backup: bool,
        epoch: u64,
    ) -> Result<Review, &'static str> {
        if epoch != guard::generation() || self.host.borrow().snapshot().active {
            return Err(EXPIRED);
        }
        let (source, label, next, seconds, rules) = if flag("--demo") {
            if let Some((prior, period, count)) = self.transfer.sample_before {
                (
                    Source::RevertSample,
                    "演示 · 导入前",
                    prior,
                    period,
                    self.profile.rules[..count].to_vec(),
                )
            } else if backup {
                (
                    Source::Sample,
                    "演示 · Electron v2 备份",
                    Preferences {
                        mode: Mode::System,
                        still: true,
                        ..self.prefs
                    },
                    30,
                    migration::merge(&self.profile.rules, &["Editor.exe".into()])?,
                )
            } else {
                (
                    Source::Sample,
                    "演示 · v1 主文件",
                    Preferences {
                        close: preferences::CloseAction::Ask,
                        screenshot: preferences::ScreenshotTiming {
                            timed: true,
                            seconds: 300,
                        },
                        mode: Mode::Dark,
                        accent: Accent::Custom(0x755bc4),
                        still: true,
                        ..self.prefs
                    },
                    45,
                    migration::merge(
                        &self.profile.rules,
                        &["Notes.exe".into(), "Reader.exe".into()],
                    )?,
                )
            }
        } else {
            if !self.profile.available() || self.save_failed || self.profile.prefs != self.prefs {
                return Err("本机设置尚未保存或已更改，请重新打开窗口核对。");
            }
            if let Some((prefs, period, count)) = self.profile.rollback_settings() {
                (
                    Source::Revert,
                    "本机 · 导入前",
                    prefs,
                    period,
                    self.profile.rules[..count].to_vec(),
                )
            } else {
                let file = file.ok_or(EXPIRED)?;
                let rules = file.merged_rules(&self.profile.rules)?;
                let next = file.portable.apply(self.prefs);
                let seconds = file.interval.unwrap_or(self.interval);
                if rules == self.profile.rules && next == self.prefs && seconds == self.interval {
                    if file.ignored == [migration::MISSING_FONT] {
                        return Err("旧版字体在本机不可用，其他设置与本机相同。");
                    }
                    if !file.ignored.is_empty() {
                        return Err("部分旧设置格式不受支持。其余设置与本机相同，未导入。");
                    }
                    return Err("旧版可导入的设置与本机相同，无需更改。");
                }
                let label = file.source;
                (Source::File(file), label, next, seconds, rules)
            }
        };
        Ok(Review {
            source,
            backup,
            label,
            next,
            selection: Default::default(),
            changed: None,
            rules_confirmed: false,
            seconds,
            rules,
            epoch,
            since: Instant::now(),
        })
    }

    pub(super) fn restore_import_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Settings && self.transfer.busy() {
            self.keys[Back as usize].focus(w, cx);
        }
    }

    pub(super) fn transfer_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings
            || !w.is_window_active()
            || !w.is_visible()
            || self.rehearse
            || self.host.borrow().snapshot().active
        {
            return;
        }
        match id {
            LocalBackups if self.transfer.cleanup.is_some() => {
                self.transfer.dismiss();
                self.backup_action(id, w, cx);
            }
            LocalBackups | StoreOne | StoreTwo | RecallOne | RecallTwo | EraseOne | EraseTwo
            | BackupBack | ConfirmBackup => self.backup_action(id, w, cx),
            OpenCleanup | CleanOrdinary | CleanHistory | CleanUpdates | CleanNotices
            | PreviewCleanup | EditCleanup | ConfirmCleanup => self.cleanup_action(id, w, cx),
            PreviewSettings if !self.transfer.busy() => {
                self.settings_section = settings::Section::Backups;
                self.start_transfer(w, cx)
            }
            ChooseSource
                if self.transfer.choosing()
                    || self.transfer.review.as_ref().is_some_and(|r| {
                        !r.reverting() && !matches!(r.source, Source::Local(_))
                    }) =>
            {
                self.start_transfer(w, cx)
            }
            CancelImport => {
                self.transfer.dismiss();
                self.keys[Back as usize].focus(w, cx);
            }
            CommitImport
                if self.transfer.review.as_ref().is_some_and(|review| {
                    review.ready()
                        && review.actionable(self.prefs, self.interval, &self.profile.rules)
                }) =>
            {
                let Some(review) = self.transfer.review.take() else {
                    return;
                };
                self.transfer.dismiss();
                self.keys[Back as usize].focus(w, cx);
                let local = matches!(review.source, Source::Local(_));
                let repair = review.repairing();
                let missing = review.missing_original();
                let real = local || matches!(review.source, Source::File(_) | Source::Revert);
                if real && !review.live() {
                    self.transfer.notice = Some(EXPIRED);
                    cx.notify();
                    return;
                }
                let (next, seconds) = review.selected(self.prefs, self.interval);
                #[cfg(windows)]
                if real && self.persist && next.notifications != self.prefs.notifications {
                    self.profile.set_notices_muted(true);
                    resident::notifications::configure(false, false);
                }
                let source = (review.epoch, review.since + TIMEOUT);
                let undo = review.reverting();
                if !real {
                    if flag("--demo") && !self.persist && review.live() {
                        self.transfer.sample_before = (!undo).then_some((
                            self.prefs,
                            self.interval,
                            self.profile.rules.len(),
                        ));
                        self.profile.rules = review.rules;
                        self.profile.prefs = next;
                        self.profile.interval = seconds;
                        self.sync_saved_settings(w, cx);
                        self.transfer.notice = Some(if undo {
                            "已还原示例设置，仅影响当前演示窗口。"
                        } else {
                            "已应用示例，仅影响当前演示窗口。"
                        });
                    } else {
                        self.transfer.notice = Some(EXPIRED);
                    }
                    cx.notify();
                    return;
                }
                #[cfg(windows)]
                let change_notices = next.notifications != self.prefs.notifications;
                self.with_settings_edit(
                    true,
                    Back,
                    Some(source),
                    w,
                    cx,
                    move |profile, live| {
                        let valid = || review.live() && live();
                        match &review.source {
                            Source::File(file) => {
                                profile.import_selected(file, &review.selection, valid)
                            }
                            Source::Local(slot) => profile.restore_backup(
                                slot,
                                review.selection.approve_notifications,
                                valid,
                            ),
                            Source::Revert => {
                                profile.undo(review.selection.approve_notifications, valid)
                            }
                            _ => Err(EXPIRED),
                        }
                    },
                    move |s, result, w, cx| {
                        if let Err(reason) = result {
                            s.transfer.notice = Some(reason);
                            return;
                        }
                        #[cfg(windows)]
                        if change_notices || repair {
                            s.profile.set_notices_muted(false);
                            notice_view::sync(&s.profile);
                        }
                        s.sync_saved_settings(w, cx);
                        s.transfer.notice = Some(if missing {
                            "已从备份恢复设置。自动检查、系统通知和启动上报已关闭。"
                        } else if repair {
                            "已保留原文件并恢复设置。自动检查、系统通知和启动上报已关闭。"
                        } else if local {
                            "设置已恢复。原有排除项已保留，上报需单独授权。"
                        } else if undo {
                            "已还原导入前设置。保留配对，未恢复上报授权。"
                        } else {
                            "设置已导入。旧文件未改动，上报仍需单独授权。"
                        });
                    },
                );
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn sync_saved_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sync_local_settings(self.profile.prefs, w, cx);
    }

    pub(crate) fn sync_local_settings(
        &mut self,
        prefs: Preferences,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs = prefs;
        self.pending_page = None;
        self.interval = self.profile.interval;
        self.sync_period(w, cx);
        self.image_time.sync(self.prefs.screenshot.seconds, w, cx);
        self.sync_night(w, cx);
        self.save_failed = false;
        self.invalid = false;
        self.field.update(cx, |field, cx| {
            field.set_value(self.prefs.color_input(), w, cx)
        });
        self.refresh_theme(w, cx, false);
    }

    pub(super) fn import_review(&self, panel: Div, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let cancel = self
            .button(CancelImport, "取消预览", false, cx)
            .child("取消")
            .a11y_disabled(false);
        if let Some(draft) = &self.transfer.cleanup {
            return self.cleanup_panel(panel, draft, cx);
        }
        if let Some(shelf) = &self.transfer.shelf {
            return self.backups_panel(panel, shelf, cx);
        }
        if self.transfer.choosing() {
            return self.choose_panel(panel, cx);
        }
        let Some(review) = &self.transfer.review else {
            return panel
                .child(text("正在读取设置…", 14., p.quiet))
                .child(cancel);
        };
        let undo = review.reverting();
        let local = matches!(review.source, Source::Local(_));
        let (next, seconds) = review.selected(self.prefs, self.interval);
        let approval = review.selection.includes(migration::Group::Notifications)
            && review
                .next
                .notifications
                .reviewed(self.prefs.notifications, false)
                != review.next.notifications;
        let actionable = review.actionable(self.prefs, self.interval, &self.profile.rules);
        let panel = panel
            .child(
                row()
                    .gap(dp(9.))
                    .child(Icon::Shield.draw(p.accent, 20.))
                    .child(bold(
                        if review.repairing() {"从备份修复设置"} else if local {
                            "从本机备份恢复"
                        } else if undo {
                            "还原导入前设置"
                        } else {
                            "核对旧版设置"
                        },
                        18.,
                        p.text,
                    )),
            )
            .child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(text(review.label, 14., p.accent))
                    .when(!undo && !local, |e| {
                        e.child(
                            self.button(ChooseSource, "重新选择", false, cx)
                                .child("重新选择")
                                .a11y_disabled(false),
                        )
                    }),
            )
            .when(review.backup, |e| {
                e.child(text(
                    "这是备份，请核对最近添加的排除项是否齐全。",
                    14.,
                    p.warning,
                ))
            })
            .child(text(
                if review.missing_original() {"原设置已丢失。将按这份备份重新创建设置和排除名单，导入前记录无法恢复。自动检查、系统通知和启动上报将关闭。"}else if review.repairing() {"保留原文件，使用备份中的排除名单。导入前记录不会恢复。自动检查、系统通知和启动上报将关闭。"}else if local {
                    "只恢复下列更改。保留现有排除项、账号和设备配对，备份不变。"
                } else if undo {
                    "还原会覆盖下列偏好，包括导入后手动更改的设置。手动添加或移除的排除项会保留。"
                } else if matches!(review.source, Source::File(_)) {
                    "只导入所选设置和新增排除项。服务器、登录、设备配对和开机自启动不变。"
                } else {
                    "只导入下列更改。当前服务器、登录、设备配对和开机自启动不变。"
                },
                14.,
                p.quiet,
            ));
        let panel = panel.when(
            local && next.font.installed(&self.fonts.families).is_none(),
            |e| {
                e.child(text(
                    "备份中的字体在本机不可用，将使用默认字体显示。",
                    13.,
                    p.warning,
                ))
            },
        );
        let panel = self.import_groups(panel, review, w, cx);
        let mut panel = panel.when(self.automatic.configured(), |e| {
            e.child(text(
                "确认后会先尝试关闭「启动后上报」。如果取消或未完成，请核对启动授权。",
                13.,
                p.warning,
            ))
        });
        let line = |key, value: String| {
            row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(dp(8.))
                .child(text(key, 14., p.quiet))
                .child(bold(value, 14., p.text))
        };
        let toggle = |on| if on { "开启" } else { "关闭" };
        let slot = |v: Option<u32>| v.map_or_else(|| "无".into(), |rgb| format!("#{rgb:06X}"));
        panel = panel
            .when_some(
                match &review.source {
                    Source::File(f) if !f.ignored.is_empty() => Some(f.ignored.join("、")),
                    _ => None,
                },
                |e, labels| e.child(text(format!("已跳过{labels}。"), 13., p.warning)),
            )
            .when(matches!(&review.source, Source::File(_)), |e| {
                e.child(text(
                    "不会更改旧文件。若旧版仍在上报，请到旧版单独暂停。",
                    13.,
                    p.quiet,
                ))
            })
            .when(
                undo && self.prefs == next
                    && self.interval == seconds
                    && self.profile.rules == review.rules,
                |e| {
                    e.child(text(
                        "按当前选择，设置不会改变。确认还原后将清除这次导入记录。",
                        14.,
                        p.text,
                    ))
                },
            )
            .when(self.prefs.mode != next.mode, |e| {
                e.child(line(
                    "主题模式",
                    format!("{}  →  {}", mode(self.prefs.mode), mode(next.mode)),
                ))
            })
            .when(
                self.prefs.night != next.night
                    || (self.prefs.mode != next.mode && next.mode == Mode::Scheduled),
                |e| {
                    e.child(line(
                        "深色时间段",
                        format!("{}  →  {}", self.prefs.night.label(), next.night.label()),
                    ))
                },
            )
            .when(
                next.mode == Mode::Scheduled && next.night.start == next.night.end,
                |e| e.child(text("深色时段起止相同，将全天使用浅色。", 13., p.warning)),
            )
            .when(self.prefs.font != next.font, |e| {
                e.child(line(
                    "界面字体",
                    format!("{}  →  {}", self.prefs.font.label(), next.font.label()),
                ))
            })
            .when(self.prefs.scale != next.scale, |e| {
                e.child(line(
                    "界面缩放",
                    format!(
                        "{}%  →  {}%",
                        self.prefs.scale.percent(),
                        next.scale.percent()
                    ),
                ))
            })
            .when(self.prefs.reopen != next.reopen, |e| {
                e.child(line(
                    "启动时恢复上次页面",
                    format!("{}  →  {}", self.prefs.reopen.label(), next.reopen.label()),
                ))
                .child(text("仅恢复概览或网络与系统信息。", 13., p.quiet))
            })
            .when(
                self.prefs.notifications.enabled != next.notifications.enabled,
                |e| {
                    e.child(line(
                        "系统推送通知",
                        format!(
                            "{}  →  {}",
                            toggle(self.prefs.notifications.enabled),
                            toggle(next.notifications.enabled)
                        ),
                    ))
                },
            )
            .when(
                self.prefs.notifications.quiet != next.notifications.quiet,
                |e| {
                    e.child(line(
                        "勿扰模式",
                        format!(
                            "{}  →  {}",
                            toggle(self.prefs.notifications.quiet),
                            toggle(next.notifications.quiet)
                        ),
                    ))
                },
            )
            .when(self.prefs.layout != next.layout, |e| {
                e.child(line(
                    "概览布局",
                    format!("{}  →  {}", self.prefs.layout.label(), next.layout.label()),
                ))
            })
            .when(self.prefs.close != next.close, |e| {
                e.child(line(
                    "关闭窗口时",
                    format!("{}  →  {}", self.prefs.close.label(), next.close.label()),
                ))
            })
            .when(self.prefs.accent != next.accent, |e| {
                e.child(line(
                    "主题色",
                    format!("{}  →  {}", accent(self.prefs.accent), accent(next.accent)),
                ))
            })
            .when(self.prefs.swatch != next.swatch, |e| {
                e.child(line(
                    "备用自定义色",
                    format!("{}  →  {}", slot(self.prefs.swatch), slot(next.swatch)),
                ))
            })
            .when(self.prefs.still != next.still, |e| {
                e.child(line(
                    "减少动态效果",
                    format!("{}  →  {}", toggle(self.prefs.still), toggle(next.still)),
                ))
            })
            .when(self.prefs.contrast != next.contrast, |e| {
                e.child(line(
                    "高对比度",
                    format!(
                        "{}  →  {}",
                        toggle(self.prefs.contrast),
                        toggle(next.contrast)
                    ),
                ))
            })
            .when(self.interval != seconds, |e| {
                e.child(line(
                    "上报间隔",
                    format!("{} 秒  →  {} 秒", self.interval, seconds),
                ))
            })
            .when(self.prefs.screenshot != next.screenshot, |e| {
                e.child(line(
                    "截图间隔",
                    format!(
                        "{}  →  {}",
                        settings::screenshot::frequency(self.prefs.screenshot.interval()),
                        settings::screenshot::frequency(next.screenshot.interval())
                    ),
                ))
                .when(
                    !next.screenshot.timed
                        && self.prefs.screenshot.seconds != next.screenshot.seconds,
                    |e| {
                        e.child(line(
                            "备用定时间隔",
                            format!(
                                "{}  →  {}",
                                settings::screenshot::duration(self.prefs.screenshot.seconds),
                                settings::screenshot::duration(next.screenshot.seconds)
                            ),
                        ))
                    },
                )
                .child(text("更改间隔不会开启截图。", 13., p.quiet))
            })
            .when(self.interval != seconds && seconds >= 300, |e| {
                e.child(text(
                    "间隔达到 5 分钟，服务可能在下次上报前显示离线。",
                    13.,
                    p.warning,
                ))
            })
            .when(self.profile.rules != review.rules, |e| {
                e.child(line(
                    "排除名单",
                    format!(
                        "{} 项  →  {} 项",
                        self.profile.rules.len(),
                        review.rules.len()
                    ),
                ))
            });
        let changes = if review.repairing() {
            review.rules.as_slice()
        } else if undo {
            &self.profile.rules[review.rules.len()..]
        } else {
            &review.rules[self.profile.rules.len()..]
        };
        if !changes.is_empty() {
            let mut list = col()
                .gap(dp(6.))
                .rounded(dp(8.))
                .bg(rgb(p.banner))
                .p(dp(12.))
                .child(bold(
                    if review.repairing() {
                        "修复后的排除名单"
                    } else if undo {
                        "将移除的规则"
                    } else {
                        "将新增的规则"
                    },
                    14.,
                    p.text,
                ));
            if !undo {
                list = list.child(text("只保存文件名，沿用旧版的同名排除规则。", 14., p.quiet));
            }
            for name in changes {
                let mut visible = String::new();
                for (index, c) in name.chars().enumerate() {
                    if index > 0 && index % 12 == 0 {
                        visible.push('\u{200b}');
                    }
                    visible.push(c);
                }
                list = list.child(text(visible, 14., p.text).w_full());
            }
            panel = panel.child(list);
        }
        if review.repairing() {
            let label = "我已核对修复后的排除名单";
            let warning = if review.rules.is_empty() {
                "这份备份没有排除任何应用。修复后请先补充排除名单，再开始上报。"
            } else {
                "备份可能缺少最近添加的应用。修复后请先补全排除名单，再上报。"
            };
            panel = panel.child(text(warning, 14., p.warning)).child(
                row()
                    .w_full()
                    .gap(dp(9.))
                    .child(text(label, 14., p.text).flex_1())
                    .child(
                        toggle_switch("confirm-repair-list", w)
                            .accessibility_label(label)
                            .checked(review.rules_confirmed)
                            .color(rgb(p.accent))
                            .on_change(cx.listener(|s, confirmed: &bool, w, cx| {
                                if s.page == Page::Settings
                                    && !s.ask_close
                                    && w.is_visible()
                                    && w.is_window_active()
                                    && let Some(r) = s.transfer.review.as_mut()
                                    && r.repairing()
                                    && r.live()
                                {
                                    r.rules_confirmed = *confirmed;
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        if approval {
            let label = if review.next.notifications.allowed() {
                if self.prefs.notifications.quiet {
                    "同时关闭勿扰，开启系统通知"
                } else {
                    "同时开启系统推送通知"
                }
            } else {
                "同时启用系统推送通知，先保持静音"
            };
            panel = panel
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(dp(9.))
                        .child(text(label, 14., p.text).flex_1())
                        .child(
                            toggle_switch("review-notifications", w)
                                .accessibility_label(label)
                                .checked(review.selection.approve_notifications)
                                .color(rgb(p.accent))
                                .on_change(cx.listener(|s, checked: &bool, w, cx| {
                                    if s.page == Page::Settings
                                        && !s.ask_close
                                        && w.is_visible()
                                        && w.is_window_active()
                                        && let Some(review) = s.transfer.review.as_mut()
                                        && review.live()
                                        && review
                                            .selection
                                            .includes(migration::Group::Notifications)
                                    {
                                        review.selection.approve_notifications = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(text(
                    "Windows 可显示系统负载和上报状态提醒。开启勿扰时，仅在应用内提醒。",
                    13.,
                    p.quiet,
                ));
        }
        if !actionable && matches!(review.source, Source::File(_)) {
            panel = panel.child(text("当前选择不会更改本机设置。", 14., p.quiet));
        } else if approval && !actionable {
            panel = panel.child(text("其余设置与本机相同。", 13., p.quiet));
        }
        let action = if review.missing_original() {
            "从备份重建设置"
        } else if review.repairing() {
            "保留原文件并修复"
        } else if local {
            "确认恢复"
        } else if undo {
            "确认还原"
        } else {
            "确认导入"
        };
        panel
            .child(text(
                if flag("--demo") {
                    "此示例仅改变当前演示窗口。"
                } else {
                    "自动检查更新沿用本机选择。离开窗口或超过 2 分钟后，请重新核对。"
                },
                13.,
                p.quiet,
            ))
            .child(row().gap(dp(8.)).child(cancel).when_else(
                review.ready() && actionable,
                |e| {
                    e.child(
                        // Include the focus ring when the Kit scrolls to this action.
                        row()
                            .py(dp(3.))
                            .child(self.button(CommitImport, action, false, cx).child(action))
                            .a11y_disabled(false),
                    )
                },
                |e| e.child(text(action, 14., p.quiet).px(dp(11.)).a11y_disabled(true)),
            ))
    }
}
