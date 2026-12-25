use super::*;
use crate::monitor::{Metric, Power, Times};
use canvas::{Canvas, Colors, mix};

#[derive(Clone)]
pub struct Snapshot {
    pub history: History,
    pub demo: bool,
    pub dark: bool,
    pub tray: bool,
    fixed_now: u64,
}

impl Snapshot {
    pub fn new(mut history: History, demo: bool, dark: bool, stale: bool, failed: bool) -> Self {
        let mut fixed_now = 0;
        if demo {
            let mut busy = 0;
            for i in 0..60u64 {
                let t = i as f64;
                let value = (24.
                    + 8. * (t * 0.4).sin()
                    + 6. * (t * 1.7).sin()
                    + if [7, 31, 49].contains(&i) { 41. } else { 0. })
                    as u64;
                busy += value;
                let used =
                    (8000. + 900. * (t * 0.13).sin() + 5. * t + 220. * (t * 1.2).sin()) as u64;
                fixed_now = i * INTERVAL;
                if (18..22).contains(&i) {
                    continue;
                }
                let valid = !failed || i != 59;
                let times = valid.then_some(Times {
                    kernel: (i + 1) * 100,
                    user: 0,
                    idle: (i + 1) * 100 - busy,
                    processors: 8,
                });
                let memory = valid.then_some((16384 << 20, (16384 - used) << 20));
                let power = valid.then(|| Power::read(1, 1, 84));
                history.observe(fixed_now, "14:32:05".into(), times, memory, power);
            }
            if stale {
                fixed_now += 16_000;
            }
        }
        Self {
            history,
            demo,
            dark,
            tray: false,
            fixed_now,
        }
    }
    fn time(&self) -> u64 {
        if self.demo {
            self.fixed_now
        } else {
            sensors::now()
        }
    }
    fn clock(&self, now: u64) -> String {
        self.history
            .current(now)
            .map_or("读数已过期".into(), |s| format!("采样于 {}", s.clock))
    }
    fn power(&self, now: u64) -> String {
        match self.history.current(now) {
            None => "电源读数过期".into(),
            Some(s) => s.power.map_or("无法读取电源".into(), Power::label),
        }
    }
    pub fn summary(&self) -> String {
        let now = self.time();
        let mut label = format!("仅本机，未分享。{}。{}。", self.clock(now), self.power(now));
        if self.demo {
            label.insert_str(0, "演示数据。");
        }
        for (m, title) in [(Metric::Cpu, "CPU"), (Metric::Memory, "内存")] {
            let reading = self
                .history
                .current(now)
                .and_then(|s| s.value(m))
                .map_or("暂无读数".into(), |v| format!("{v:.1}%"));
            let points = self.history.series(now, m);
            let values = points.iter().flatten().map(|p| p.1);
            let (mut low, mut high, count) = (100f64, 0f64, values.clone().count());
            for v in values {
                low = low.min(v);
                high = high.max(v);
            }
            label.push_str(&format!("{title} {reading}。近五分钟 {count} 个有效读数。"));
            if count > 0 {
                label.push_str(&format!("最低 {low:.1}%，最高 {high:.1}%。"));
            }
        }
        if !self.tray {
            label.push_str("托盘不可用，关闭窗口会退出。");
        }
        label
    }

