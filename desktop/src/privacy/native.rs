//! A single, post-validation observation. There is no timer, cache, file,
//! network client or UI in this module. Tests supply a fictional desktop.
use super::{
    AppMode, attachment::AppInfo, exclusion_key, manual::Frame, mosaic, shareable_title,
    valid_rule, valid_rules,
};
use zeroize::Zeroizing;

pub(super) mod picker;
#[cfg(windows)]
mod windows;

pub(super) struct Scope<'a> {
    pub(super) app: AppMode,
    pub(super) screen: bool,
    pub(super) retry: bool,
    pub(super) rules: &'a [String],
}

pub(super) struct Collection<T = mosaic::Protected> {
    pub(super) app: Result<AppInfo, Omitted>,
    pub(super) screen: Result<T, Omitted>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Omitted {
    Off,
    Retry,
    Locked,
    Excluded,
    UnknownOwner,
    Screen(ScreenBlock),
    Unavailable,
    NoCaption,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScreenBlock {
    OwnWindow,
    Excluded,
    Secondary,
    Changed,
    Unknown,
}

impl ScreenBlock {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::OwnWindow => "请先最小化 Neko",
            Self::Excluded => "主屏有已排除的应用",
            Self::Secondary => "请将当前窗口移到主屏",
            Self::Changed => "主屏或窗口已变化",
            Self::Unknown => "无法确认主屏窗口",
        }
    }
}

pub(super) struct Cancelled;

impl Scope<'_> {
    fn omit<T>(&self, why: Omitted) -> Collection<T> {
        Collection {
            app: Err(if self.app != AppMode::Off {
                why
            } else {
                Omitted::Off
            }),
            screen: Err(if self.screen { why } else { Omitted::Off }),
        }
    }
}

/// The caller must bind `current` to the same unexpired, uncancelled operation
/// and recheck the grant, desktop and legacy-client conflict at dispatch.
#[cfg(all(windows, not(test)))]
pub(super) fn collect(
    scope: Scope<'_>,
    current: impl Fn() -> bool,
    recheck: impl Fn() -> bool,
) -> Result<Collection, Cancelled> {
    if std::env::var_os("NEKO_NEXT_HOME").is_some()
        || std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab")
    {
        return Err(Cancelled);
    }
    let epoch = crate::desktop_guard::generation();
    collect_from(
        scope,
        &windows::Desktop,
        || current() && crate::desktop_guard::generation() == epoch,
        recheck,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    hwnd: isize,
    pid: u32,
    tid: u32,
}

enum Failure {
    Cancelled,
    Omit(Omitted),
}

type Attempt<T> = Result<T, Failure>;
const UNAVAILABLE: Failure = Failure::Omit(Omitted::Unavailable);
const WIDTH: usize = 96;
const HEIGHT: usize = 60;

mod screen_guard;
use screen_guard::Purpose;

trait Source {
    type Process;
    fn unlocked(&self) -> bool;
    fn foreground(&self) -> Option<Focus>;
    fn open(&self, pid: u32) -> Option<Self::Process>;
    fn path(&self, process: &Self::Process, buffer: &mut [u16]) -> Option<usize>;
    fn length(&self, focus: Focus) -> Option<usize>;
    fn text(&self, focus: Focus, buffer: &mut [u16]) -> Option<usize>;
    // Only a GDI failure may degrade to Ok(None). Loss of authorization or
    // changed context must propagate even if the original window returns.
    fn image(&self, check: impl Fn() -> Attempt<()>) -> Attempt<Option<mosaic::Protected>>;
}

fn collect_from(
    scope: Scope<'_>,
    source: &impl screen_guard::Inspect,
    current: impl Fn() -> bool,
    recheck: impl Fn() -> bool,
) -> Result<Collection, Cancelled> {
    if !current() {
        return Err(Cancelled);
    }
    if scope.app == AppMode::Off && !scope.screen {
        return Ok(scope.omit(Omitted::Off));
    }
    if scope.retry {
        return Ok(scope.omit(Omitted::Retry));
    }
    if !valid_rules(scope.rules) {
        return Ok(scope.omit(Omitted::Unavailable));
    }
    let result = observe(
        &scope,
        source,
        &current,
        &recheck,
        Purpose::Protected,
        |check| source.image(|| check().map(drop)),
    );
    if !current() {
        return Err(Cancelled);
    }
    match result {
        Err(Failure::Cancelled) => Err(Cancelled),
        Err(Failure::Omit(why)) => Ok(scope.omit(why)),
        Ok(items) => Ok(items),
    }
}

#[cfg(all(windows, not(test)))]
pub(super) fn manual(
    rules: &[String],
    epoch: u64,
    current: impl Fn() -> bool,
) -> Result<Frame, &'static str> {
    manual_from(&windows::Desktop, rules, &current, |check| {
        windows::clear(check, epoch, &current)
    })
}

