//! A local review has its own lifetime and never grants permission to report.
use super::*;
use crate::desktop_guard as guard;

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
    Revert,
    Sample,
    RevertSample,
}

struct Review {
    source: Source,
    label: &'static str,
    next: Preferences,
    seconds: u32,
    rules: Vec<String>,
    since: Instant,
    epoch: u64,
}

impl Review {
    fn live(&self) -> bool {
        self.epoch == guard::generation() && self.since.elapsed() < TIMEOUT
    }
    fn ready(&self) -> bool {
        self.live() && self.since.elapsed() >= Duration::from_millis(600)
    }
    fn reverting(&self) -> bool {
        matches!(self.source, Source::Revert | Source::RevertSample)
    }
}

#[derive(Default)]
pub(super) struct Transfer {
    review: Option<Review>,
    task: Option<Task<()>>,
    notice: Option<&'static str>,
    sample_before: Option<(Preferences, u32, usize)>,
}

impl Transfer {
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
        self.task = None;
        self.notice = None;
    }
}

fn mode(value: Mode) -> &'static str {
    match value {
        Mode::System => "跟随系统",
        Mode::Dark => "深色",
        Mode::Light => "浅色",
    }
}

impl Desktop {
    pub(super) fn change_interval(&mut self, id: Intent, cx: &mut Context<Self>) {
        if self.page != Page::Settings || self.host.borrow().snapshot().active {
            return;
        }
        if let Some((_, seconds, _)) = PERIODS.iter().find(|(action, _, _)| *action == id) {
            if self.persist && !self.profile.save(self.prefs, *seconds) {
                self.save_failed = true;
            } else {
                self.interval = *seconds;
                self.save_failed = false;
            }
            cx.notify();
        }
    }

    pub(super) fn report_preferences(&self, panel: Div, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let sharing = self.host.borrow().snapshot().active;
        let demo = flag("--demo");
        let panel = panel.child(bold("分享间隔", 15., p.text));
        if sharing {
            return panel.child(text(
                format!(
                    "每 {} 秒报告一次。暂停分享后可更改间隔或迁移设置。",
                    self.interval
                ),
                13.,
                p.quiet,
            ));
        }
        let mut times = row().flex_wrap().gap(px(3.));
        for (action, seconds, label) in PERIODS {
            times = times.child(
                self.button(action, label, self.interval == seconds, cx)
                    .h(px(32.))
                    .px(px(if narrow { 8. } else { 11. }))
                    .child(label)
                    .a11y_disabled(false),
            );
        }
        panel.child(times).child(text(
            if demo {
                "仅改变模拟间隔，不发出网络请求。"
            } else {
                "下次主动授权后生效。本机采样仍为每 5 秒一次。"
            },
            13.,
            p.quiet,
        ))
    }

