//! Screen-only eligibility checks around the two sides of the GDI copy.
use super::{
    Attempt, Failure, Focus, Omitted, ScreenBlock, Source, UNAVAILABLE, Zeroizing, exclusion_key,
    executable,
};
use std::cell::Cell;

#[cfg(all(windows, not(test)))]
mod windows;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Protected,
    Manual,
}

#[derive(PartialEq)]
pub(super) struct Layout {
    pub monitor: isize,
    pub device: [u16; 32],
    pub size: [i32; 2],
    pub windows: Vec<(Focus, [i32; 4])>,
}

pub(super) trait Inspect: Source {
    fn layout(&self, focus: Focus, current: &dyn Fn() -> bool) -> Result<Layout, ScreenBlock>;
}

fn block(why: ScreenBlock) -> Failure {
    Failure::Omit(Omitted::Screen(why))
}

impl Layout {
    fn primary(mut self, focus: Focus, purpose: Purpose, after_copy: bool) -> Attempt<Self> {
        let [width, height] = self.size;
        self.windows.retain(|&(_, [left, top, right, bottom])| {
            left < width && top < height && right > 0 && bottom > 0
        });
        let (_, [left, top, right, bottom]) = self
            .windows
            .iter()
            .find(|(owner, _)| *owner == focus)
            .ok_or(UNAVAILABLE)?;
        if purpose == Purpose::Manual
            && (*left < 0 || *top < 0 || *right > width || *bottom > height)
        {
            return Err(block(ScreenBlock::Secondary));
        }
        if self
            .windows
            .iter()
            .any(|(owner, _)| owner.pid == std::process::id())
        {
            // An already visible Neko window means we never started the
            // copy. If it appeared after the copy the interval must count.
            return Err(block(if after_copy {
                ScreenBlock::Changed
            } else {
                ScreenBlock::OwnWindow
            }));
        }
        Ok(self)
    }

    fn check_rules<S: Inspect>(
        &self,
        source: &S,
        focus: Focus,
        rules: &[String],
        stable: &impl Fn() -> Attempt<()>,
    ) -> Attempt<Vec<(u32, S::Process)>> {
        let mut owners = Vec::new();
        let keys: Vec<_> = rules
            .iter()
            .map(|s| Zeroizing::new(exclusion_key(s)))
            .collect();
        for (owner, _) in &self.windows {
            let pid = owner.pid;
            // The caller already pinned and checked the foreground owner.
            if pid == focus.pid || owners.iter().any(|(id, _)| *id == pid) {
                continue;
            }
            stable()?;
            let process = source.open(pid);
            stable()?;
            let process = process.ok_or(block(ScreenBlock::Unknown))?;
            let mut path = Zeroizing::new(vec![u16::MAX; 2048]);
            let units = source.path(&process, &mut path);
            stable()?;
            let name = units
                .and_then(|n| executable(&path, n))
                .ok_or(block(ScreenBlock::Unknown))?;
            let key = Zeroizing::new(exclusion_key(&name));
            if keys.contains(&key) {
                return Err(block(ScreenBlock::Excluded));
            }
            if super::hosted(&name) {
                return Err(block(ScreenBlock::Unknown));
            }
            owners.push((pid, process));
        }
        Ok(owners)
    }
}

pub(super) fn capture<T>(
    source: &impl Inspect,
    focus: Focus,
    rules: &[String],
    current: &dyn Fn() -> bool,
    stable: impl Fn() -> Attempt<()>,
    purpose: Purpose,
    image: impl FnOnce(&dyn Fn() -> Attempt<[i32; 2]>) -> Attempt<Option<T>>,
) -> Attempt<Option<T>> {
    let inspect = |after_copy| {
        let observed = source.layout(focus, current);
        stable()?;
        observed.map_err(block)?.primary(focus, purpose, after_copy)
    };
    let before = Cell::new(None);
    let matched = Cell::new(None);
    let image = image(&|| {
        stable()?;
        if purpose == Purpose::Protected
            && let Some(size) = matched.get()
        {
            return Ok(size);
        }
        let previous = before.take();
        let layout = inspect(previous.is_some())?;
        let size = layout.size;
        if let Some((expected, owners)) = previous {
            if layout != expected {
                return Err(block(ScreenBlock::Changed));
            }
            matched.set(Some(size));
            if purpose == Purpose::Manual {
                // Keep PIDs pinned and verify again after the longer PNG encode.
                before.set(Some((expected, owners)));
            }
        } else {
            let owners = if purpose == Purpose::Manual || !rules.is_empty() {
                layout.check_rules(source, focus, rules, &stable)?
            } else {
                Vec::new()
            };
            // Resolving additional process names can block. Recheck handles,
            // geometry and the display before the copy, keeping PIDs pinned.
            if !owners.is_empty() && inspect(false)? != layout {
                return Err(block(ScreenBlock::Changed));
            }
            before.set(Some((layout, owners)));
        }
        Ok(size)
    })?;
    if image.is_some() && matched.get().is_none() {
        return Err(UNAVAILABLE);
    }
    Ok(image)
}