fn manual_from(
    source: &impl screen_guard::Inspect,
    rules: &[String],
    current: impl Fn() -> bool,
    image: impl FnOnce(&dyn Fn() -> Attempt<[i32; 2]>) -> Attempt<Option<Frame>>,
) -> Result<Frame, &'static str> {
    if !valid_rules(rules) {
        return Err("请检查应用排除名单");
    }
    let scope = Scope {
        app: AppMode::Off,
        screen: true,
        retry: false,
        rules,
    };
    let result = observe(&scope, source, &current, &|| true, Purpose::Manual, image);
    if !current() {
        return Err("已取消截图");
    }
    match result.and_then(|items| items.screen.map_err(Failure::Omit)) {
        Ok(frame) => Ok(frame),
        Err(Failure::Cancelled) => Err("已取消截图"),
        Err(Failure::Omit(Omitted::Screen(reason))) => Err(reason.message()),
        Err(Failure::Omit(Omitted::Locked)) => Err("请解锁桌面后重试"),
        Err(Failure::Omit(Omitted::Excluded)) => Err(ScreenBlock::Excluded.message()),
        Err(Failure::Omit(Omitted::UnknownOwner)) => Err("无法识别窗口所属应用"),
        Err(Failure::Omit(_)) => Err("无法截取主屏，请保持窗口不变后重试"),
    }
}

fn observe<T>(
    scope: &Scope<'_>,
    source: &impl screen_guard::Inspect,
    current: impl Fn() -> bool,
    recheck: &dyn Fn() -> bool,
    purpose: Purpose,
    image: impl FnOnce(&dyn Fn() -> Attempt<[i32; 2]>) -> Attempt<Option<T>>,
) -> Attempt<Collection<T>> {
    // The input desktop and window owner checks can both block. If the
    // operation was revoked during either, do not start another observation.
    let foreground = || {
        if !current() {
            return Err(Failure::Cancelled);
        }
        if !source.unlocked() {
            return Err(Failure::Omit(Omitted::Locked));
        }
        if !current() {
            return Err(Failure::Cancelled);
        }
        let found = source.foreground().ok_or(UNAVAILABLE)?;
        current().then_some(found).ok_or(Failure::Cancelled)
    };
    let focus = foreground()?;
    if matches!(focus.hwnd, 0 | -1) || focus.tid == 0 || focus.pid == 0 {
        return Err(UNAVAILABLE);
    }
    if focus.pid == std::process::id() {
        let mut items = scope.omit(Omitted::Unavailable);
        if scope.screen {
            items.screen = Err(Omitted::Screen(ScreenBlock::OwnWindow));
        }
        return Ok(items);
    }
    let stable = || {
        (foreground()? == focus).then_some(()).ok_or(match purpose {
            Purpose::Manual => Failure::Omit(Omitted::Screen(ScreenBlock::Changed)),
            Purpose::Protected => UNAVAILABLE,
        })
    };
    let unknown = || match purpose {
        Purpose::Manual => Failure::Omit(Omitted::UnknownOwner),
        Purpose::Protected => UNAVAILABLE,
    };
    // The durable check can block. Run it at data boundaries, then
    // recheck focus before touching the window. Never do IPC for each
    // candidate HWND while enumerating the desktop.
    let authorized = || recheck().then_some(()).ok_or(Failure::Cancelled);
    let identify = || {
        authorized()?;
        stable()?;
        let process = source.open(focus.pid).ok_or_else(unknown)?;
        let mut path = Zeroizing::new(vec![u16::MAX; 2048]);
        authorized()?;
        stable()?;
        let units = source.path(&process, &mut path).ok_or_else(unknown)?;
        let name = executable(&path, units).ok_or_else(unknown)?;
        stable()?;
        Ok((name, process))
    };
    // Keep the original process object alive throughout. This also prevents
    // its PID being recycled in between our separate observations.
    let (name, _owner) = identify()?;
    let key = Zeroizing::new(exclusion_key(&name));
    if scope.rules.iter().any(|rule| exclusion_key(rule) == *key) {
        return Err(Failure::Omit(Omitted::Excluded));
    }

    // A UWP frame can display a different application's title. The host
    // basename cannot establish that the real app passed the exclusions.
    if (purpose == Purpose::Manual || !scope.rules.is_empty()) && hosted(&name) {
        return Err(Failure::Omit(Omitted::UnknownOwner));
    }
    let read = || {
        authorized()?;
        stable()?;
        let units = source.length(focus).ok_or(UNAVAILABLE)?;
        authorized()?;
        stable()?;
        if !(1..=191).contains(&units) {
            return Ok(Text::Skipped(units));
        }
        // Leave one extra unit beyond the terminator so a growing caption
        // cannot silently become a truncated, apparently stable observation.
        let mut buffer = Zeroizing::new(vec![u16::MAX; units + 2]);
        if source.text(focus, &mut buffer) != Some(units) {
            return Err(UNAVAILABLE);
        }
        stable()?;
        Ok(Text::Read(exact(&buffer, units).ok_or(UNAVAILABLE)?))
    };
    // Neither text nor length may be queried under a name-only grant.
    let caption = scope.app == AppMode::WithTitle;
    let first = caption.then(read).transpose()?;
    let screen = if scope.screen {
        stable()?;
        let picture = match screen_guard::capture(
            source,
            focus,
            scope.rules,
            &current,
            stable,
            purpose,
            |check| {
                image(&|| {
                    authorized()?;
                    let size = check()?;
                    // Enumerating windows and checking their owners can block.
                    // A different sign-in may have withdrawn permission since.
                    if purpose == Purpose::Protected {
                        authorized()?;
                        stable()?;
                    }
                    Ok(size)
                })
            },
        ) {
            Err(Failure::Omit(why @ Omitted::Screen(_))) => Err(why),
            result => result?.ok_or(Omitted::Unavailable),
        };
        if purpose == Purpose::Manual
            && let Err(why) = picture
        {
            return Err(Failure::Omit(why));
        }
        // Reopen and match the executable before another caption query.
        // A failed image still needs this check to keep an authorized title.
        if identify()?.0 != name || caption.then(read).transpose()? != first {
            return Err(UNAVAILABLE);
        }
        picture
    } else {
        Err(Omitted::Off)
    };
    // With no image to trigger the second observation, recheck the
    // executable here before releasing even just its basename.
    if scope.app == AppMode::Name && !scope.screen && identify()?.0 != name {
        return Err(UNAVAILABLE);
    }
    let app = match first {
        None if scope.app == AppMode::Name => Ok(AppInfo { name, title: None }),
        Some(Text::Read(title)) if shareable_title(&title) => Ok(AppInfo {
            name,
            title: Some(title),
        }),
        Some(_) => Err(Omitted::NoCaption),
        None => Err(Omitted::Off),
    };
    stable()?;
    Ok(Collection { app, screen })
}

