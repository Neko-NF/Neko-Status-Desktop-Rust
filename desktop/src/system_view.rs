//! Local details. The sampler and its one-minute history belong to the visible page.
use super::*;
use crate::{
    desktop_guard as guard,
    network_info::{Network, Rates, Snapshot},
};
use std::collections::VecDeque;

const PERIOD: Duration = Duration::from_secs(2);
const WINDOW: Duration = Duration::from_secs(60);
const STALE: Duration = Duration::from_secs(6);

#[derive(Default)]
pub(super) struct Panel {
    scroll: gpui::ScrollHandle,
    task: Option<Task<()>>,
    snapshot: Option<Snapshot>,
    history: VecDeque<(Duration, Rates)>,
    observed: Option<(Instant, u64)>,
    unavailable: bool,
}

impl Panel {
    pub(super) fn scroll_key(&self, key: &str, factor: f32) -> bool {
        let step = self.scroll.bounds().size.height * 0.8;
        let mut offset = self.scroll.offset();
        let bottom = -self.scroll.max_offset().y.max(px(0.));
        offset.y = match key {
            "home" => px(0.),
            "end" => bottom,
            "pageup" => offset.y + step,
            "pagedown" => offset.y - step,
            "up" => offset.y + px(40. * factor),
            "down" => offset.y - px(40. * factor),
            _ => return false,
        }
        .clamp(bottom, px(0.));
        self.scroll.set_offset(offset);
        true
    }

    fn record(&mut self, snapshot: Option<Snapshot>) {
        if let Some(sample) = &snapshot
            && let Some(rates) = sample.network.and_then(|n| n.rates)
        {
            if self
                .history
                .back()
                .is_some_and(|(t, _)| sample.uptime.checked_sub(*t).is_none_or(|d| d >= STALE))
            {
                self.history.clear();
            }
            self.history.push_back((sample.uptime, rates));
            while self
                .history
                .front()
                .is_some_and(|(t, _)| sample.uptime - *t > WINDOW)
            {
                self.history.pop_front();
            }
        } else {
            self.history.clear();
        }
        self.unavailable = snapshot.is_none();
        self.snapshot = snapshot;
    }

    fn demo(&mut self) {
        if flag("--failed") || flag("--stale") {
            self.record(None);
            return;
        }
        let active = usize::from(!flag("--demo-offline"));
        for (i, bytes) in [
            13, 17, 46, 32, 29, 21, 8, 12, 9, 26, 43, 36, 14, 65, 38, 17, 11, 42, 48, 19, 13, 8,
            16, 24, 81, 57, 41, 16, 8, 36, 24u64,
        ]
        .into_iter()
        .enumerate()
        {
            self.record(Some(Snapshot {
                os_version: Some("Windows 11 · 26100".into()),
                architecture: Some("x64"),
                cpu_model: Some("AMD Ryzen 7 5700U with Radeon Graphics".into()),
                elevated: Some(false),
                logical_processors: Some(8),
                uptime: Duration::from_secs(119_220) + PERIOD * i as u32,
                memory_total: Some(16 << 30),
                memory_available: Some(6980 << 20),
                network: Some(Network {
                    active,
                    rates: (active > 0).then_some(Rates {
                        received: bytes * 96 * 1024,
                        sent: (bytes * 7 % 29 + 1) * 5120,
                    }),
                }),
            }));
        }
    }
}

// Serialize native calls even when an old page was dismissed during a read.
#[cfg(windows)]
fn reader() -> impl FnMut() -> Option<Snapshot> {
    use std::sync::Mutex;
    static ACCESS: Mutex<()> = Mutex::new(());
    let mut sampler = network_info::Sampler::default();
    move || {
        let _lock = ACCESS.try_lock().ok()?;
        guard::available().then(|| sampler.sample())
    }
}

#[cfg(not(windows))]
fn reader() -> impl FnMut() -> Option<Snapshot> {
    || None
}

fn read_budget(age: Duration) -> Duration {
    STALE.saturating_sub(age).min(STALE - PERIOD)
}

