//! Appearance and accent are independent. Save the user's seed, never the derived palette.
use super::*;
pub(crate) mod font;
pub(crate) mod loading;
mod navigation;
mod sections;
pub(crate) use sections::Section;
mod ordinary;
mod scale;
pub(crate) mod screenshot;
const SWATCHES: [Intent; 7] = [Blue, Iris, Graphite, Lavender, Apricot, Sakura, Ocean];

fn parse_color(value: &str) -> Option<u32> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

impl Desktop {
    pub(super) fn sync_night(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.invalid_night = false;
        let night = self.prefs.night;
        for (field, m) in self.time_fields.iter().zip([night.start, night.end]) {
            field.update(cx, |input, cx| {
                input.set_value(format!("{:02}:{:02}", m / 60, m % 60), w, cx)
            });
        }
    }

    pub(super) fn sync_accessibility(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let forced = system_accent::contrast(self.system_contrast.then_some(self.ink));
        let changed = match forced {
            Some(colors) => !self.system_contrast || colors != self.ink,
            None => {
                self.system_contrast
                    || self.prefs.resolve(w.appearance()) != self.scheme
                    || (self.prefs.accent == Accent::System
                        && self.scheme.ink(Accent::System) != self.ink)
            }
        };
        if changed {
            self.set_palette(forced, w, cx);
            cx.notify();
        } else {
            cx.set_reduce_motion(self.prefs.still || system_accent::reduce_motion());
        }
    }

    fn set_palette(&mut self, forced: Option<Ink>, w: &mut Window, cx: &mut Context<Self>) {
        self.system_contrast = forced.is_some();
        (self.scheme, self.ink) = if let Some(colors) = forced {
            (Scheme::Contrast, colors)
        } else {
            let scheme = self.prefs.resolve(w.appearance());
            (scheme, scheme.ink(self.prefs.accent))
        };
        self.apply(w, cx);
    }

