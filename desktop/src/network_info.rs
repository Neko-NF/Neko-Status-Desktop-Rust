//! Local-only system information. Keep one sampler per open information view.
use std::time::Duration;

#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rates {
    pub received: u64,
    pub sent: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    pub active: usize,
    /// Bytes per second. Two comparable observations are required.
    pub rates: Option<Rates>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub os_version: Option<String>,
    pub elevated: Option<bool>,
    pub cpu_model: Option<String>,
    pub architecture: Option<&'static str>,
    pub logical_processors: Option<u32>,
    pub uptime: Duration,
    pub memory_total: Option<u64>,
    pub memory_available: Option<u64>,
    pub network: Option<Network>,
}

#[cfg(any(windows, test))]
#[derive(Default)]
pub struct Sampler {
    previous: Option<Observation>,
    #[cfg(windows)]
    key: std::hash::RandomState,
    #[cfg(windows)]
    model: std::cell::OnceCell<Option<String>>,
}

#[cfg(any(windows, test))]
struct Observation {
    uptime: Duration,
    awake: Duration,
    rows: Vec<Counter>,
}

#[cfg(any(windows, test))]
struct Counter {
    // Only a transient, sampler-specific comparison value. No adapter
    // metadata, addresses or names leave the OS table.
    tag: u64,
    received: u64,
    sent: u64,
}

#[cfg(any(windows, test))]
impl Sampler {
    fn observe(&mut self, reading: Option<Observation>) -> Option<Network> {
        let previous = self.previous.take();
        let mut current = reading?;
        current.rows.sort_unstable_by_key(|r| r.tag);
        if current.rows.windows(2).any(|r| r[0].tag == r[1].tag) {
            return None;
        }
        let active = current.rows.len();
        let rates = previous.and_then(|old| rate(&old, &current));
        if active > 0 {
            self.previous = Some(current);
        }
        Some(Network { active, rates })
    }
}

#[cfg(any(windows, test))]
fn rate(old: &Observation, current: &Observation) -> Option<Rates> {
    let elapsed = current.uptime.checked_sub(old.uptime)?;
    let awake = current.awake.checked_sub(old.awake)?;
    // Uptime includes sleep. Unbiased interrupt time excludes it. Allow
    // for clock granularity, and discard long pauses or rapid reentry.
    if !(Duration::from_millis(500)..=Duration::from_secs(15)).contains(&elapsed)
        || elapsed.abs_diff(awake) > Duration::from_millis(100)
        || old.rows.len() != current.rows.len()
        || current.rows.is_empty()
    {
        return None;
    }
    let (mut received, mut sent) = (0u128, 0u128);
    for (before, after) in old.rows.iter().zip(&current.rows) {
        if before.tag != after.tag {
            return None;
        }
        received += u128::from(after.received.checked_sub(before.received)?);
        sent += u128::from(after.sent.checked_sub(before.sent)?);
    }
    let per_second = |bytes: u128| u64::try_from(bytes * 1000 / elapsed.as_millis()).ok();
    Some(Rates {
        received: per_second(received)?,
        sent: per_second(sent)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(ms: u64, awake: u64, raw: &[(u64, u64, u64)]) -> Observation {
        Observation {
            uptime: Duration::from_millis(ms),
            awake: Duration::from_millis(awake),
            rows: raw
                .iter()
                .map(|&(tag, received, sent)| Counter {
                    tag,
                    received,
                    sent,
                })
                .collect(),
        }
    }

    #[test]
    fn sum_only_comparable_adapters_in_any_table_order() {
        let mut sampler = Sampler::default();
        let a = reading(0, 0, &[(1, 500, 100), (2, 100, 100)]);
        let b = reading(2500, 2487, &[(2, 200, 200), (1, 650, 125)]);
        assert_eq!(sampler.observe(Some(a)).unwrap().rates, None);
        let sample = Snapshot {
            network: sampler.observe(Some(b)),
            ..Default::default()
        };
        assert_eq!(
            sample.network,
            Some(Network {
                active: 2,
                rates: Some(Rates {
                    received: 100,
                    sent: 50
                }),
            })
        );
    }

    #[test]
    fn remove_baseline_on_failure_disconnect_or_ambiguous_reading() {
        let mut sampler = Sampler::default();
        let single = |ms| Some(reading(ms, ms, &[(1, 0, 0)]));
        assert_eq!(sampler.observe(single(0)).unwrap().rates, None);
        assert_eq!(
            sampler.observe(single(1000)).unwrap().rates,
            Some(Rates {
                received: 0,
                sent: 0
            })
        );
        assert_eq!(sampler.observe(None), None);
        assert_eq!(sampler.observe(single(2000)).unwrap().rates, None);
        assert_eq!(
            sampler.observe(Some(reading(3000, 3000, &[]))),
            Some(Network {
                active: 0,
                rates: None
            })
        );
        assert_eq!(sampler.observe(single(4000)).unwrap().rates, None);
        assert_eq!(
            sampler.observe(Some(reading(5000, 5000, &[(2, 0, 0), (2, 0, 0)]))),
            None
        );
        assert_eq!(sampler.observe(single(6000)).unwrap().rates, None);
    }

    #[test]
    fn switch_reset_resume_or_clock_discontinuity_require_fresh_counters() {
        let before = reading(1000, 1000, &[(1, 40, 80), (2, 100, 100)]);
        for now in [
            reading(2000, 2000, &[(1, 500, 500), (3, 500, 500)]),
            reading(2000, 2000, &[(1, 500, 500), (2, 99, 200)]),
            reading(2000, 2000, &[(1, 500, 75), (2, 200, 200)]),
            reading(2000, 1200, &[(1, 500, 500), (2, 200, 200)]),
            reading(1100, 1100, &[(1, 500, 500), (2, 200, 200)]),
            reading(21000, 21000, &[(1, 500, 500), (2, 200, 200)]),
            reading(0, 0, &[(1, 500, 500), (2, 200, 200)]),
            reading(2000, 2000, &[(1, 500, 500)]),
            reading(2000, 2000, &[(1, u64::MAX, 500), (2, u64::MAX, 200)]),
        ] {
            assert_eq!(rate(&before, &now), None);
        }
        let mut sampler = Sampler::default();
        sampler.observe(Some(before));
        let switched = reading(2000, 2000, &[(4, 10000, 6000)]);
        assert_eq!(sampler.observe(Some(switched)).unwrap().rates, None);
        let next = reading(3000, 3000, &[(4, 10400, 6700)]);
        assert_eq!(
            sampler.observe(Some(next)).unwrap().rates,
            Some(Rates {
                received: 400,
                sent: 700
            })
        );
    }
}