// A slow driver must not keep the previous speed on screen. Dropping
// the task does not interrupt a native call. ACCESS prevents a second
// enumeration until the first one has released its table.
async fn within<T>(read: impl Future<Output = T>, timer: impl Future<Output = ()>) -> Option<T> {
    use std::{future::poll_fn, pin::pin, task::Poll};
    let mut read = pin!(read);
    let mut timer = pin!(timer);
    poll_fn(|cx| {
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        read.as_mut().poll(cx).map(Some)
    })
    .await
}

impl Desktop {
    pub(super) fn sync_system(&mut self, w: &Window, visible: bool, cx: &mut Context<Self>) {
        let panel = &mut self.device_info;
        if self.page != Page::System || self.ask_close || !visible {
            if panel.task.is_some() || panel.snapshot.is_some() || panel.unavailable {
                *panel = Panel::default();
            }
            return;
        }
        if self.fixed.is_some() || !cfg!(windows) {
            if panel.snapshot.is_none() && !panel.unavailable {
                if self.fixed.is_some() && flag("--demo") {
                    panel.demo();
                } else {
                    panel.record(None);
                }
            }
            return;
        }
        if let Some(task) = &panel.task {
            if !task.is_ready() {
                return;
            }
            // The page can be opened again between the worker noticing it
            // was dismissed and the next layout. Start with new baselines.
            *panel = Panel::default();
        }
        panel.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let mut source = reader();
            let mut last_good: Option<(Instant, u64)> = None;
            loop {
                let (start, epoch) = (Instant::now(), guard::generation());
                let budget = match last_good {
                    Some((_, previous)) if epoch != previous => Duration::ZERO,
                    Some((instant, _)) => read_budget(start.duration_since(instant)),
                    None => read_budget(Duration::ZERO),
                };
                let reading = if budget.is_zero() {
                    None
                } else {
                    let timer = cx.background_executor().timer(budget);
                    let read = cx.background_executor().spawn(async move {
                        let result = source();
                        (source, result)
                    });
                    within(read, timer).await
                };
                let result = match reading {
                    Some((returned, Some(value)))
                        if epoch == guard::generation() && start.elapsed() < budget =>
                    {
                        source = returned;
                        Some(value)
                    }
                    _ => {
                        source = reader();
                        None
                    }
                };
                last_good = result.as_ref().map(|_| (start, epoch));
                if !weak
                    .update_in(cx, |s, w, cx| {
                        if s.page != Page::System || s.ask_close || !w.is_visible() {
                            return false;
                        }
                        let panel = &mut s.device_info;
                        panel.observed = Some((start, epoch));
                        panel.record(result);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                cx.background_executor().timer(PERIOD).await;
            }
        }));
    }

    pub(super) fn system_body(&self, body: Div, width: f32, tall: f32) -> Div {
        let p = self.ink;
        let narrow = width < 580.;
        let split = width >= 916.;
        let panel = &self.device_info;
        let stale = panel
            .observed
            .is_some_and(|(start, epoch)| epoch != guard::generation() || start.elapsed() >= STALE);
        let sample = panel.snapshot.as_ref().filter(|_| !stale);
        let network = sample.and_then(|s| s.network);
        let waiting = !panel.unavailable && sample.is_none();
        let unavailable = if waiting {
            "正在读取"
        } else {
            "暂不可用"
        };
        let group = |name: &'static str, glyph: Icon| {
            col()
                .when(split, |e| e.flex_1())
                .when(!split, |e| e.w_full())
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .rounded(dp(12.))
                .p(dp(if narrow { 14. } else { 22. }))
                .child(
                    row()
                        .gap(dp(8.))
                        .child(glyph.draw(p.accent, 20.))
                        .child(bold(name, 17., p.text)),
                )
        };
        if sample.is_none() && !waiting {
            return body.child(
                group("暂时无法读取本机数据", Icon::Monitor)
                    .when(panel.task.is_some(), |e| {
                        e.child(text("正在自动重试…", 14., p.quiet).mt(dp(10.)))
                    })
                    .child(
                        text(
                            concat!("客户端版本 ", env!("CARGO_PKG_VERSION")),
                            14.,
                            p.quiet,
                        )
                        .mt(dp(12.)),
                    ),
            );
        }
        let status = match network {
            None if waiting => "正在读取网络状态".into(),
            None => "暂时无法读取网络状态".into(),
            Some(Network { active: 0, .. }) => "未检测到已连接的物理网卡".into(),
            Some(n) => format!("已连接 {} 张物理网卡", n.active),
        };
        let mut net =
            group("网络状态", Icon::Network).child(text(status, 14., p.quiet).mt(dp(10.)));
        let rates = network.and_then(|n| n.rates);
        if let Some(r) = rates {
            for (name, value, down, tint) in [
                ("下载", r.received, true, p.accent),
                ("上传", r.sent, false, p.memory),
            ] {
                net = net
                    .child(
                        row()
                            .justify_between()
                            .mt(dp(16.))
                            .child(bold(name, 15., p.text))
                            .child(bold(rate_text(value), if narrow { 18. } else { 20. }, tint)),
                    )
                    .child(plot(&panel.history, down, tint, p));
            }
            net = net.child(
                row()
                    .justify_between()
                    .mt(dp(6.))
                    .child(text("1 分钟前", 12., p.quiet))
                    .child(text("现在", 12., p.quiet)),
            );
        } else {
            let message = match network {
                Some(Network { active: 0, .. }) => "连接后自动测量下载和上传速率",
                Some(_) => "正在测量下载和上传速率",
                None if waiting => "正在获取下载和上传速率",
                None => "正在重新读取网卡数据",
            };
            net = net.child(
                col()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .min_h(dp(104.))
                    .child(text(message, 14., p.quiet)),
            );
        }
        let mut system = group("系统信息", Icon::Monitor).gap(dp(10.));
        let fields = [
            ("操作系统", sample.and_then(|s| s.os_version.clone())),
            ("CPU 型号", sample.and_then(|s| s.cpu_model.clone())),
            (
                "处理器架构",
                sample.and_then(|s| s.architecture.map(String::from)),
            ),
            (
                "逻辑处理器",
                sample.and_then(|s| s.logical_processors.map(|n| n.to_string())),
            ),
            ("内存总量", sample.and_then(|s| s.memory_total.map(memory))),
            (
                "可用内存",
                sample.and_then(|s| s.memory_available.map(memory)),
            ),
            ("系统运行", sample.map(|s| uptime(s.uptime))),
            ("客户端版本", Some(env!("CARGO_PKG_VERSION").into())),
            (
                "当前运行权限",
                sample.and_then(|s| {
                    s.elevated
                        .map(|v| if v { "已提升" } else { "普通权限" }.to_owned())
                }),
            ),
        ];
        for (index, (name, value)) in fields.into_iter().enumerate() {
            system = system.child(
                row()
                    .justify_between()
                    .gap(dp(8.))
                    .when(index > 0, |e| {
                        e.border_t_1().border_color(rgb(p.line)).pt(dp(10.))
                    })
                    .child(text(name, 14., p.quiet).flex_none())
                    .child(
                        bold(value.unwrap_or_else(|| unavailable.into()), 14., p.text)
                            .min_w_0()
                            .text_right(),
                    ),
            );
        }
        let height = (tall - if width < 700. { 28. } else { 72. }).max(148.);
        let content = div()
            .flex()
            .w_full()
            .flex_none()
            .when(!split, |e| e.flex_col())
            .gap(dp(14.))
            .child(net)
            .child(system);
        body.max_w(dp(if split { 1024. } else { 780. }))
            .h(dp(height))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        col()
                            .size_full()
                            .id("system-scroll")
                            .overflow_y_scroll()
                            .track_scroll(&panel.scroll)
                            .child(content),
                    )
                    .child(gpui_kit::component::scroll::Scrollbar::vertical(
                        &panel.scroll,
                    )),
            )
    }
}

