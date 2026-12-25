use super::{CANCELLED, Frame, Method};
use std::{cell::Cell, time::Duration};

const MINIMIZE: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_millis(200);
const DELAY: Duration = Duration::from_secs(3);
const SHORTCUT: Duration = Duration::from_secs(15);
const CAPTURE_LIMIT: Duration = Duration::from_secs(3);
pub(super) const MAX_GAP: Duration = Duration::from_millis(200);

pub(super) const CHANGED: &str = "主屏或窗口已变化";
pub(super) const LATE: &str = "截图已超时，请重试";

pub(super) fn elapsed(monotonic: Duration, wall: Duration) -> Result<Duration, &'static str> {
    if monotonic.abs_diff(wall) > MAX_GAP {
        return Err(LATE);
    }
    Ok(monotonic)
}

/// Target equality includes the foreground event counter. A brief switch
/// away and back between adjacent polls must invalidate a running countdown.
pub(super) struct Wait<T> {
    method: Method,
    previous: Duration,
    minimized: bool,
    candidate: Option<(T, Duration)>,
}

impl<T: Copy + Eq> Wait<T> {
    pub(super) fn new(method: Method) -> Self {
        Self {
            method,
            previous: Duration::ZERO,
            minimized: false,
            candidate: None,
        }
    }

    pub(super) fn tick(
        &mut self,
        now: Duration,
        minimized: bool,
        target: Option<T>,
        press_age: Option<Duration>,
    ) -> Result<Option<T>, &'static str> {
        let last = std::mem::replace(&mut self.previous, now);
        if now.checked_sub(last).is_none_or(|gap| gap > MAX_GAP) {
            return Err(LATE);
        }
        if !self.minimized && now >= MINIMIZE {
            return Err("未能最小化 Neko，请重试");
        }
        if !minimized {
            if self.minimized || press_age.is_some() {
                return Err(CANCELLED);
            }
            return Ok(None);
        }
        self.minimized = true;
        let (same, stable) = match self.candidate {
            Some((before, since)) => (target == Some(before), now - since),
            None => (false, Duration::ZERO),
        };
        // Minimize animations may activate several windows in quick
        // succession. Only tolerate this before the first stable target.
        if !same {
            self.candidate = target.map(|window| (window, now));
        }
        match self.method {
            Method::Delay => {
                if press_age.is_some() {
                    return Err(CANCELLED);
                }
                if !same && stable >= SETTLE {
                    return Err(CHANGED);
                }
                if now >= MINIMIZE && (!same || stable < SETTLE) {
                    return Err("请在主屏打开要截图的窗口");
                }
                if same && stable >= DELAY {
                    return Ok(target);
                }
            }
            Method::Shortcut => {
                if now >= SHORTCUT {
                    return Err("15 秒内未收到快捷键，已取消截图");
                }
                if let Some(age) = press_age {
                    if !same || age > MAX_GAP || stable < SETTLE + age {
                        return Err("请等窗口稳定后再按快捷键");
                    }
                    return Ok(target);
                }
            }
        }
        Ok(None)
    }
}

/// Once a guard fails the same operation can never become eligible again.
pub(super) fn take<T: Eq>(
    selected: T,
    fired: Duration,
    status: impl Fn() -> Result<(Duration, Option<T>), &'static str>,
    capture: impl FnOnce(&dyn Fn() -> bool) -> Result<Frame, &'static str>,
) -> Result<Frame, &'static str> {
    let last = Cell::new(fired);
    let check = || {
        let (now, target) = status()?;
        if now
            .checked_sub(last.replace(now))
            .is_none_or(|gap| gap > MAX_GAP)
            || now - fired >= CAPTURE_LIMIT
        {
            return Err(LATE);
        }
        if target.as_ref() != Some(&selected) {
            return Err(CHANGED);
        }
        Ok(())
    };
    check()?;
    let blocked = Cell::new(None);
    let frame = capture(&|| {
        if blocked.get().is_none() {
            blocked.set(check().err());
        }
        blocked.get().is_none()
    });
    if let Some(why) = blocked.get() {
        return Err(why);
    }
    check()?;
    frame
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
