//! A missed presentation, suspended desktop or jumping clock cancels the
//! countdown instead of catching up and starting out of sight.
use std::time::{Duration, Instant, SystemTime};

const DELAY: Duration = Duration::from_secs(15);
const MAX_GAP: Duration = Duration::from_secs(2);
const TOLERANCE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct Sample {
    steady: Instant,
    wall: SystemTime,
}

impl Sample {
    fn now() -> Self {
        Self {
            steady: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn since(self, start: Self) -> Option<(Duration, Duration)> {
        let steady = self.steady.checked_duration_since(start.steady)?;
        let wall = self.wall.duration_since(start.wall).ok()?;
        (steady.abs_diff(wall) <= TOLERANCE).then_some((steady.min(wall), steady.max(wall)))
    }
}

pub struct Countdown {
    start: Sample,
    last: Option<Sample>,
    finished: bool,
}

impl Countdown {
    /// Only construct after the first visible, cancellable frame.
    pub fn new() -> Self {
        let start = Sample::now();
        Self {
            start,
            last: Some(start),
            finished: false,
        }
    }

    /// None means cancelled. Some(0) can be observed once and only once.
    /// Recheck storage, the desktop and the device before creating a grant.
    pub fn tick(&mut self, visible_and_current: bool) -> Option<u32> {
        self.advance(Sample::now(), visible_and_current)
    }

    // Keep observing from the exact zero tick. WinCred has its own
    // deadline, but a missed frame or clock jump still cancels the reply.
    pub fn confirming(&mut self) -> bool {
        self.check_reply(Sample::now())
    }

    fn check_reply(&mut self, now: Sample) -> bool {
        self.finished && self.observe(now).is_some()
    }

    fn observe(&mut self, now: Sample) -> Option<Duration> {
        let previous = self.last.take()?;
        if now.since(previous)?.1 > MAX_GAP {
            return None;
        }
        let elapsed = now.since(self.start)?.0;
        self.last = Some(now);
        Some(elapsed)
    }

    fn advance(&mut self, now: Sample, visible_and_current: bool) -> Option<u32> {
        if !visible_and_current {
            self.last = None;
        }
        if self.finished {
            return None;
        }
        let elapsed = self.observe(now)?;
        if elapsed >= DELAY {
            self.finished = true;
            return Some(0);
        }
        Some((DELAY.as_secs() - elapsed.as_secs()) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Sample, steady: u64, wall: u64) -> Sample {
        Sample {
            steady: start.steady + Duration::from_millis(steady),
            wall: start.wall + Duration::from_millis(wall),
        }
    }

    #[test]
    fn requires_fifteen_visible_seconds_on_both_clocks_and_fires_once() {
        let mut timer = Countdown::new();
        for s in 0..=14 {
            assert_eq!(
                timer.advance(at(timer.start, s * 1000, s * 1000), true),
                Some(15 - s as u32)
            );
        }
        assert_eq!(
            timer.advance(at(timer.start, 15_010, 14_990), true),
            Some(1)
        );
        assert_eq!(
            timer.advance(at(timer.start, 15_025, 15_005), true),
            Some(0)
        );
        assert_eq!(timer.advance(at(timer.start, 15_200, 15_200), true), None);
    }

    #[test]
    fn delayed_confirmation_stays_continuous_from_zero_and_cannot_restart() {
        for (steady, wall) in [
            (17_001, 17_001),
            (15_250, 15_800),
            (15_800, 15_250),
            (15_100, 14_999),
        ] {
            let mut timer = Countdown::new();
            assert!(!timer.check_reply(timer.start));
            for s in 1..=15 {
                let t = s * 1000;
                assert_eq!(
                    timer.advance(at(timer.start, t, t), true),
                    Some(15 - s as u32)
                );
            }
            let mut waiting = Countdown { ..timer };
            assert!(!waiting.check_reply(at(waiting.start, steady, wall)));
            assert!(!waiting.check_reply(at(waiting.start, 16_000, 16_000)));
            for s in 16..=22 {
                assert!(timer.check_reply(at(timer.start, s * 1000, s * 1000)));
            }
            assert_eq!(timer.advance(at(timer.start, 22_100, 22_100), true), None);
        }
    }

    #[test]
    fn no_catch_up_after_blur_delay_or_clock_jumps() {
        for (steady, wall, visible) in [
            (1500, 1500, false),
            (3001, 3001, true),
            (1000, 999, true),
            (999, 1000, true),
            (2000, 2501, true),
            (17000, 17000, true),
        ] {
            let mut timer = Countdown::new();
            assert_eq!(timer.advance(at(timer.start, 1000, 1000), true), Some(14));
            assert_eq!(timer.advance(at(timer.start, steady, wall), visible), None);
            assert_eq!(timer.advance(at(timer.start, 2000, 2000), true), None);
        }
    }

    #[test]
    fn cancellation_at_the_last_tick_also_wins() {
        let mut timer = Countdown::new();
        for s in 1..15 {
            assert!(
                timer
                    .advance(at(timer.start, s * 1000, s * 1000), true)
                    .is_some()
            );
        }
        assert_eq!(timer.advance(at(timer.start, 15_000, 15_000), false), None);
        assert_eq!(timer.tick(true), None);
    }
}