    pub fn draw(&self, c: &Canvas, p: &Colors) {
        let now = self.time();
        let (w, h) = (c.w, c.h);
        let tight = h < 465 || w < 420;
        let two = w >= 860;
        let margin = if tight { 14 } else { 24 };
        let inner = w - 2 * margin;
        let short = h < 262;
        let head = if short {
            40
        } else if tight {
            72
        } else {
            116
        };
        let y = margin;
        c.panel((-2, -2, w + 4, h + 4), 0, p.bg, p.bg);
        c.panel(
            (margin, y, inner, head),
            16,
            p.tint,
            if p.hc { p.rule } else { p.tint },
        );
        let left = margin + if tight { 14 } else { 22 };
        let title = if self.demo {
            "仅本机  ·  演示"
        } else {
            "仅本机"
        };
        if short {
            c.text(
                (left, y, inner - 24, head),
                &format!("{title} · 未分享"),
                16,
                true,
                p.text,
                DT_LEFT,
            );
        } else {
            c.text(
                (left, y + head / 2 - 34, inner - 32, 42),
                title,
                if tight { 19 } else { 27 },
                true,
                p.text,
                DT_LEFT,
            );
            c.text(
                (left, y + head / 2 + 6, inner - 32, 26),
                if tight {
                    "未连接服务，未分享数据"
                } else {
                    "未连接服务，数据只留在本机。"
                },
                if tight { 13 } else { 15 },
                false,
                p.muted,
                DT_LEFT,
            );
            if !p.hc {
                illustration(
                    c,
                    w - margin - if tight { 51 } else { 82 },
                    y + head / 2 + 1,
                    tight,
                    self.dark,
                    p,
                );
            }
        }
        let row = if short {
            30
        } else if tight {
            40
        } else {
            60
        };
        let top = y + head + row;
        let gaps = [Metric::Cpu, Metric::Memory]
            .into_iter()
            .any(|m| self.history.series(now, m).len() > 1);
        let detail = if short {
            "本机读数"
        } else if gaps && (tight || w < 480) {
            "近 5 分钟 · 断线为缺测"
        } else if gaps && w >= 480 {
            "近 5 分钟  ·  每 5 秒采样  ·  断线为缺测"
        } else if tight {
            "近 5 分钟 · 每 5 秒采样"
        } else {
            "近 5 分钟  ·  每 5 秒采样"
        };
        c.text(
            (margin, y + head, inner, row),
            detail,
            if tight { 13 } else { 14 },
            true,
            p.text,
            DT_LEFT,
        );
        c.text(
            (margin, y + head, inner, row),
            &self.clock(now),
            13,
            false,
            p.muted,
            DT_RIGHT,
        );
        let foot = if short {
            32
        } else if tight {
            44
        } else {
            66
        };
        let gap = if tight { 8 } else { 14 };
        let area = h - foot - top;
        let cw = if two { (inner - gap) / 2 } else { inner };
        let ch = if two { area } else { (area - gap) / 2 };
        let (x2, y2) = if two {
            (margin + cw + gap, top)
        } else {
            (margin, top + ch + gap)
        };
        self.chart(c, p, (margin, top, cw, ch), Metric::Cpu, now);
        self.chart(c, p, (x2, y2, cw, ch), Metric::Memory, now);
        let label = if self.tray {
            "电源"
        } else {
            "托盘不可用 · × 退出"
        };
        c.text(
            (margin, h - foot, inner, foot),
            label,
            if tight { 12 } else { 14 },
            true,
            p.text,
            DT_LEFT,
        );
        c.text(
            (margin, h - foot, inner, foot),
            &self.power(now),
            if tight { 12 } else { 14 },
            false,
            p.muted,
            DT_RIGHT,
        );
    }