#[derive(PartialEq)]
enum Text {
    Skipped(usize),
    Read(Zeroizing<String>),
}

fn hosted(name: &str) -> bool {
    name.eq_ignore_ascii_case("ApplicationFrameHost.exe")
}

fn exact(buffer: &[u16], units: usize) -> Option<Zeroizing<String>> {
    if units == 0 || buffer.get(units) != Some(&0) || buffer[..units].contains(&0) {
        return None;
    }
    // Reserve enough space for any valid sequence without reallocating.
    let mut text = Zeroizing::new(String::with_capacity(units * 3));
    for ch in char::decode_utf16(buffer[..units].iter().copied()) {
        text.push(ch.ok()?);
    }
    Some(text)
}

fn executable(buffer: &[u16], units: usize) -> Option<Zeroizing<String>> {
    let path = exact(buffer, units)?;
    let bytes = path.as_bytes();
    // Only absolute Win32 drive paths or conventional UNC server/share paths.
    // Device namespaces, alternate streams and ambiguous components fail closed.
    let tail = if bytes[0].is_ascii_alphabetic() && bytes.get(1..3) == Some(b":\\") {
        &path[3..]
    } else {
        let unc = path.strip_prefix(r"\\")?;
        if unc.split('\\').count() < 3 {
            return None;
        }
        unc
    };
    if tail
        .chars()
        .any(|c| c.is_control() || "/<>:\"|?*".contains(c))
        || tail
            .split('\\')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return None;
    }
    let name = tail.rsplit('\\').next()?;
    valid_rule(name).then(|| Zeroizing::new(name.to_owned()))
}

fn seal(pixels: &mut [u8]) -> Option<mosaic::Protected> {
    // In 32-bit BI_RGB the high byte is reserved, not transparency.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    mosaic::protect(WIDTH, HEIGHT, pixels)
}

#[cfg(test)]
mod tests;
