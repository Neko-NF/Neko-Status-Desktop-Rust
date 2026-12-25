use super::*;
use crate::preferences::{SCREENSHOT_SECONDS, ScreenshotTiming};

const PERIODS: [(Intent, u32, &str); 4] = [
    (Screenshot10, 10, "10 秒"),
    (Screenshot30, 30, "30 秒"),
    (Screenshot60, 60, "1 分"),
    (Screenshot300, 300, "5 分"),
];
const UNITS: [(Intent, u32, &str); 3] = [
    (ScreenshotSeconds, 1, "秒"),
    (ScreenshotMinutes, 60, "分"),
    (ScreenshotHours, 3600, "时"),
];

fn unit(seconds: u32) -> (Intent, u32, &'static str) {
    if seconds.is_multiple_of(3600) {
        UNITS[2]
    } else if seconds.is_multiple_of(60) {
        UNITS[1]
    } else {
        UNITS[0]
    }
}

fn duration(seconds: u32) -> String {
    let (_, scale, label) = unit(seconds);
    format!("{} {label}", seconds / scale)
}

fn parse(raw: &str, selected: Intent) -> Option<u32> {
    let raw = raw.trim();
    if raw.len() > 10 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = UNITS.iter().find(|(id, _, _)| *id == selected)?.1;
    raw.parse::<u32>()
        .ok()?
        .checked_mul(scale)
        .filter(|s| SCREENSHOT_SECONDS.contains(s))
}

pub(crate) fn frequency(interval: Option<u32>) -> String {
    match interval {
        None => "自动 · 随每次上报".into(),
        Some(seconds) => format!("定时 · 至少间隔 {}", duration(seconds)),
    }
}

pub(crate) fn preview(timing: ScreenshotTiming) -> String {
    if timing.timed {
        frequency(timing.interval())
    } else {
        format!("自动（定时值 {}）", duration(timing.seconds))
    }
}

pub(crate) struct TimingInput {
    pub field: Entity<InputState>,
    unit: Intent,
    invalid: bool,
}

impl TimingInput {
    pub fn new(seconds: u32, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let (unit, scale, _) = unit(seconds);
        let field =
            cx.new(|cx| InputState::new(w, cx).default_value((seconds / scale).to_string()));
        Self {
            field,
            unit,
            invalid: false,
        }
    }

    pub fn sync(&mut self, seconds: u32, w: &mut Window, cx: &mut Context<Desktop>) {
        let (unit, scale, _) = unit(seconds);
        self.unit = unit;
        self.invalid = false;
        self.field.update(cx, |input, cx| {
            input.set_value((seconds / scale).to_string(), w, cx)
        });
    }
}

impl Desktop {
    pub(crate) fn change_screenshot_timing(
        &mut self,
        id: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Settings
            || self.transfer.busy()
            || self.storage_unavailable()
            || self.host.borrow().snapshot().active
            || self.ask_close
        {
            return;
        }
        let mut next = self.prefs;
        match id {
            ScreenshotAuto | ScreenshotTimed => next.screenshot.timed = id == ScreenshotTimed,
            _ if !next.screenshot.timed => return,
            ScreenshotSeconds | ScreenshotMinutes | ScreenshotHours => {
                self.image_time.unit = id;
                self.image_time.invalid = false;
                cx.notify();
                return;
            }
            ApplyScreenshot => {
                let Some(seconds) = parse(
                    &self.image_time.field.read(cx).value(),
                    self.image_time.unit,
                ) else {
                    self.image_time.invalid = true;
                    cx.notify();
                    return;
                };
                next.screenshot.seconds = seconds;
            }
            _ => {
                let Some((_, sec, _)) = PERIODS.iter().find(|(item, _, _)| *item == id) else {
                    return;
                };
                next.screenshot.seconds = *sec;
            }
        }
        if self.persist && !self.profile.save(next, self.interval) {
            self.save_failed = true;
        } else {
            self.prefs = next;
            self.save_failed = false;
            self.image_time.sync(next.screenshot.seconds, w, cx);
        }
        cx.notify();
    }

    pub(crate) fn screenshot_timing(&self, panel: Div, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let timing = self.prefs.screenshot;
        let button = |id, label: &'static str, selected| {
            self.button(id, label, selected, cx)
                .px(px(if narrow { 7. } else { 10. }))
                .h(px(32.))
                .child(label)
                .a11y_disabled(false)
        };
        let mut panel = panel.child(div().w_full().h(px(1.)).bg(rgb(p.line))).child(
            row()
                .w_full()
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .child(bold("截图间隔", 15., p.text))
                .child(
                    row()
                        .gap(px(3.))
                        .rounded(px(9.))
                        .bg(rgb(p.base))
                        .p(px(3.))
                        .child(button(ScreenshotAuto, "自动", !timing.timed))
                        .child(button(ScreenshotTimed, "定时", timing.timed)),
                ),
        );
        if timing.timed {
            let mut times = row().flex_wrap().gap(px(3.));
            for (id, seconds, label) in PERIODS {
                times = times.child(button(id, label, seconds == timing.seconds));
            }
            let mut units = row().gap(px(2.)).rounded(px(9.)).bg(rgb(p.base)).p(px(2.));
            for (id, _, label) in UNITS {
                units = units.child(button(id, label, id == self.image_time.unit));
            }
            let custom = row()
                .gap(px(8.))
                .flex_wrap()
                .child(div().w(px(102.)).child(
                    Input::new(&self.image_time.field).aria_label("自定义截图间隔，至少 10 秒"),
                ))
                .child(units)
                .child(
                    self.button(ApplyScreenshot, "应用截图间隔", false, cx)
                        .border_color(rgb(p.muted))
                        .h(px(32.))
                        .child("应用间隔")
                        .a11y_disabled(false),
                );
            panel = panel
                .child(times)
                .child(custom)
                .when(self.image_time.invalid, |e| {
                    e.child(text(
                        "请输入至少 10 秒的整数，数值过大时请缩短间隔。",
                        13.,
                        p.danger,
                    ))
                });
        }
        let detail = if timing.timed {
            format!(
                "至少间隔 {}，随下一次上报发送隐私保护图。",
                duration(timing.seconds)
            )
        } else {
            format!(
                "开启主屏截图后，随上报发送隐私保护图（每 {} 秒）。",
                self.interval
            )
        };
        panel.child(text(detail, 13., p.quiet))
    }
}

#[cfg(test)]
mod tests {
    use super::{ScreenshotHours, ScreenshotMinutes, ScreenshotSeconds, parse, unit};
    #[test]
    fn durations_round_trip_without_truncation_or_overflow() {
        for seconds in [10, 59, 60, 3600, 3601, 86400, u32::MAX] {
            let (option, scale, _) = unit(seconds);
            assert_eq!(parse(&(seconds / scale).to_string(), option), Some(seconds));
        }
        for raw in ["-1", "+1", "", "1.5", "0", "4294967296", "1000000000000"] {
            assert_eq!(parse(raw, ScreenshotHours), None);
        }
        assert_eq!(parse("9", ScreenshotSeconds), None);
        assert_eq!(parse(" 1 ", ScreenshotMinutes), Some(60));
        assert_eq!(parse("1193047", ScreenshotHours), None);
    }
}
