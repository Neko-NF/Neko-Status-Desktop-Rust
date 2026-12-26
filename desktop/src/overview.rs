use super::*;

fn padding(width: f32, height: f32, snug: bool) -> f32 {
    if snug {
        6.
    } else if width < 580. || height < 420. {
        10.
    } else if width < 940. {
        20.
    } else {
        28.
    }
}

impl Layout {
    // The preference survives snapping a window or increasing the scale.
    pub(super) fn fits(self, width: f32, height: f32) -> bool {
        match self {
            Self::Workbench => true,
            Self::Sidebar => width >= 950. && height >= 540.,
            Self::Split => {
                let height = height - TOP_BAR;
                let margins = 2. * padding(width, height, false);
                width - margins >= 850. && height - margins >= 476.
            }
        }
    }
}

impl Desktop {
    fn overview_action(&self) -> (Intent, &'static str) {
        if self.storage_unavailable() || self.save_failed {
            return (RecoverSettings, "查看设置");
        }
        match self.host.borrow().state() {
            device::State::Reading => (CancelRestore, "取消读取"),
            device::State::ReadFailed(_) => (RetryRestore, "重新读取"),
            device::State::Local => (Details, "连接服务器"),
            device::State::Paired { .. } => (Details, "设置上报"),
            _ => (Details, "管理配对"),
        }
    }

    pub(super) fn overview_focus(&self) -> Intent {
        let session = self.host.borrow().snapshot();
        match self.return_focus {
            Details if session.active => Pause,
            Details if session.has_session => Details,
            Details | RecoverSettings
                if session.has_session || self.overview_action().0 != self.return_focus =>
            {
                Home
            }
            target => target,
        }
    }