fn rate_text(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B/s");
    }
    let mut n = bytes as f64;
    let mut units = "B/s";
    for unit in ["KiB/s", "MiB/s", "GiB/s", "TiB/s", "PiB/s", "EiB/s"] {
        if n < 1024. {
            break;
        }
        n /= 1024.;
        units = unit;
    }
    format!("{n:.1} {units}")
}

fn memory(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
}

fn uptime(value: Duration) -> String {
    let mins = value.as_secs() / 60;
    let (days, hours, minutes) = (mins / 1440, mins / 60 % 24, mins % 60);
    if days > 0 {
        format!("{days} 天 {hours} 小时 {minutes} 分钟")
    } else if hours > 0 {
        format!("{hours} 小时 {minutes} 分钟")
    } else if minutes > 0 {
        format!("{minutes} 分钟")
    } else {
        "不到 1 分钟".into()
    }
}

fn plot(history: &VecDeque<(Duration, Rates)>, down: bool, tint: u32, p: Ink) -> Div {
    let now = history.back().map(|(t, _)| *t).unwrap_or_default();
    let values: Vec<_> = history
        .iter()
        .map(|(t, r)| {
            let value = if down { r.received } else { r.sent };
            (1. - (now - *t).as_secs_f32() / WINDOW.as_secs_f32(), value)
        })
        .collect();
    let peak = values.iter().map(|&(_, v)| v).max().unwrap_or_default();
    let chart = canvas(
        |_, _, _| {},
        move |rect, _, window, _| {
            let h = rect.size.height.as_f32();
            let w = rect.size.width.as_f32();
            let bar = w * 0.021;
            for line in [0., 0.5, 1.] {
                window.paint_quad(fill(
                    Bounds::new(
                        rect.origin + point(px(0.), px(line * h)),
                        size(px(w), px(1.)),
                    ),
                    rgb(p.line),
                ));
            }
            for &(x, rate) in &values {
                if rate == 0 {
                    continue;
                }
                let height = (h * rate as f32 / peak.max(1) as f32).max(2.);
                let start = rect.origin + point(px(x * (w - bar)), px(h - height));
                window.paint_quad(fill(
                    Bounds::new(start, size(px(bar), px(height))),
                    rgb(tint),
                ));
            }
        },
    )
    .size_full();
    col()
        .gap(dp(6.))
        .child(text(format!("峰值 {}", rate_text(peak)), 12., p.quiet))
        .child(div().w_full().h(dp(68.)).child(chart))
}

