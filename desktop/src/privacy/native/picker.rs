//! Return validated executable basenames only. The picker has no caption,
//! icon or screen access and never changes the user's exclusion rules.
use super::{Focus, Source, exclusion_key, executable};
use crate::privacy::{PickerError, RunningApps};
use zeroize::Zeroizing;

#[cfg(all(windows, not(test)))]
pub(crate) mod point;
#[cfg(all(windows, not(test)))]
mod windows;
#[cfg(all(windows, not(test)))]
pub(in crate::privacy) use windows::list;

const MAX_APPS: usize = 64;

pub(super) fn selected(
    source: &impl Source,
    expected: Focus,
    owner: impl Fn(isize) -> Option<Focus>,
    current: impl Fn() -> bool,
) -> Option<Zeroizing<String>> {
    let mut result = names(
        source,
        &[expected.hwnd],
        false,
        |hwnd| owner(hwnd).filter(|focus| *focus == expected),
        current,
    )
    .ok()?;
    let name = Zeroizing::new(result.names.pop()?);
    (!super::hosted(&name)).then_some(name)
}

pub(super) fn names(
    source: &impl Source,
    windows: &[isize],
    mut limited: bool,
    owner: impl Fn(isize) -> Option<Focus>,
    current: impl Fn() -> bool,
) -> Result<RunningApps, PickerError> {
    let check = || current().then_some(()).ok_or(PickerError::Cancelled);
    let mut names: Vec<(Zeroizing<String>, Zeroizing<String>)> = Vec::new();
    for &hwnd in windows {
        check()?;
        let Some(focus) = owner(hwnd) else {
            continue;
        };
        if focus.pid == 0 || focus.tid == 0 || focus.pid == std::process::id() {
            continue;
        }
        check()?;
        let Some(process) = source.open(focus.pid) else {
            continue;
        };
        // Pin the owner while resolving the basename. A reused, cloaked or
        // disappearing window cannot make another process eligible.
        check()?;
        if owner(hwnd) != Some(focus) {
            continue;
        }
        check()?;
        let mut path = Zeroizing::new(vec![u16::MAX; 2048]);
        let Some(units) = source.path(&process, &mut path) else {
            continue;
        };
        let Some(name) = executable(&path, units) else {
            continue;
        };
        drop(path);
        check()?;
        if owner(hwnd) != Some(focus) {
            continue;
        }
        let key = Zeroizing::new(exclusion_key(&name));
        let Err(index) = names.binary_search_by(|(known, _)| known.cmp(&key)) else {
            continue;
        };
        if names.len() == MAX_APPS {
            limited = true;
            break;
        }
        names.insert(index, (key, name));
    }
    check()?;
    Ok(RunningApps {
        names: names
            .into_iter()
            .map(|(_, mut name)| std::mem::take(&mut *name))
            .collect(),
        limited,
    })
}