    fn hero(
        &self,
        width: f32,
        height: f32,
        split: bool,
        inline_demo: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let compact = !split && (width < 560. || height < 150.);
        let report = self.host.borrow().snapshot();
        if report.has_session {
            let target = self.host.borrow().origin().unwrap_or_default().to_owned();
            let pause = self
                .button(Pause, "暂停上报", false, cx)
                .child("暂停上报")
                .a11y_disabled(false);
            let details = self
                .button(Details, "查看上报范围和服务器地址", false, cx)
                .child(if split { "上报详情" } else { "详情" })
                .a11y_disabled(false);
            let heading = if !report.active {
                report.status
            } else if self.fixed.is_some() {
                "模拟上报"
            } else {
                "正在上报"
            };
            let scope = if report.active {
                report.scope.label()
            } else {
                "已停发"
            };
            let mut surface = col()
                .w(dp(width))
                .h(dp(height))
                .px(dp(if compact { 14. } else { 22. }))
                .gap(dp(if compact { 5. } else { 14. }))
                .bg(rgb(p.banner))
                .rounded(dp(14.))
                .flex_none()
                .justify_center();
            let address = text(target, 14., p.text).w_full().truncate();
            if split {
                let section = |k| text(k, 13., p.quiet);
                let line = || div().h(px(1.)).bg(rgb(p.line));
                surface = surface
                    .justify_start()
                    .pt(dp(24.))
                    .pb(dp(20.))
                    .gap(dp(12.))
                    .child(
                        row()
                            .gap(dp(9.))
                            .child(Icon::Shield.draw(p.accent, 20.))
                            .child(bold(heading, 23., p.text)),
                    )
                    .child(bold(scope, 15., p.accent))
                    .child(text(report.detail, 14., p.text))
                    .child(line())
                    .child(section("服务器"))
                    .child(address)
                    .child(line())
                    .child(section("上报记录"))
                    .when(report.active, |e| e.child(bold(report.status, 15., p.text)))
                    .child(text(report.receipt, 14., p.text))
                    .child(
                        row()
                            .mt(dp(6.))
                            .gap(dp(8.))
                            .when(report.active, |e| e.child(pause))
                            .child(details),
                    )
                    .when(
                        height > 420. + (width - 44.) * 0.45 && self.scheme != Scheme::Contrast,
                        |e| {
                            e.child(div().flex_1()).child(
                                    img(self.art[2 + usize::from(self.scheme == Scheme::Night)]
                                        .clone())
                                    .w(dp(width - 44.))
                                    .h(dp((width - 44.) * 0.45)),
                                )
                        },
                    );
            } else {
                let heading = if report.active {
                    report.status
                } else {
                    heading
                };
                let label = col()
                    .min_w_0()
                    .flex_1()
                    .gap(dp(4.))
                    .child(bold(
                        if width < 450. && report.scope.screen {
                            match report.scope.app {
                                privacy::AppMode::Name => format!("{heading} · 状态+应用+截图"),
                                privacy::AppMode::WithTitle => {
                                    format!("{heading} · 状态+应用及标题+截图")
                                }
                                privacy::AppMode::Off => format!("{heading} · {scope}"),
                            }
                        } else {
                            format!("{heading} · {scope}")
                        },
                        if compact { 14. } else { 18. },
                        p.text,
                    ))
                    .child(address);
                let line = row()
                    .gap(dp(10.))
                    .child(label)
                    .when(report.active, |e| e.child(pause))
                    .when(!report.active || width >= 480., |e| e.child(details));
                surface = surface
                    .child(line)
                    .child(text(report.receipt, 13., p.quiet))
                    .when(!compact, |e| e.child(text(report.detail, 13., p.text)));
            }
            return surface;
        }
        if self.welcome && self.can_welcome() {
            return self.welcome_panel(width, height, split, cx);
        }
        let show_art = self.scheme != Scheme::Contrast
            && (split && height >= width * 0.45 + 346. || !split && width >= 640. && !compact);
        let mut hero = col()
            .relative()
            .bg(rgb(p.banner))
            .overflow_hidden()
            .flex_none()
            .rounded(dp(14.))
            .border_1()
            .border_color(rgb(p.line))
            .h(dp(height))
            .w(dp(width));
        if show_art {
            let art_width = if split {
                width - 2.
            } else {
                ((height - 2.) * 500. / 180.).min(width - 210.)
            };
            hero = hero.child(
                div()
                    .absolute()
                    .bottom_0()
                    .right(px(1.))
                    .w(dp(art_width))
                    .h(dp(art_width * if split { 0.45 } else { 0.36 }))
                    .child(
                        img(self.art
                            [usize::from(self.scheme == Scheme::Night) + 2 * usize::from(split)]
                        .clone())
                        .size_full(),
                    ),
            );
        }
        let title = if inline_demo {
            "仅本机 · 演示"
        } else {
            "仅本机"
        };
        let status = col()
            .gap(dp(4.))
            .when(!compact && height >= 150., |e| {
                e.child(
                    row()
                        .gap(dp(8.))
                        .child(Icon::Monitor.draw(p.quiet, 16.))
                        .child(text("这台电脑", 13., p.quiet)),
                )
            })
            .child(
                row()
                    .gap(dp(12.))
                    .child(bold(title, if compact { 17. } else { 26. }, p.text))
                    .when(self.can_welcome(), |e| {
                        e.child(
                            self.button(QuickStart, "快速开始，F1", false, cx)
                                .h(dp(28.))
                                .px(dp(8.))
                                .child(text("快速开始", 13., p.accent))
                                .a11y_disabled(false),
                        )
                    }),
            )
            .child(text(
                if self.storage_unavailable() {
                    "设置无法读取，已暂停上报"
                } else if self.save_failed {
                    "设置未保存，请重新核对"
                } else if self.host.borrow().state() == device::State::Reading {
                    "正在读取配对，尚未上报"
                } else if let device::State::ReadFailed(reason) = self.host.borrow().state() {
                    reason
                } else if self.lab.status() == pairing::Status::Paired {
                    "已模拟配对，未上报"
                } else if matches!(self.host.borrow().state(), device::State::Paired { .. }) {
                    if self.fixed.is_some() {
                        "已模拟配对，未上报"
                    } else if !self.tray && self.automatic.configured() {
                        "托盘不可用，本次未自动上报"
                    } else {
                        "已配对，未上报"
                    }
                } else if self.host.borrow().state() != device::State::Local {
                    "请核对凭据，未上报"
                } else if compact {
                    "未配对，未上报"
                } else {
                    "未连接服务，数据只保留在本机。"
                },
                if compact { 12. } else { 14. },
                p.quiet,
            ));
        let (primary, action) = self.overview_action();
        let main = self
            .button(primary, action, false, cx)
            .child(Icon::Shield.draw(p.on_accent, 16.))
            .child(action)
            .when(!compact, |e| e.child(Icon::Next.draw(p.on_accent, 15.)));
        let extra = |k: &'static str, v: &'static str| {
            row()
                .w_full()
                .justify_between()
                .child(text(k, 14., p.quiet))
                .child(bold(v, 14., p.text))
        };
        // Budget for the status, live range summary and art independently.
        // Keep text clear of the image, including at intermediate snap sizes.
        let room = height - if show_art { (width - 2.) * 0.45 } else { 0. };
        let summary_fits = split && room >= 444.;
        let spacing = if summary_fits {
            ((room - 314.) / 10.).clamp(13., 22.)
        } else {
            ((room - 238.) / 6.).clamp(16., 24.)
        };
        let bar = if compact {
            row().justify_between()
        } else {
            col().justify_center()
        }
        .size_full()
        .px(dp(if compact { 12. } else { 26. }))
        .child(status)
        .when(split, |e| {
            e.justify_start()
                .pt(dp(28.))
                .gap(dp(spacing))
                .child(div().h(px(1.)).bg(rgb(p.line)))
                .child(extra("设备配对", self.pairing_text()))
                .child(extra("上报范围", "无"))
                .child(extra("最近确认", "暂无"))
        })
        .child(
            row()
                .when(!compact, |e| e.mt(dp(if split { 6. } else { 12. })))
                .child(main.a11y_disabled(false)),
        );
        let bar = bar.when(summary_fits, |bar| {
            // Summarise the same observations as the plot. Gaps are not zeroes.
            let now = self.now();
            let summary = |metric: Metric, name: &'static str| {
                let mut sum = 0.;
                let mut peak = 0_f64;
                let mut n = 0;
                for (x, v) in self.history.series(now, metric).into_iter().flatten() {
                    if (1. - x) * 5. > f64::from(self.minutes) + 1e-6 {
                        continue;
                    }
                    peak = peak.max(v);
                    sum += v;
                    n += 1;
                }
                let value = if n == 0 {
                    "暂无读数".to_owned()
                } else {
                    format!("{:.1}%  /  {peak:.1}%", sum / f64::from(n))
                };
                row()
                    .w_full()
                    .justify_between()
                    .child(text(name, 14., p.quiet))
                    .child(bold(value, 14., p.text))
            };
            bar.mt_0()
                .child(div().h(px(1.)).mt(dp(14.)).bg(rgb(p.line)))
                .child(bold(
                    format!("近 {} 分钟 · 均值 / 峰值", self.minutes),
                    15.,
                    p.text,
                ))
                .child(summary(Metric::Cpu, "CPU"))
                .child(summary(Metric::Memory, "内存"))
        });
        hero.child(bar)
    }

    fn metrics(&self, width: f32, height: f32, window: &Window, cx: &Context<Self>) -> Div {
        let now = self.now();
        let p = self.ink;
        let dense = width < 580.;
        let short = height < 380.;
        let current = self.history.current(now);
        let value = |m| {
            current.and_then(|s| s.value(m)).map_or_else(
                || {
                    if current.is_none() {
                        "已过期"
                    } else if matches!(m, Metric::Cpu) && self.history.warming_up() {
                        "采样中"
                    } else {
                        "不可用"
                    }
                    .to_string()
                },
                |v| format!("{v:.1}%"),
            )
        };
        let memory = current.and_then(|s| s.memory).map(|(n, total)| {
            format!(
                "{:.1} / {:.1} GiB",
                n as f64 / 1073741824.,
                total as f64 / 1073741824.
            )
        });
        let power = current.and_then(|s| s.power);
        let level = power.map_or_else(
            || {
                if current.is_none() {
                    "已过期"
                } else {
                    "不可用"
                }
                .into()
            },
            |s| {
                s.battery.map_or_else(
                    || if s.absent { "无电池" } else { "未知" }.into(),
                    |v| format!("{v}%"),
                )
            },
        );
        let plugged = power.map(|v| {
            v.label()
                .split("  ·")
                .next()
                .unwrap_or_default()
                .to_string()
        });
        let pad = if dense { 12. } else { 24. };
        let size = if dense {
            17.
        } else if short {
            23.
        } else {
            28.
        };
        let measure = |label: &str, size: f32, weight: FontWeight| {
            let style = TextStyle {
                font_family: self.fonts.active.family.clone(),
                font_fallbacks: self.fonts.active.fallbacks.clone(),
                font_weight: weight,
                ..window.text_style()
            };
            window
                .text_system()
                .shape_line(
                    label.to_owned().into(),
                    px(size * ui_factor(window)),
                    &[style.to_run(label.len())],
                    None,
                )
                .width
                .as_f32()
                / ui_factor(window)
        };
        let lane = (width - 2. * pad - 2.) / 3.;
        let reading =
            |glyph: Icon, label: &'static str, tint: u32, value: String, info: Option<String>| {
                // Reserve the full percentage so sampling near 100% cannot
                // make the capacity blink. Narrow lanes retain the percentage.
                let info = info.filter(|detail| {
                    let digits = if matches!(glyph, Icon::Memory) {
                        "100.0%"
                    } else {
                        &value
                    };
                    !dense
                        && measure(digits, size, FontWeight::SEMIBOLD)
                            + 18.
                            + measure(detail, 13., FontWeight::NORMAL)
                            <= lane
                });
                col()
                    .flex_1()
                    .gap(dp(4.))
                    .child(
                        row()
                            .gap(dp(7.))
                            .child(glyph.draw(tint, if dense { 15. } else { 18. }))
                            .child(bold(label, if dense { 12. } else { 14. }, p.quiet)),
                    )
                    .child(
                        row()
                            .items_baseline()
                            .gap(dp(10.))
                            .child(bold(value, size, tint))
                            .when_some(info, |e, v| e.child(text(v, 13., p.quiet))),
                    )
            };
        let snug = dense && height < 204.;
        let vertical = if snug {
            6.
        } else if short {
            10.
        } else {
            20.
        };
        let readings = row()
            .w_full()
            .flex_none()
            .child(reading(
                Icon::Cpu,
                "CPU",
                p.accent,
                value(Metric::Cpu),
                None,
            ))
            .child(reading(
                Icon::Memory,
                "内存",
                p.memory,
                value(Metric::Memory),
                memory,
            ))
            .child(reading(
                Icon::Power,
                if width < 740. {
                    plugged
                        .as_deref()
                        .map(|s| match s {
                            "已接电源"
                                if width >= 480. && power.is_some_and(|p| p.battery.is_some()) =>
                            {
                                "电池 · 已接电源"
                            }
                            "未接电源"
                                if width >= 480. && power.is_some_and(|p| p.battery.is_some()) =>
                            {
                                "电池 · 未接电源"
                            }
                            "已接电源" => "已接电源",
                            "未接电源" => "未接电源",
                            _ => "电源",
                        })
                        .unwrap_or("电源")
                } else if power.is_some_and(|p| p.battery.is_some()) {
                    "电池"
                } else {
                    "电源"
                },
                p.text,
                level,
                plugged.filter(|_| width >= 740.),
            ));
        let time = current.map_or_else(
            || "读数已过期".into(),
            |s| {
                if width >= 380. {
                    format!("采样于 {}", s.clock)
                } else {
                    s.clock.clone()
                }
            },
        );
        let legend = |name: &'static str, color: u32, round: bool| {
            row()
                .gap(dp(5.))
                .child(
                    div()
                        .size(dp(8.))
                        .rounded(dp(if round { 4. } else { 1. }))
                        .bg(rgb(color)),
                )
                .child(text(name, if dense { 11. } else { 13. }, p.quiet))
        };
        let period = |intent: Intent, label: &'static str, selected: bool| {
            self.button(intent, label, selected, cx)
                .h(dp(if dense { 24. } else { 29. }))
                .px(dp(if dense { 6. } else { 11. }))
                .child(text(
                    label,
                    if dense { 11. } else { 13. },
                    if selected { p.accent } else { p.quiet },
                ))
                .a11y_disabled(false)
        };
        let heading = row()
            .justify_between()
            .child(
                row()
                    .gap(dp(if dense { 9. } else { 16. }))
                    .when(!dense, |e| e.child(bold("使用趋势", 17., p.text)))
                    .child(legend("CPU", p.accent, true))
                    .child(legend("内存", p.memory, false)),
            )
            .child(
                row()
                    .p(dp(2.))
                    .rounded(dp(10.))
                    .bg(rgb(p.base))
                    .child(period(Minute, "1 分钟", self.minutes == 1))
                    .child(period(Five, "5 分钟", self.minutes == 5)),
            );
        col()
            .flex_1()
            .min_w_0()
            .h(dp(height))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(dp(14.))
            .px(dp(pad))
            .py(dp(vertical))
            .gap(dp(if snug {
                4.
            } else if short {
                7.
            } else {
                14.
            }))
            .child(readings)
            .child(div().h(px(1.)).bg(rgb(p.line)).flex_none())
            .child(heading)
            .child(chart::plot(
                &self.history,
                now,
                self.minutes,
                p,
                dense || short,
            ))
            .child(
                row()
                    .justify_between()
                    .child(text(
                        format!("{time} · 每 5 秒更新"),
                        if dense { 12. } else { 13. },
                        p.quiet,
                    ))
                    .child(
                        self.button(SystemInfo, "网络与系统信息，Ctrl+4", false, cx)
                            .h(dp(if dense { 24. } else { 30. }))
                            .px(dp(if dense { 6. } else { 10. }))
                            .gap(dp(5.))
                            .child(bold(
                                "网络与系统信息",
                                if dense { 12. } else { 14. },
                                p.accent,
                            ))
                            .child(Icon::Next.draw(p.accent, 15.))
                            .a11y_disabled(false),
                    ),
            )
    }

    pub(super) fn overview(
        &self,
        width: f32,
        height: f32,
        split: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let inline_demo = width < 580. && self.fixed.is_some();
        let reporting = self.host.borrow().snapshot().has_session;
        // Even at 200% in a 960×640 window keep the sampling time visible.
        // Never compress the active reporting scope to make room.
        let snug = !reporting && width < 560. && height < 310.;
        let pad = padding(width, height, snug);
        let width = (width - 2. * pad).clamp(292., MAX_BODY);
        let top = pad.max((height - 1120.) * 0.5);
        let height = (height - 2. * pad).clamp(if snug { 258. } else { 290. }, 1120.);
        let gap = if snug {
            6.
        } else if height < 420. {
            10.
        } else {
            20.
        };
        let narrow = width < 560.;
        let hero_h = if snug {
            60.
        } else if reporting
            && (narrow || height < 510. || width < 640. || self.scheme == Scheme::Contrast)
        {
            if narrow { 116. } else { 110. }
        } else if narrow {
            76.
        } else if height < 510. || width < 640. || self.scheme == Scheme::Contrast {
            // Protect the graph when snapped to half a laptop screen.
            86.
        } else {
            (height * 0.30)
                .clamp(154., 216.)
                .min((width - 210.) * 0.36 + 2.)
        };
        let hero_w = if split {
            (width * 0.31).clamp(268., if width > 1400. { 400. } else { 355. })
        } else {
            width
        };
        let h = if split {
            height
        } else if self.welcome {
            hero_h.max(if width < 420. { 174. } else { 132. })
        } else {
            hero_h
        };
        let chart_w = if split { width - hero_w - gap } else { width };
        let chart_h = if split {
            height
        } else {
            (height - h - gap).max(if snug {
                192.
            } else if narrow {
                204.
            } else {
                275.
            })
        };
        let hero = self.hero(hero_w, h, split, inline_demo, cx);
        let metrics = self.metrics(chart_w, chart_h, window, cx);
        let content = if split {
            row().child(metrics).child(hero)
        } else {
            col().child(hero).child(metrics)
        };
        content.gap(dp(gap)).w(dp(width)).my(dp(top))
    }
}
