use super::*;

pub(super) struct Trial {
    pub scene: usize,
    caption: bool,
    screen: bool,
    exclude: bool,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            scene: 0,
            caption: true,
            screen: true,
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
                .gap(px(12.))
                .p(px(if narrow { 16. } else { 20. }))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(px(14.))
        };
        let left = if self.rehearse {
            self.pairing_panel(cx)
        } else {
            self.device_panel(panel(), w, cx)
        };
        let report = self.host.borrow().snapshot();
        let mut info = panel().child(
            row()
                .gap(px(9.))
                .child(Icon::Shield.draw(p.accent, 20.))
                .child(bold(
                    if report.active {
                        "本轮分享"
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
                "允许分享",
                if report.active {
                    "仅设备状态"
                } else {
                    "无"
                },
            ),
            ("窗口标题与截图", "不采集"),
            ("分享状态", report.status),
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
            .child(text(report.receipt, 13., p.quiet))
            .when(report.status != "未授权", |e| {
                e.child(text(report.detail, 13., p.quiet))
            });
        // While entering credentials or reviewing consent, keep simulated
        // switches out of the decision and the live state alongside it.
        let (left, right) = if self.connect.busy() || report.active {
            (left, info)
        } else {
            (
                col().gap(px(16.)).child(left).child(info),
                self.trial_panel(panel(), narrow, cx),
            )
        };
        let columns = if wide {
            div().flex().flex_row().items_start()
        } else {
            col()
        };
        body.max_w(px(1000.)).child(
            columns
                .w_full()
                .gap(px(16.))
                .child(left.when(wide, |e| e.flex_1()))
                .child(right.when(wide, |e| e.flex_1())),
        )
    }

    fn trial_panel(&self, panel: Div, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let t = &self.trial;
        let rules = if t.exclude {
            vec!["Notes.exe".into()]
        } else {
            vec![]
        };
        let example = privacy::trial(t.scene, t.caption, t.screen, &rules);
        let mut choices = row().flex_wrap().gap(px(4.));
        for (i, id) in [Editor, Notes, Untitled, UnknownApp]
            .into_iter()
            .enumerate()
        {
            let name = privacy::SCENES[i];
            choices = choices.child(
                self.button(id, name, i == t.scene, cx)
                    .px(px(if narrow { 6. } else { 10. }))
                    .h(px(32.))
                    .child(name)
                    .a11y_disabled(false),
            );
        }
        let mut panel = panel
            .child(
                row()
                    .gap(px(9.))
                    .child(Icon::Monitor.draw(p.accent, 20.))
                    .child(bold("隐私试算", 18., p.text)),
            )
            .child(text(
                "仅使用虚构窗口，不读取桌面，也不改变分享授权。",
                13.,
                p.quiet,
            ))
            .child(choices);
        for (i, (label, value)) in [
            ("模拟应用与标题", t.caption),
            ("模拟主屏保护图", t.screen),
            ("排除便笺 · Notes.exe", t.exclude),
        ]
        .into_iter()
        .enumerate()
        {
            panel = panel.child(
                row()
                    .w_full()
                    .justify_between()
                    .child(text(label, 14., p.text))
                    .child(
                        Switch::new(label)
                            .accessibility_label(label)
                            .checked(value)
                            .color(rgb(p.accent))
                            .on_change(cx.listener(move |s, value: &bool, _, cx| {
                                match i {
                                    0 => s.trial.caption = *value,
                                    1 => s.trial.screen = *value,
                                    _ => s.trial.exclude = *value,
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let output = col()
            .gap(px(6.))
            .flex_1()
            .child(text("应用与标题", 12., p.quiet))
            .child(bold(example.title, 14., p.text))
            .child(text("保护图", 12., p.quiet).mt(px(3.)))
            .child(bold(example.screen, 14., p.text));
        let mut tile = col()
            .flex_none()
            .w(px(144.))
            .h(px(90.))
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(p.surface));
        if let Some(cells) = example.cells {
            for colors in cells {
                tile = tile
                    .child(row().children(colors.map(|color| div().size(px(9.)).bg(rgb(color)))));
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
                    .gap(px(10.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(rgb(p.banner))
                    .child(output)
                    .child(tile),
            )
            .child(text(
                "排除只看前台程序。即使处理成色块，保护图仍可能透露主屏配色和窗口布局。",
                13.,
                p.quiet,
            ))
    }
}