    fn chart(&self, c: &Canvas, p: &Colors, (x, y, w, h): Box2, metric: Metric, now: u64) {
        let cpu = matches!(metric, Metric::Cpu);
        let (name, accent) = if cpu {
            ("CPU", p.cpu)
        } else {
            ("内存", p.memory)
        };
        let compact = h < 132 || w < 366;
        let pad = if compact { 13 } else { 19 };
        let header = if h < 62 {
            h
        } else if compact {
            37
        } else {
            62
        };
        let current = self.history.current(now);
        let value = current.and_then(|s| s.value(metric));
        let reading = value.map_or_else(
            || {
                if current.is_none() {
                    "已过期".into()
                } else if cpu && self.history.warming_up() {
                    "等待下一次采样".into()
                } else {
                    "读取失败".into()
                }
            },
            |v| format!("{v:.1}%"),
        );
        c.panel((x, y, w, h), 14, p.card, p.rule);
        c.panel((x + pad, y + header / 2 - 7, 4, 14), 2, accent, accent);
        c.text(
            (x + pad + 12, y, w - 2 * pad - 12, header),
            name,
            if compact { 15 } else { 17 },
            true,
            p.text,
            DT_LEFT,
        );
        if !cpu
            && !compact
            && let Some((used, total)) = current.and_then(|s| s.memory)
        {
            let gb = |v| v as f64 / 1073741824.;
            c.text(
                (x + pad + 60, y, w - 2 * pad - 60, header),
                &format!("{:.1} / {:.1} GiB", gb(used), gb(total)),
                13,
                false,
                p.muted,
                DT_LEFT,
            );
        }
        let size = if value.is_none() {
            14
        } else if compact {
            19
        } else {
            27
        };
        c.text(
            (x + pad, y, w - 2 * pad, header),
            &reading,
            size,
            true,
            if value.is_none() { p.muted } else { p.text },
            DT_RIGHT,
        );
        let (left, right) = (x + pad, x + w - pad);
        let top = y + header;
        let bottom = y + h - if compact { 12 } else { 34 };
        if bottom - top < 12 {
            return;
        }
        let lines = self.history.series(now, metric);
        if lines.is_empty() {
            c.text(
                (left, top, right - left, bottom - top),
                if current.is_none() {
                    "等待重新采样"
                } else {
                    "等待有效读数"
                },
                12,
                false,
                p.muted,
                DT_CENTER,
            );
            return;
        }
        for level in 0..=2 {
            let row = top + level * (bottom - top) / 2;
            c.path(&[(left, row), (right, row)], p.rule, 1);
        }
        if !compact {
            c.text(
                (left, bottom, right - left, 32),
                "5 分钟前",
                12,
                false,
                p.muted,
                DT_LEFT,
            );
            c.text(
                (left, bottom, right - left, 32),
                "现在",
                12,
                false,
                p.muted,
                DT_RIGHT,
            );
        }
        let count = lines.len();
        for (index, line) in lines.into_iter().enumerate() {
            let mut pts: Vec<_> = line
                .iter()
                .map(|&(t, v)| {
                    (
                        left + (t * f64::from(right - left)).round() as i32,
                        bottom - (v * f64::from(bottom - top) / 100.).round() as i32,
                    )
                })
                .collect();
            if let (Some(&start), Some(&end)) = (pts.first(), pts.last()) {
                if !p.hc && pts.len() > 1 {
                    pts.extend([(end.0, bottom), (start.0, bottom)]);
                    c.path(&pts, mix(p.card, accent, 13), 0);
                    pts.truncate(pts.len() - 2);
                }
                c.path(&pts, accent, 2);
                if index + 1 == count && value.is_some() {
                    c.dot(end.0, end.1, if compact { 3 } else { 4 }, accent);
                } else if pts.len() == 1 {
                    c.dot(end.0, end.1, 2, accent);
                }
            }
        }
    }
}

fn illustration(c: &Canvas, x: i32, y: i32, tight: bool, dark: bool, p: &Colors) {
    let scale = |v| if tight { v * 2 / 3 } else { v };
    let xy = |a, b| (x + scale(a), y + scale(b));
    let ink = 0x223948;
    let sun = if dark { 0xffcf91 } else { 0xffc682 };
    let (sx, sy) = xy(12, -6);
    c.dot(sx, sy, scale(35), sun);
    if dark {
        c.dot(sx + scale(13), sy - scale(10), scale(27), p.tint);
    }
    let path = |points: &[(i32, i32)], color, width| {
        c.path(
            &points.iter().map(|&(a, b)| xy(a, b)).collect::<Vec<_>>(),
            color,
            width,
        )
    };
    for (a, b) in [(-41, -19), (45, 2)] {
        path(&[(a, b - 4), (a, b + 4)], p.cpu, 2);
        path(&[(a - 4, b), (a + 4, b)], p.cpu, 2);
    }
    // A sleeping cat on the sill.
    let fur = if dark { 0xa1bbce } else { ink };
    let light = if dark { ink } else { 0xffedcb };
    path(
        &[
            (-29, 22),
            (-28, -12),
            (-12, -2),
            (1, -2),
            (15, -12),
            (17, 22),
        ],
        fur,
        0,
    );
    let (cx, cy) = xy(-6, 13);
    c.dot(cx, cy, scale(22), fur);
    path(&[(-55, 31), (46, 31)], fur, 3);
    path(&[(9, 30), (29, 30), (35, 24), (35, 18), (31, 16)], fur, 5);
    for dx in [-16, 3] {
        path(&[(dx - 4, 11), (dx, 13), (dx + 4, 11)], light, 2);
    }
    path(&[(-9, 17), (-6, 19), (-3, 17)], light, 2);
    for dx in [-16, 4] {
        let (a, b) = xy(dx, 31);
        c.panel(
            (a - scale(7), b - scale(4), scale(14), scale(8)),
            4,
            sun,
            sun,
        );
    }
}
