//! Screen-only eligibility checks around the two sides of the GDI copy.
use super::{
    Attempt, Failure, Focus, Omitted, ScreenBlock, Source, UNAVAILABLE, Zeroizing, exclusion_key,
    executable, mosaic,
};
use std::cell::Cell;

#[cfg(all(windows, not(test)))]
mod windows;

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

fn identifiable(name: &str) -> Attempt<()> {
    // The owner of a UWP frame may be unrelated to the hosted application.
    if name.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
        return Err(block(ScreenBlock::Unknown));
    }
    Ok(())
}

impl Layout {
    fn primary(mut self, focus: Focus) -> Attempt<Self> {
        let [width, height] = self.size;
        self.windows.retain(|&(_, [left, top, right, bottom])| {
            left < width && top < height && right > 0 && bottom > 0
        });
        if !self.windows.iter().any(|(owner, _)| *owner == focus) {
            return Err(UNAVAILABLE);
        }
        if self
            .windows
            .iter()
            .any(|(owner, _)| owner.pid == std::process::id())
        {
            return Err(block(ScreenBlock::OwnWindow));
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
        if rules.is_empty() {
            return Ok(owners);
        }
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
            identifiable(&name)?;
            owners.push((pid, process));
        }
        Ok(owners)
    }
}

pub(super) fn capture(
    source: &impl Inspect,
    focus: Focus,
    name: &str,
    rules: &[String],
    current: &dyn Fn() -> bool,
    stable: impl Fn() -> Attempt<()>,
) -> Attempt<Option<mosaic::Protected>> {
    if !rules.is_empty() {
        identifiable(name)?;
    }
    let inspect = || {
        let observed = source.layout(focus, current);
        stable()?;
        observed.map_err(block)?.primary(focus)
    };
    let before = Cell::new(None);
    let matched = Cell::new(false);
    let image = source.image(|| {
        stable()?;
        if matched.get() {
            return Ok(());
        }
        let layout = inspect()?;
        if let Some((expected, _owners)) = before.take() {
            if layout != expected {
                return Err(block(ScreenBlock::Changed));
            }
            matched.set(true);
        } else {
            let owners = layout.check_rules(source, focus, rules, &stable)?;
            // Resolving additional process names can block. Recheck handles,
            // geometry and the display before the copy, keeping PIDs pinned.
            if !owners.is_empty() && inspect()? != layout {
                return Err(block(ScreenBlock::Changed));
            }
            before.set(Some((layout, owners)));
        }
        Ok(())
    })?;
    if image.is_some() && !matched.get() {
        return Err(UNAVAILABLE);
    }
    Ok(image)
}
