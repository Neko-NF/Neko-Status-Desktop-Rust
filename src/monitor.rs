//! Host-owned readings. Timestamps are milliseconds of uptime, including sleep.
use std::collections::VecDeque;
pub const INTERVAL: u64 = 5_000;
pub const SPAN: u64 = 300_000;
const STALE: u64 = 3 * INTERVAL;

#[derive(Clone, Copy)]
pub struct Times {
    pub idle: u64,
    pub kernel: u64, // includes idle
    pub user: u64,
    pub processors: u32,
}

impl Times {
    fn usage(self, old: Self) -> Option<f64> {
        if self.processors == 0 || self.processors != old.processors {
            return None;
        }
        let kernel = self.kernel.checked_sub(old.kernel)?;
        let total = kernel.checked_add(self.user.checked_sub(old.user)?)?;
        let idle = self.idle.checked_sub(old.idle)?;
        (total > 0 && idle <= kernel).then(|| percent(total - idle, total))
    }
}

fn percent(part: u64, total: u64) -> f64 {
    part as f64 * 100.0 / total as f64
}

#[derive(Clone, Copy, Default)]
pub struct Power {
    pub plugged: Option<bool>,
    pub battery: Option<u8>,
    pub absent: bool,
}

impl Power {
    pub fn read(ac: u8, flags: u8, level: u8) -> Self {
        let absent = flags != 255 && flags & 128 != 0;
        Self {
            plugged: match ac {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            battery: (!absent && level <= 100).then_some(level),
            absent,
        }
    }
    pub fn label(self) -> String {
        let source = match self.plugged {
            Some(true) => "已接电源",
            Some(false) => "未接电源",
            None => "供电未知",
        };
        let charge = match self.battery {
            Some(n) => format!("电量 {n}%"),
            None if self.absent => "无电池".into(),
            _ => "电量未知".into(),
        };
        format!("{source}  ·  {charge}")
    }
}

#[derive(Clone)]
pub struct Sample {
    pub at: u64,
    pub clock: String,
    pub cpu: Option<f64>,
    pub memory: Option<(u64, u64)>, // used, total
    pub power: Option<Power>,
}

#[derive(Clone, Copy)]
pub enum Metric {
    Cpu,
    Memory,
}
impl Sample {
    pub fn value(&self, metric: Metric) -> Option<f64> {
        match metric {
            Metric::Cpu => self.cpu,
            Metric::Memory => self.memory.map(|(used, total)| percent(used, total)),
        }
    }
}

#[derive(Clone, Default)]
pub struct History {
    points: VecDeque<Sample>,
    previous: Option<Times>,
}
impl History {
    pub fn observe(
        &mut self,
        at: u64,
        clock: String,
        times: Option<Times>,
        memory: Option<(u64, u64)>,
        power: Option<Power>,
    ) {
        if self.points.back().is_some_and(|p| p.at == at) {
            return;
        }
        if self.points.back().is_some_and(|p| p.at > at) {
            self.points.clear();
        }
        let cpu = self
            .points
            .back()
            .filter(|p| at - p.at < STALE)
            .and_then(|_| times?.usage(self.previous?));
        self.previous = times;
        let memory = memory
            .filter(|&(total, free)| total > 0 && free <= total)
            .map(|(total, free)| (total - free, total));
        while self.points.len() >= 60 || self.points.front().is_some_and(|p| at - p.at >= SPAN) {
            self.points.pop_front();
        }
        self.points.push_back(Sample {
            at,
            clock,
            cpu,
            memory,
            power,
        });
    }
    pub fn current(&self, now: u64) -> Option<&Sample> {
        self.points
            .back()
            .filter(|p| now.checked_sub(p.at).is_some_and(|age| age < STALE))
    }
    pub fn warming_up(&self) -> bool {
        self.previous.is_some() && self.points.back().is_some_and(|p| p.cpu.is_none())
    }
    // A separate segment after a missing observation. No interpolated zeroes.
    pub fn series(&self, now: u64, metric: Metric) -> Vec<Vec<(f64, f64)>> {
        let mut lines: Vec<Vec<_>> = Vec::new();
        if self.current(now).is_none() {
            return lines;
        }
        let mut prev = None;
        for p in &self.points {
            if now - p.at >= SPAN {
                continue;
            }
            let Some(v) = p.value(metric) else {
                prev = None;
                continue;
            };
            if prev.is_none_or(|last| p.at - last >= INTERVAL * 3 / 2) {
                lines.push(Vec::new());
            }
            if let Some(line) = lines.last_mut() {
                line.push((1.0 - (now - p.at) as f64 / SPAN as f64, v));
            }
            prev = Some(p.at);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tick(history: &mut History, at: u64, cpu: Option<Times>) {
        history.observe(
            at,
            "08:00:01".into(),
            cpu,
            Some((8, 3)),
            Some(Power::read(1, 128, 255)),
        )
    }
    fn cpu(n: u64) -> Times {
        Times {
            idle: n * 3,
            kernel: n * 4,
            user: n * 2,
            processors: 4,
        }
    }
    #[test]
    fn missing_and_expired_are_not_zero() {
        let mut h = History::default();
        tick(&mut h, 0, Some(cpu(1)));
        assert!(h.warming_up());
        let point = h.current(0).unwrap();
        assert_eq!(point.clock, "08:00:01");
        assert_eq!(point.power.unwrap().label(), "已接电源  ·  无电池");
        assert_eq!(point.value(Metric::Memory), Some(62.5));
        tick(&mut h, 5000, Some(cpu(2)));
        assert_eq!(h.current(5000).unwrap().cpu, Some(50.));
        assert!(h.current(4999).is_none());
        assert!(h.series(20_000, Metric::Cpu).is_empty());
        tick(&mut h, 5000, None);
        assert_eq!(h.current(5000).unwrap().cpu, Some(50.));
        tick(&mut h, 20_000, Some(cpu(3)));
        assert!(h.current(20_000).unwrap().cpu.is_none());
        assert_eq!(h.series(20_000, Metric::Memory).len(), 2);
        tick(&mut h, 25_000, None);
        tick(&mut h, 30_000, Some(cpu(5)));
        assert!(h.current(30_000).unwrap().cpu.is_none());
    }
    #[test]
    fn reject_discontinuous_counters() {
        for next in [
            cpu(0),
            cpu(1),
            Times {
                processors: 8,
                ..cpu(2)
            },
            Times { idle: 9, ..cpu(2) },
            Times {
                kernel: 2,
                ..cpu(2)
            },
        ] {
            assert!(next.usage(cpu(1)).is_none());
        }
    }
    #[test]
    fn time_axis_and_invalid_memory() {
        let mut h = History::default();
        for i in 0..80 {
            tick(&mut h, i * INTERVAL, Some(cpu(i)));
        }
        let lines = h.series(79 * INTERVAL, Metric::Cpu);
        assert_eq!(lines[0].len(), 60);
        assert_eq!(lines[0][59].0, 1.);
        h.observe(400_000, String::new(), None, Some((1, 2)), None);
        tick(&mut h, 405_000, None);
        assert_eq!(h.series(405_000, Metric::Memory).len(), 2);
        tick(&mut h, 2000, None);
        assert_eq!(h.points.len(), 1);
        assert_eq!(Power::read(255, 255, 255).label(), "供电未知  ·  电量未知");
        assert_eq!(Power::read(0, 1, 0).label(), "未接电源  ·  电量 0%");
    }
}
