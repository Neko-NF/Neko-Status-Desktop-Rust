use super::*;
use crate::privacy::{
    AppMode,
    preview::{Condition, Item},
};
use gpui_kit::component::Disableable;

pub(super) struct Trial {
    pub scene: usize,
    scope: privacy::preview::Trial,
    pub condition: Condition,
    exclude: bool,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            scene: 0,
            scope: Default::default(),
            condition: Default::default(),
            exclude: true,
        }
    }
}

impl Desktop {
    pub(super) fn privacy_body(
        &self,
        body: Div,
        area: f32,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let wide = area >= 840.;
        let narrow = area < 580.;
        let panel = || {
            col()
                .w_full()
                .gap(dp(12.))
                .p(dp(if narrow { 16. } else { 20. }))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(dp(14.))
        };
        if self.automatic.compact_countdown(w) {
            return self.automatic_view(col().w_full(), panel().gap(dp(4.)).p(dp(10.)), cx);
        }
        if self.automatic.busy() {
            return self.automatic_view(body, panel(), cx);
        }
        if self.picture.open() {
            return self.picture_view(body, panel(), w, cx);
        }
        if self.connect.editing() {
            return body.max_w(dp(760.)).child(self.rule_panel(panel(), cx));
        }
        let left = if self.rehearse {
            self.pairing_panel(cx)
        } else {
            self.device_panel(panel(), w, cx)
        };
        if !self.rehearse
            && let Some(summary) = self.consent_summary(panel(), cx)
        {
            return Self::privacy_columns(body, left, summary, wide);
        }
        let report = self.host.borrow().snapshot();
        let mut info = panel().child(
            row()
                .gap(dp(9.))
                .child(Icon::Shield.draw(p.accent, 20.))
                .child(bold(
                    if report.active {
                        "本次上报"
                    } else {
                        "仅本机"
                    },
                    17.,
                    p.text,
                )),
        );
        for (k, v) in [
            ("设备配对", self.pairing_text()),
            (
                "上报范围",
                if report.active {
                    report.scope.label()
                } else {
                    "无"
                },
            ),
            (
                "前台应用",
                match (report.scope.app, self.fixed.is_some()) {
                    (AppMode::Off, _) => "不上报",
                    (AppMode::Name, false) => "仅程序名",
                    (AppMode::Name, true) => "模拟 · 仅程序名",
                    (AppMode::WithTitle, false) => "应用与窗口标题",
                    (AppMode::WithTitle, true) => "模拟 · 应用与窗口标题",
                },
            ),
            (
                "主屏截图",
                if report.scope.screen {
                    if self.fixed.is_some() {
                        "模拟允许"
                    } else {
                        "16 × 10 色块"
                    }
                } else {
                    "关闭"
                },
            ),
            ("上报状态", report.status),
        ] {
            info = info.child(
                row()
                    .w_full()
                    .justify_between()
                    .child(text(k, 14., p.quiet))
                    .child(text(v, 14., p.text)),
            );
        }
        info = info
            .when(report.active && report.scope.screen, |e| {
                e.child(text(
                    format!(
                        "截图间隔 · {}",
                        settings::screenshot::frequency(report.screen_interval)
                    ),
                    13.,
                    p.quiet,
                ))
            })
            .child(text(report.receipt, 13., p.quiet))
            .when(report.has_session, |e| {
                e.child(text(report.detail, 13., p.quiet))
            });
        if !report.delivery.is_empty() {
            info = info.child(text(report.delivery, 13., p.quiet));
        }
        if report.active && report.scope.any() {
            let mut controls = row().flex_wrap().gap(dp(8.));
            for (id, label, on, off) in [
                (
                    WithdrawApp,
                    if report.scope.app == AppMode::WithTitle {
                        "停发应用和标题"
                    } else {
                        "停发应用"
                    },
                    report.scope.app != AppMode::Off,
                    "应用关闭",
                ),
                (WithdrawScreen, "停发截图", report.scope.screen, "截图关闭"),
                (
                    WithdrawTitle,
                    "仅停发标题",
                    report.scope.app == AppMode::WithTitle,
                    "标题关闭",
                ),
            ] {
                if on {
                    controls = controls.child(
                        self.button(id, label, false, cx)
                            .w(dp(132.))
                            .justify_center()
                            .border_color(rgb(p.muted))
                            .child(label)
                            .a11y_disabled(false),
                    );
                } else {
                    // A rapid second click must not hit the other permission.
                    controls = controls.child(
                        row()
                            .w(dp(132.))
                            .h(dp(36.))
                            .justify_center()
                            .child(text(off, 14., p.quiet)),
                    );
                }
            }
            info = info.child(controls).child(text(
                "其他内容继续上报。停发不会删除已上传的内容，已发请求仍可能送达。",
                13.,
                p.quiet,
            ));
        }
        if !report.active || self.storage_unavailable() {
            info = self.rule_entry(info, cx);
        }
        if !self.connect.busy() && !self.rehearse && !self.host.borrow().preview() {
            info = self.picture_entry(info, report.active, cx);
        }
        let left = col()
            .gap(dp(16.))
            .child(left)
            .when(!self.connect.busy() && !self.rehearse, |left| {
                self.automatic_entry(left, panel(), cx)
            });
        let mut history = None;
        if !self.connect.busy() && (!report.history.is_empty() || report.can_retry) {
            let demo = self.host.borrow().preview();
            let mut header = row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(dp(6.))
                .child(
                    row()
                        .gap(dp(9.))
                        .child(motion::activity(
                            self.retry_motion,
                            p.accent,
                            p.quiet,
                            w,
                            cx,
                        ))
                        .child(bold(
                            if demo { "演示记录" } else { "上报记录" },
                            17.,
                            p.text,
                        )),
                );
            if report.history.len() > 3 {
                let (label, icon) = if self.history_open {
                    ("收起", Icon::Collapse)
                } else {
                    ("展开全部", Icon::Expand)
                };
                header = header.child(
                    self.button(HistoryToggle, label, false, cx)
                        .child(label)
                        .child(icon.draw(p.accent, 16.))
                        .a11y_disabled(false),
                );
            } else {
                header = header.child(text("仅本次运行", 13., p.quiet));
            }
            let mut records = panel().p(dp(16.)).gap(dp(8.)).child(header);
            if report.can_retry {
                let label = if demo { "模拟重试" } else { "立即重试" };
                records = records.child(
                    row()
                        .flex_wrap()
                        .gap(dp(8.))
                        .child(
                            self.button(RetryNow, label, false, cx)
                                .border_color(rgb(p.muted))
                                .child(label)
                                .a11y_disabled(false),
                        )
                        .child(text(
                            "重新连接后先上报设备状态，之后恢复原范围。",
                            13.,
                            p.quiet,
                        )),
                );
            }
            for item in report
                .history
                .iter()
                .take(if self.history_open { 12 } else { 3 })
            {
                records = records.child(div().bg(rgb(p.line)).h(px(1.))).child(
                    col()
                        .gap(dp(4.))
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .gap(dp(6.))
                                .flex_wrap()
                                .child(bold(item.heading.clone(), 14., p.text))
                                .child(text(item.timing.clone(), 13., p.quiet)),
                        )
                        .child(text(item.detail.clone(), 13., p.quiet)),
                );
            }
            history = Some(records);
        }
        // Keep live controls in the same place during failed validation,
        // retry and first dispatch, even before there is a history item.
        if !wide && report.active && !self.connect.busy() {
            return body.child(
                col()
                    .w_full()
                    .gap(dp(16.))
                    .child(info)
                    .child(left)
                    .children(history),
            );
        }
        // Keep simulated switches out of the connection flow.
        let (left, right) = if !flag("--demo")
            || !flag("--demo-trial")
            || self.connect.busy()
            || report.active
            || self.storage_unavailable()
        {
            (left.children(history), info)
        } else {
            (
                left.child(info).children(history),
                self.trial_panel(panel(), narrow, w, cx),
            )
        };
        Self::privacy_columns(body, left, right, wide)
    }

    pub(super) fn rule_entry(&self, mut info: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        if self.storage_unavailable() {
            info = info.child(text(
                "无法读取排除名单。请先在设置中恢复本机配置。",
                14.,
                p.warning,
            ));
        } else if !self.rehearse && self.connect.can_edit_rules() {
            info = info.child(div().h(px(1.)).bg(rgb(p.line))).child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(dp(6.))
                    .child(text(self.connect.rule_count(&self.profile), 14., p.quiet))
                    .child(
                        self.button(EditRules, "设置隐私规则", false, cx)
                            .border_color(rgb(p.muted))
                            .child("隐私规则")
                            .a11y_disabled(false),
                    ),
            );
        }
        info
    }

    fn privacy_columns(body: Div, left: Div, right: Div, wide: bool) -> Div {
        let columns = if wide {
            div().flex().flex_row().items_start()
        } else {
            col()
        };
        body.max_w(dp(1000.)).child(
            columns
                .w_full()
                .gap(dp(16.))
                .child(left.when(wide, |e| e.flex_1()))
                .child(right.when(wide, |e| e.flex_1())),
        )
    }

    fn trial_panel(&self, panel: Div, narrow: bool, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let t = &self.trial;
        let mut rules = self.profile.rules.clone();
        let notes_excluded = rules
            .iter()
            .any(|rule| privacy::exclusion_key(rule) == privacy::exclusion_key("Notes.exe"));
        if t.exclude && !notes_excluded && rules.len() < 64 {
            rules.push("Notes.exe".into());
        }
        let simulation = t.scope.show(t.scene, t.condition, &rules);
        let example = simulation.example;
        let base = t.scope.selected(Item::Base);
        let mut choices = row().flex_wrap().gap(dp(4.));
        for (i, id) in [Editor, Notes, Untitled, UnknownApp]
            .into_iter()
            .enumerate()
        {
            let name = privacy::SCENES[i];
            choices = choices.child(
                self.button(id, name, i == t.scene, cx)
                    .px(dp(if narrow { 6. } else { 10. }))
                    .h(dp(32.))
                    .child(name)
                    .a11y_disabled(false),
            );
        }
        let mut situation = row().flex_wrap().gap(dp(4.));
        for (id, label, condition) in [
            (NormalTrial, "正常", Condition::Normal),
            (LockedTrial, "锁屏", Condition::Locked),
            (RetryTrial, "重连首轮", Condition::Retry),
        ] {
            situation = situation.child(
                self.button(id, label, t.condition == condition, cx)
                    .h(dp(30.))
                    .px(dp(9.))
                    .child(label)
                    .a11y_disabled(false),
            );
        }
        let mut panel = panel
            .gap(dp(10.))
            .child(
                row()
                    .gap(dp(9.))
                    .child(Icon::Monitor.draw(p.accent, 20.))
                    .child(bold("隐私试算", 18., p.text)),
            )
            .child(text(
                "只用虚构窗口，不读取桌面，也不改变上报权限。",
                13.,
                p.quiet,
            ))
            .child(choices)
            .child(situation);
        for (label, item) in [
            ("模拟设备状态", Some(Item::Base)),
            ("模拟仅应用", Some(Item::App)),
            ("模拟应用与标题", Some(Item::Title)),
            ("模拟主屏截图", Some(Item::Screen)),
            (
                if notes_excluded {
                    "便笺 · 已在本机名单"
                } else if self.profile.rules.len() >= 64 {
                    "便笺 · 名单已满"
                } else {
                    "模拟排除便笺 · Notes.exe"
                },
                None,
            ),
        ] {
            let disabled = match item {
                Some(Item::Base) => false,
                Some(_) => !base,
                None => notes_excluded || self.profile.rules.len() >= 64,
            };
            let checked = item.map_or(
                notes_excluded || t.exclude && self.profile.rules.len() < 64,
                |i| t.scope.selected(i),
            );
            panel = panel.child(
                row()
                    .w_full()
                    .justify_between()
                    .child(text(label, 14., if disabled { p.quiet } else { p.text }))
                    .child(
                        toggle_switch(label, w)
                            .accessibility_label(label)
                            .checked(checked)
                            .color(rgb(p.accent))
                            .disabled(disabled)
                            .on_change(cx.listener(move |s, v: &bool, _, cx| {
                                if let Some(i) = item {
                                    s.trial.scope.set(i, *v);
                                } else {
                                    s.trial.exclude = *v;
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        panel = panel.child(text(simulation.reason, 13., p.accent));
        let output = col()
            .gap(dp(6.))
            .flex_1()
            .child(text(
                if t.scope.selected(Item::Title) {
                    "应用与标题"
                } else {
                    "程序名"
                },
                12.,
                p.quiet,
            ))
            .child(bold(example.app, 14., p.text))
            .child(text("截图", 12., p.quiet).mt(dp(3.)))
            .child(bold(example.screen, 14., p.text));
        let mut tile = col()
            .flex_none()
            .w(dp(144.))
            .h(dp(90.))
            .rounded(dp(7.))
            .overflow_hidden()
            .bg(rgb(p.surface));
        if let Some(cells) = example.cells {
            for colors in cells {
                tile = tile
                    .child(row().children(colors.map(|color| div().size(dp(9.)).bg(rgb(color)))));
            }
        } else {
            tile = tile
                .items_center()
                .justify_center()
                .child(Icon::Shield.draw(p.quiet, 24.));
        }
        let result = if narrow { col().items_start() } else { row() };
        panel
            .child(
                result
                    .gap(dp(10.))
                    .p(dp(14.))
                    .rounded(dp(10.))
                    .bg(rgb(p.banner))
                    .child(output)
                    .child(tile),
            )
            .child(text(
                format!(
                    "本机规则 {} 条。此处只模拟前台，截图色块仍可能透露配色与布局。",
                    self.profile.rules.len()
                ),
                13.,
                p.quiet,
            ))
    }
}