#[cfg(test)]
mod tests {
    use super::{Duration, Network, Panel, Rates, Snapshot, rate_text, uptime};

    fn sample(seconds: u64) -> Snapshot {
        Snapshot {
            uptime: Duration::from_secs(seconds),
            network: Some(Network {
                active: 1,
                rates: Some(Rates {
                    received: 0,
                    sent: 128,
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn discard_slow_or_simultaneously_expired_readings() {
        use std::future::{pending, ready};

        assert_eq!(super::read_budget(Duration::ZERO), Duration::from_secs(4));
        assert_eq!(
            super::read_budget(Duration::from_millis(5700)),
            Duration::from_millis(300)
        );
        assert_eq!(super::read_budget(Duration::from_secs(7)), Duration::ZERO);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(
            runtime.block_on(super::within(ready(9), pending())),
            Some(9)
        );
        assert_eq!(
            runtime.block_on(super::within(pending::<i32>(), ready(()))),
            None
        );
        assert_eq!(runtime.block_on(super::within(ready(9), ready(()))), None);
    }

    #[test]
    fn one_minute_history_discards_pauses_switches_and_errors() {
        let mut panel = Panel::default();
        for i in 0..=80 {
            panel.record(Some(sample(i * 2)));
        }
        assert_eq!(panel.history.len(), 31);
        assert_eq!(panel.history.front().unwrap().0.as_secs(), 100);
        assert_eq!(panel.history.back().unwrap().1.received, 0);

        panel.record(Some(sample(170)));
        assert_eq!(panel.history.len(), 1);
        let mut switched = sample(172);
        switched.network.as_mut().unwrap().rates = None;
        panel.record(Some(switched));
        assert!(panel.history.is_empty());
        panel.record(Some(sample(174)));
        panel.record(None);
        assert!(panel.history.is_empty() && panel.snapshot.is_none());
    }

    #[test]
    fn units_distinguish_idle_small_transfers_and_days() {
        assert_eq!(rate_text(0), "0 B/s");
        assert_eq!(rate_text(909), "909 B/s");
        assert_eq!(rate_text(1536), "1.5 KiB/s");
        assert_eq!(rate_text(1 << 20), "1.0 MiB/s");
        assert_eq!(uptime(Duration::from_secs(90_121)), "1 天 1 小时 2 分钟");
    }
}