    pub(super) fn import_options(&self, panel: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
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
            .child(bold("旧版设置", 15., p.text));
        if !self.host.borrow().snapshot().active
            && !self.rehearse
            && (demo || (cfg!(windows) && self.persist))
        {
            heading = heading.child(
                self.button(PreviewSettings, label, false, cx)
                    .h(px(32.))
                    .child(text(label, 13., p.accent))
                    .a11y_disabled(false),
            );
        }
        let panel = panel.child(heading);

        let prompt = if self.host.borrow().snapshot().active {
            "暂停分享后可预览或还原设置。"
        } else if self.rehearse || (!demo && (!cfg!(windows) || !self.persist)) {
            "普通 Windows 模式下可从 Electron 迁移。"
        } else if demo {
            "试用合成配置，不访问旧文件。"
        } else if undo {
            "可还原外观与间隔，移除导入的排除项。"
        } else {
            "只读预览外观、间隔与排除名单。原文件保持不变。"
        };
        panel
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(text("本机排除规则", 14., p.quiet))
                    .child(bold(
                        format!("{} 条", self.profile.rules.len()),
                        14.,
                        p.text,
                    )),
            )
            .child(text(self.transfer.notice.unwrap_or(prompt), 13., p.quiet))
    }

    fn make_review(
        &self,
        file: Option<migration::Preview>,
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
            } else {
                (
                    Source::Sample,
                    "演示 · 合成旧版配置",
                    Preferences {
                        mode: Mode::Dark,
                        ..self.prefs
                    },
                    30,
                    migration::merge(
                        &self.profile.rules,
                        &["Notes.exe".into(), "Reader.exe".into()],
                    )?,
                )
            }
        } else {
            if !self.profile.current() || self.save_failed || self.profile.prefs != self.prefs {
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
                let next = Preferences {
                    mode: file.theme.unwrap_or(self.prefs.mode),
                    ..self.prefs
                };
                let seconds = file.interval.unwrap_or(self.interval);
                if rules == self.profile.rules && next == self.prefs && seconds == self.interval {
                    return Err("旧版可导入的设置与本机相同，无需更改。");
                }
                let label = file.source;
                (Source::File(file), label, next, seconds, rules)
            }
        };
        Ok(Review {
            source,
            label,
            next,
            seconds,
            rules,
            epoch,
            since: Instant::now(),
        })
    }

    pub(super) fn restore_import_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Settings
            && [CancelImport, CommitImport]
                .iter()
                .any(|&id| self.keys[id as usize].is_focused(w))
        {
            self.keys[PreviewSettings as usize].focus(w, cx);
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
            PreviewSettings if !self.transfer.busy() => {
                self.transfer.dismiss();
                let epoch = guard::generation();
                let read = !flag("--demo") && !self.profile.can_undo();
                self.transfer.task = Some(cx.spawn_in(w, async move |weak, cx| {
                    let file = if read {
                        cx.background_executor()
                            .spawn(async { migration::preview().map(Some) })
                            .await
                    } else {
                        Ok(None)
                    };
                    if !weak
                        .update_in(cx, |s, w, cx| {
                            match file.and_then(|file| s.make_review(file, epoch)) {
                                Ok(review) => s.transfer.review = Some(review),
                                Err(message) => {
                                    s.transfer.dismiss();
                                    s.transfer.notice = Some(message);
                                    s.restore_import_focus(w, cx);
                                }
                            }
                            cx.notify();
                            s.transfer.review.is_some()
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
                                let Some(review) = s.transfer.review.as_ref() else {
                                    return false;
                                };
                                if !review.live() {
                                    s.transfer.dismiss();
                                    s.transfer.notice = Some(EXPIRED);
                                    s.restore_import_focus(w, cx);
                                    cx.notify();
                                    return false;
                                }
                                if !ready && review.ready() {
                                    ready = true;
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
                self.keys[CancelImport as usize].focus(w, cx);
            }
            CancelImport => {
                self.transfer.dismiss();
                self.keys[PreviewSettings as usize].focus(w, cx);
            }
            CommitImport if self.transfer.review.as_ref().is_some_and(Review::ready) => {
                let Some(review) = self.transfer.review.take() else {
                    return;
                };
                self.transfer.dismiss();
                let window = guard::Foreground::read(w);
                let valid = || review.live() && window.valid();
                let result = match &review.source {
                    Source::File(file) => self.profile.import(file, valid),
                    Source::Revert => self.profile.undo(valid),
                    Source::Sample | Source::RevertSample if flag("--demo") && !self.persist => {
                        self.transfer.sample_before = (!review.reverting()).then_some((
                            self.prefs,
                            self.interval,
                            self.profile.rules.len(),
                        ));
                        self.profile.rules = review.rules.clone();
                        self.profile.prefs = review.next;
                        self.profile.interval = review.seconds;
                        Ok(())
                    }
                    _ => Err(EXPIRED),
                };
                self.transfer.notice = Some(match result {
                    Ok(()) => {
                        self.prefs = self.profile.prefs;
                        self.interval = self.profile.interval;
                        self.save_failed = false;
                        self.invalid = false;
                        self.field.update(cx, |field, cx| {
                            field.set_value(
                                match self.prefs.accent {
                                    Accent::Custom(rgb) => format!("#{rgb:06X}"),
                                    _ => String::new(),
                                },
                                w,
                                cx,
                            )
                        });
                        self.refresh_theme(w, cx, false);
                        if review.reverting() {
                            "已还原导入前设置。配对与授权未改变。"
                        } else {
                            "设置已导入。旧文件未改动，分享仍需单独授权。"
                        }
                    }
                    Err(message) => message,
                });
                self.keys[PreviewSettings as usize].focus(w, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn import_review(&self, panel: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let cancel = self
            .button(CancelImport, "取消预览", false, cx)
            .child("取消")
            .a11y_disabled(false);
        let Some(review) = &self.transfer.review else {
            return panel
                .child(text("正在只读检查旧版公开设置…", 14., p.quiet))
                .child(cancel);
        };
        let undo = review.reverting();
        let mut panel = panel
            .child(
                row()
                    .gap(px(9.))
                    .child(Icon::Shield.draw(p.accent, 20.))
                    .child(bold(
                        if undo {
                            "还原导入前设置"
                        } else {
                            "核对旧版设置"
                        },
                        18.,
                        p.text,
                    )),
            )
            .child(text(review.label, 14., p.accent))
            .child(text(
                if undo {
                    "将恢复导入前的外观与间隔，移除导入的排除项。手动新增与删除的规则会保留。"
                } else {
                    "只导入明暗模式、间隔和排除规则。不导入服务地址、凭据、授权或启动项。"
                },
                14.,
                p.quiet,
            ));
        let line = |key, value: String| {
            row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(px(8.))
                .child(text(key, 14., p.quiet))
                .child(bold(value, 14., p.text))
        };
        panel = panel
            .child(line(
                "外观模式",
                format!("{}  →  {}", mode(self.prefs.mode), mode(review.next.mode)),
            ))
            .child(line(
                "分享间隔",
                format!("{} 秒  →  {} 秒", self.interval, review.seconds),
            ))
            .child(line(
                "排除名单",
                format!(
                    "{} 项  →  {} 项",
                    self.profile.rules.len(),
                    review.rules.len()
                ),
            ));
        let changes = if undo {
            &self.profile.rules[review.rules.len()..]
        } else {
            &review.rules[self.profile.rules.len()..]
        };
        if !changes.is_empty() {
            let mut list = col()
                .gap(px(6.))
                .rounded(px(8.))
                .bg(rgb(p.banner))
                .p(px(12.))
                .child(bold(
                    if undo {
                        "将移除的规则"
                    } else {
                        "将新增的规则"
                    },
                    14.,
                    p.text,
                ));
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
        let action = if undo { "确认还原" } else { "确认导入" };
        panel
            .child(text(
                if flag("--demo") {
                    "此示例仅改变当前演示窗口。"
                } else {
                    "失焦或超过两分钟需重新预览。原文件将保持不变。"
                },
                13.,
                p.quiet,
            ))
            .child(row().gap(px(8.)).child(cancel).when_else(
                review.ready(),
                |e| {
                    e.child(
                        self.button(CommitImport, action, false, cx)
                            .child(action)
                            .a11y_disabled(false),
                    )
                },
                |e| e.child(text(action, 14., p.quiet).px(px(11.)).a11y_disabled(true)),
            ))
    }
}