    pub(super) fn refresh_theme(&mut self, w: &mut Window, cx: &mut Context<Self>, save: bool) {
        self.sync_font(w, cx);
        let forced = system_accent::contrast(self.system_contrast.then_some(self.ink));
        self.set_palette(forced, w, cx);
        if save {
            self.save_preferences(cx);
        } else {
            cx.notify();
        }
    }
    pub(super) fn change_settings(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        self.invalid = false;
        match id {
            Reset => {
                self.prefs = Preferences {
                    close: self.prefs.close,
                    layout: self.prefs.layout,
                    reopen: self.prefs.reopen,
                    notifications: self.prefs.notifications,
                    screenshot: self.prefs.screenshot,
                    ..Preferences::default()
                };
                self.sync_night(w, cx);
                self.field
                    .update(cx, |input, cx| input.set_value("", w, cx));
            }
            WindowsAccent => self.prefs.select_accent(Accent::System),
            Auto => self.prefs.mode = Mode::System,
            Light => self.prefs.mode = Mode::Light,
            Dark => self.prefs.mode = Mode::Dark,
            Scheduled => self.prefs.mode = Mode::Scheduled,
            ApplyNight if self.prefs.mode == Mode::Scheduled => {
                let Some(night) = preferences::Night::parse(
                    &self.time_fields[0].read(cx).value(),
                    &self.time_fields[1].read(cx).value(),
                )
                .filter(|n| n.start != n.end) else {
                    self.invalid_night = true;
                    return;
                };
                self.prefs.night = night;
                self.sync_night(w, cx);
            }
            ApplyNight => return,
            Apply => {
                let Some(seed) = parse_color(&self.field.read(cx).value()) else {
                    self.invalid = true;
                    return;
                };
                self.prefs.select_accent(Accent::Custom(seed));
            }
            _ => {
                if let Some(index) = SWATCHES.iter().position(|&item| item == id) {
                    self.prefs.select_accent(Accent::Preset(index));
                }
            }
        }
        self.refresh_theme(w, cx, true);
    }
    pub(super) fn settings(
        &self,
        body: Div,
        narrow: bool,
        wide: bool,
        fits: bool,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let prefs = self.prefs;
        let section = || {
            col()
                .gap(dp(10.))
                .w_full()
                .p(dp(if narrow { 12. } else { 18. }))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(dp(12.))
        };
        let line = |name: &'static str| {
            row()
                .w_full()
                .justify_between()
                .child(text(name, 14., p.text))
        };
        let responsive = |name: &'static str| {
            if narrow {
                col().gap(dp(8.)).child(bold(name, 14., p.text))
            } else {
                line(name)
            }
        };
        let segments = || row().gap(dp(3.)).rounded(dp(9.)).bg(rgb(p.base)).p(dp(3.));
        // Kit’s control wrapper reports bounds for keyboard focus scrolling.
        let option = |id, label: &'static str, selected| {
            self.button(id, label, selected, cx)
                .px(dp(if narrow { 7. } else { 12. }))
                .h(dp(32.))
                .child(label)
                .a11y_disabled(false)
        };
        let mut modes = segments().flex_wrap();
        for (id, label, mode) in [
            (Auto, "跟随系统", Mode::System),
            (Light, "浅色", Mode::Light),
            (Dark, "深色", Mode::Dark),
            (Scheduled, "定时", Mode::Scheduled),
        ] {
            modes = modes.child(option(id, label, prefs.mode == mode));
        }
        if self.transfer.busy() {
            return body.child(self.import_review(section(), w, cx));
        }
        let body = body
            .max_w(dp(if wide { 1020. } else { 780. }))
            .child(self.section_list(narrow, cx));
        let body = body
            .when_some(self.transfer.feedback(), |e, message| {
                #[cfg(windows)]
                let message = if self.profile.notices_muted() {
                    format!("{message} 本次运行已静音，重启后将使用上次保存的通知设置。")
                } else {
                    message
                };
                e.child(
                    text(message, 14., p.text)
                        .bg(rgb(p.banner))
                        .rounded(dp(8.))
                        .p(dp(12.))
                        .w_full(),
                )
            })
            .when(self.storage_unavailable(), |e| {
                e.child(text(
                    "本机设置无法读取，已暂停上报。请检查文件权限，或在「备份与迁移」中查看本机备份。",
                    14.,
                    p.warning,
                ))
            });
        let body = body.when(self.save_failed && !self.storage_unavailable(), |e| {
            e.child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(text("偏好未保存。请检查文件权限后重试。", 14., p.warning))
                    .when(!self.profile.preferences_pending(), |e| {
                        e.child(
                            self.button(RetryPreferences, "重新保存偏好", false, cx)
                                .child("重新保存")
                                .a11y_disabled(false),
                        )
                    }),
            )
        });
        let content = col()
            .id("settings-content")
            .role(Role::TabPanel)
            .aria_label(self.settings_section.label())
            .w_full()
            .gap(dp(14.));
        let group = || col().flex_1().min_w_0().gap(dp(14.));
        match self.settings_section {
            Section::Background => {
                return body.child(content.child(self.background_preferences(section(), cx)));
            }
            Section::Backups => {
                return body.child(content.child(self.import_options(section(), cx)));
            }
            Section::Reporting => {
                let reporting = self.report_preferences(section(), narrow, cx);
                if self.storage_unavailable() || self.host.borrow().snapshot().active {
                    return body.child(content.child(reporting));
                }
                let pictures = self.screenshot_timing(section(), narrow, cx);
                return body.child(if wide {
                    content
                        .flex_row()
                        .items_start()
                        .child(group().child(reporting))
                        .child(group().child(pictures))
                } else {
                    content.child(reporting).child(pictures)
                });
            }
            Section::Appearance => (),
        }
        let choices = responsive("主题模式").child(modes);
        let divider = || div().h(px(1.)).bg(rgb(p.line)).w_full().flex_none();
        let switch = |label: &'static str, checked: bool| {
            toggle_switch(label, w)
                .accessibility_label(label)
                .checked(checked)
                .color(rgb(p.accent))
        };
        let contrast = if self.system_contrast {
            line("Windows 对比度主题").child(bold("已启用", 14., p.text))
        } else {
            line("高对比度").child(switch("高对比度", prefs.contrast).on_change(cx.listener(
                |s, value: &bool, w, cx| {
                    s.prefs.contrast = *value;
                    s.refresh_theme(w, cx, true);
                },
            )))
        };
        let motion = line("减少动态效果").child(switch("减少动态效果", prefs.still).on_change(
            cx.listener(|s, value: &bool, w, cx| {
                s.prefs.still = *value;
                s.refresh_theme(w, cx, true);
            }),
        ));
        let mut swatches = row().flex_wrap().gap(dp(if narrow { 4. } else { 7. }));
        for (i, &(label, day, night)) in PRESETS.iter().enumerate() {
            let active = prefs.accent == Accent::Preset(i);
            let color = if self.ink.light_background() {
                day
            } else {
                night
            };
            swatches = swatches.child(
                self.button(SWATCHES[i], label, active, cx)
                    .border_color(rgb(if active { p.accent } else { p.line }))
                    .h(dp(35.))
                    .px(dp(9.))
                    .gap(dp(6.))
                    .child(div().size(dp(14.)).rounded(dp(7.)).bg(rgb(color)))
                    .child(text(label, 13., if active { p.accent } else { p.text }))
                    .a11y_disabled(false),
            );
        }
        if cfg!(windows) {
            swatches = swatches.child(
                self.button(
                    WindowsAccent,
                    "跟随 Windows 强调色",
                    prefs.accent == Accent::System,
                    cx,
                )
                .h(dp(35.))
                .child("跟随 Windows")
                .a11y_disabled(false),
            );
        }
        let mut custom = row()
            .gap(dp(10.))
            .child(
                div()
                    .w(dp(128.))
                    .child(Input::new(&self.field).aria_label("自定义主题色，六位十六进制")),
            )
            .child(
                self.button(Apply, "应用自定义色", false, cx)
                    .child("应用")
                    .a11y_disabled(false),
            );
        if !narrow {
            custom = custom.child(text(format!("当前 #{:06X}", p.accent), 13., p.quiet));
        }
        let note = if self.invalid {
            "请输入六位十六进制颜色，例如 #4869C6。"
        } else if self.system_contrast {
            "关闭 Windows 对比度主题后，使用这里选择的外观。"
        } else if prefs.contrast {
            "高对比度使用固定配色。关闭后恢复所选模式和主题色。"
        } else if prefs.accent == Accent::System && crate::system_accent::read().is_none() {
            "暂时无法读取 Windows 强调色，已使用默认雾霭蓝。"
        } else if matches!(prefs.accent,Accent::Custom(v) if v!=p.accent) {
            "已调节亮度以便阅读。原色已保留。"
        } else {
            ""
        };
        let mut layouts = segments().when(narrow, |e| e.flex_wrap());
        for (id, label, layout) in [
            (Split, "分栏", Layout::Split),
            (Workbench, "工作台", Layout::Workbench),
            (Sidebar, "侧边栏", Layout::Sidebar),
        ] {
            layouts = layouts.child(option(id, label, prefs.layout == layout));
        }
        let appearance = section()
            .child(choices)
            .when(prefs.mode == Mode::Scheduled, |e| {
                let time_field = |index: usize, name: &'static str| {
                    div()
                        .w(dp(83.))
                        .child(Input::new(&self.time_fields[index]).aria_label(name))
                };
                e.child(
                    row()
                        .gap(dp(6.))
                        .flex_wrap()
                        .when(!narrow, |e| e.child(text("深色时间段", 14., p.text)))
                        .child(time_field(0, "深色开始时间，24 小时制"))
                        .child(text("至", 13., p.quiet))
                        .child(time_field(1, "深色结束时间，24 小时制"))
                        .child(
                            self.button(ApplyNight, "应用深色时间段", false, cx)
                                .h(dp(32.))
                                .px(dp(8.))
                                .border_color(rgb(p.muted))
                                .child("应用时段")
                                .a11y_disabled(false),
                        ),
                )
                .child(if prefs.night.start == prefs.night.end {
                    text(
                        "开始与结束时间相同，全天使用浅色。请设置不同时间。",
                        13.,
                        p.warning,
                    )
                } else if self.invalid_night {
                    text(
                        format!(
                            "请填写两个不同的时间。仍按 {} 使用深色。",
                            prefs.night.label()
                        ),
                        13.,
                        p.danger,
                    )
                } else {
                    text(
                        format!("每天 {} 使用深色模式", prefs.night.label()),
                        13.,
                        p.quiet,
                    )
                })
            })
            .child(divider())
            .child(self.scale_control(w, cx))
            .child(divider())
            .child(self.font_control(narrow, cx))
            .child(divider())
            .child(contrast)
            .child(divider())
            .child(motion);
        let colors = section()
            .child(
                row()
                    .justify_between()
                    .child(bold("主题色", 15., p.text))
                    .child(
                        self.button(Reset, "恢复默认外观", false, cx)
                            .h(dp(30.))
                            .child(text("恢复默认外观", 13., p.accent))
                            .a11y_disabled(false),
                    ),
            )
            .child(swatches)
            .child(custom)
            .when_some(
                match (prefs.accent, prefs.swatch) {
                    (Accent::Custom(seed), Some(slot)) if slot != seed => Some(seed),
                    _ => None,
                },
                |e, seed| {
                    e.child(text(
                        format!("原色 #{seed:06X}，可应用上方保存的自定义色。"),
                        13.,
                        p.quiet,
                    ))
                },
            )
            .when(!note.is_empty(), |e| {
                e.child(text(
                    note,
                    13.,
                    if self.invalid { p.danger } else { p.quiet },
                ))
            });
        let restore_label = "启动时恢复上次页面";
        let saved = self.persist && !self.storage_unavailable();
        let layout_title = if saved {
            "概览布局"
        } else {
            "本次概览布局"
        };
        let layout = section()
            .child(responsive(layout_title).child(layouts))
            .when(!fits, |e| {
                e.child(text(
                    format!("放大窗口后显示{}布局。", prefs.layout.label()),
                    13.,
                    p.quiet,
                ))
            })
            .when(saved, |e| {
                e.child(divider())
                    .child(line(restore_label).child(
                        switch(restore_label, prefs.reopen != Reopen::Off).on_change(
                            cx.listener(|s, value: &bool, w, cx| s.choose_reopen(*value, w, cx)),
                        ),
                    ))
                    .child(text("仅恢复概览或网络与系统信息。", 13., p.quiet))
            });
        body.child(if wide {
            content
                .flex_row()
                .items_start()
                .child(group().child(appearance))
                .child(group().child(colors).child(layout))
        } else {
            content.child(appearance).child(colors).child(layout)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::parse_color;
    #[test]
    fn only_six_hex_digits_are_an_accent() {
        assert_eq!(parse_color("#12aBff"), Some(0x12abff));
        for invalid in ["#12345", "-12345", "12345z", "00000000", "＋12345"] {
            assert_eq!(parse_color(invalid), None);
        }
    }
}
