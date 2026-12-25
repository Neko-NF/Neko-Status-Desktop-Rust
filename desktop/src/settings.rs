//! Appearance and accent are independent. Save the user's seed, never the derived palette.
use super::*;
const SWATCHES: [Intent; 7] = [Blue, Iris, Graphite, Lavender, Apricot, Sakura, Ocean];

fn parse_color(value: &str) -> Option<u32> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

impl Desktop {
    pub(super) fn refresh_theme(&mut self, w: &mut Window, cx: &mut Context<Self>, save: bool) {
        self.scheme = self.prefs.resolve(w.appearance());
        self.ink = self.scheme.ink(self.prefs.accent);
        self.apply(w, cx);
        if save && self.persist {
            self.save_failed = !self.profile.save(self.prefs, self.interval);
        }
        cx.notify();
    }
    pub(super) fn change_settings(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        self.invalid = false;
        match id {
            Reset => {
                self.prefs = Preferences::default();
                self.field
                    .update(cx, |input, cx| input.set_value("", w, cx));
            }
            WindowsAccent => self.prefs.accent = Accent::System,
            Auto => self.prefs.mode = Mode::System,
            Light => self.prefs.mode = Mode::Light,
            Dark => self.prefs.mode = Mode::Dark,
            Apply => {
                let Some(seed) = parse_color(&self.field.read(cx).value()) else {
                    self.invalid = true;
                    return;
                };
                self.prefs.accent = Accent::Custom(seed);
                self.prefs.swatch = Some(seed);
            }
            _ => {
                if let Some(index) = SWATCHES.iter().position(|&item| item == id) {
                    self.prefs.accent = Accent::Preset(index);
                }
            }
        }
        self.refresh_theme(w, cx, true);
    }
    pub(super) fn settings(&self, body: Div, narrow: bool, wide: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let prefs = self.prefs;
        let section = || {
            col()
                .gap(px(10.))
                .w_full()
                .p(px(if narrow { 12. } else { 18. }))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(px(12.))
        };
        let line = |name: &'static str| {
            row()
                .w_full()
                .justify_between()
                .child(text(name, 14., p.text))
        };
        let responsive = |name: &'static str| {
            if narrow {
                col().gap(px(8.)).child(bold(name, 14., p.text))
            } else {
                line(name)
            }
        };
        let segments = || row().gap(px(3.)).rounded(px(9.)).bg(rgb(p.base)).p(px(3.));
        // Kit’s control wrapper reports bounds for keyboard focus scrolling.
        let option = |id, label: &'static str, selected| {
            self.button(id, label, selected, cx)
                .px(px(if narrow { 7. } else { 12. }))
                .h(px(32.))
                .child(label)
                .a11y_disabled(false)
        };
        let mut modes = segments();
        for (id, label, mode) in [
            (Auto, "跟随系统", Mode::System),
            (Light, "浅色", Mode::Light),
            (Dark, "深色", Mode::Dark),
        ] {
            modes = modes.child(option(id, label, prefs.mode == mode));
        }
        if self.transfer.busy() {
            return body.child(self.import_review(section(), cx));
        }
        let choices = responsive("外观模式").child(modes);
        let divider = || div().h(px(1.)).bg(rgb(p.line)).w_full().flex_none();
        let switch = |label: &'static str, checked: bool| {
            Switch::new(label)
                .accessibility_label(label)
                .checked(checked)
                .color(rgb(p.accent))
        };
        let contrast = line("高对比度").child(switch("高对比度", prefs.contrast).on_change(
            cx.listener(|s, value: &bool, w, cx| {
                s.prefs.contrast = *value;
                s.refresh_theme(w, cx, true);
            }),
        ));
        let motion = line("减少动态效果").child(switch("减少动态效果", prefs.still).on_change(
            cx.listener(|s, value: &bool, w, cx| {
                s.prefs.still = *value;
                s.refresh_theme(w, cx, true);
            }),
        ));
        let mut swatches = row().flex_wrap().gap(px(if narrow { 4. } else { 7. }));
        for (i, &(label, day, night)) in PRESETS.iter().enumerate() {
            let active = prefs.accent == Accent::Preset(i);
            let color = if self.scheme == Scheme::Day {
                day
            } else {
                night
            };
            swatches = swatches.child(
                self.button(SWATCHES[i], label, active, cx)
                    .border_color(rgb(if active { p.accent } else { p.line }))
                    .h(px(35.))
                    .px(px(9.))
                    .gap(px(6.))
                    .child(div().size(px(14.)).rounded(px(7.)).bg(rgb(color)))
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
                .h(px(35.))
                .child("跟随 Windows")
                .a11y_disabled(false),
            );
        }
        let mut custom = row()
            .gap(px(10.))
            .child(
                div()
                    .w(px(128.))
                    .child(Input::new(&self.field).aria_label("自定义强调色，六位十六进制")),
            )
            .child(
                self.button(Apply, "应用自定义色", false, cx)
                    .child("应用")
                    .a11y_disabled(false),
            );
        if !narrow {
            custom = custom.child(text(format!("当前强调色  #{:06X}", p.accent), 13., p.quiet));
        }
        let note = if self.invalid {
            "请输入六位十六进制颜色，例如 #4869C6。"
        } else if prefs.contrast {
            "高对比度使用固定配色。关闭后恢复所选模式和强调色。"
        } else if prefs.accent == Accent::System && crate::system_accent::read().is_none() {
            "暂时无法读取 Windows 强调色，已使用默认雾霭蓝。"
        } else if matches!(prefs.accent,Accent::Custom(v) if v!=p.accent) {
            "已调整颜色明度以保持文字可读。原色仍会保留。"
        } else {
            "自定义色会按当前外观调整对比度。"
        };
        let mut layouts = segments().when(narrow, |e| e.flex_wrap());
        for (id, label, layout) in [
            (Split, "分栏", Layout::Split),
            (Workbench, "工作台", Layout::Workbench),
            (Sidebar, "侧边栏", Layout::Sidebar),
        ] {
            layouts = layouts.child(option(id, label, self.layout == layout));
        }
        let appearance = section()
            .child(choices)
            .when_some(
                match prefs.mode {
                    Mode::Scheduled(night) => Some(night),
                    _ => None,
                },
                |e, night| {
                    e.child(text(
                        format!(
                            "按本地时间 {} 使用深色。选择其他模式可取消定时。",
                            night.label()
                        ),
                        13.,
                        p.quiet,
                    ))
                },
            )
            .child(divider())
            .child(contrast)
            .child(divider())
            .child(motion);
        let colors = section()
            .child(
                row()
                    .justify_between()
                    .child(bold("强调色", 15., p.text))
                    .child(
                        self.button(Reset, "恢复默认外观", false, cx)
                            .h(px(30.))
                            .child(text("恢复默认外观", 13., p.accent))
                            .a11y_disabled(false),
                    ),
            )
            .child(swatches)
            .child(custom)
            .child(text(
                note,
                13.,
                if self.invalid { p.danger } else { p.quiet },
            ));
        let layout = section().child(responsive("本次窗口布局").child(layouts));
        let reporting = self.report_preferences(section(), narrow, cx);
        let transfer = self.import_options(section(), cx);
        let body = body.when_some(self.transfer.feedback(), |e, message| {
            e.child(text(message, 14., p.text).bg(rgb(p.banner)).rounded(px(8.)).p(px(12.)).w_full())
        }).when(self.storage_unavailable(), |e| {
            e.child(text("无法读取本机设置。当前仅临时显示默认外观，分享已禁用。请检查 settings-v1 文件和目录权限，恢复备份后重开窗口。", 14., p.warning))
        });
        let body = if wide {
            let group = || col().flex_1().gap(px(14.));
            body.max_w(px(1020.)).child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(group().child(appearance).child(colors))
                    .child(group().child(reporting).child(transfer).child(layout)),
            )
        } else {
            body.child(appearance)
                .child(colors)
                .child(reporting)
                .child(transfer)
                .child(layout)
        };
        body.child(text(
            if self.storage_unavailable() {
                "本机设置不可用，当前更改不能持久保存。"
            } else if self.save_failed {
                "设置未保存，请检查本机配置和写入权限。"
            } else if self.tray && self.persist {
                "外观自动保存在本机。关闭窗口或按 Ctrl+W 收起至托盘，Ctrl+Q 退出。"
            } else if self.tray {
                "演示期间不保存外观。关闭窗口或按 Ctrl+W 收起至托盘，Ctrl+Q 退出。"
            } else if !self.persist {
                "演示期间不保存外观。Ctrl+W 最小化，关闭窗口即退出。"
            } else {
                "外观自动保存在本机。Ctrl+W 最小化，关闭窗口即退出。"
            },
            13.,
            if self.save_failed { p.warning } else { p.quiet },
        ))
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
