//! One short-lived worker per explicit request. The caller owns cancellation,
//! restoration of its original window and presentation of the resulting frame.
use super::{Frame, desktop_guard};

#[cfg(any(windows, test))]
mod wait;
#[cfg(all(windows, not(test)))]
mod windows;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Method {
    Delay,
    Shortcut,
}

const CANCELLED: &str = "已取消截图";

/// Keep the same input-desktop and DWM visibility requirements after capture.
/// A virtual desktop can hide this window without clearing WS_VISIBLE.
pub(crate) fn preview_allowed(window: desktop_guard::Foreground) -> bool {
    #[cfg(all(windows, not(test)))]
    if !windows::on_preview_desktop(window.handle()) {
        return false;
    }
    window.valid()
}

/// Run on a fresh dedicated thread, never on the UI thread or a worker pool.
/// The initial click and operation lifetime must still match. Minimization
/// during this operation is expected and does not itself revoke the request.
pub(crate) fn run(
    method: Method,
    hwnd: isize,
    rules: &[String],
    epoch: u64,
    current: impl Fn() -> bool,
    rules_current: impl Fn() -> bool,
) -> Result<Frame, &'static str> {
    let live = || current() && epoch == desktop_guard::generation();
    if matches!(hwnd, 0 | -1) || !live() {
        return Err(CANCELLED);
    }
    if !crate::privacy::valid_rules(rules) {
        return Err("请检查应用排除名单");
    }
    #[cfg(all(windows, not(test)))]
    if std::env::var_os("NEKO_NEXT_HOME").is_none()
        && !std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab")
        && desktop_guard::monitor_ready()
    {
        return windows::run(
            method,
            hwnd,
            rules,
            epoch,
            || live() && !desktop_guard::closing(),
            rules_current,
        );
    }
    let _ = (method, rules_current);
    Err("当前无法截图")
}

/// Called by the UI thread for its original, still-owned window. A true
/// result only means no restoration is needed or a request was posted.
/// Recheck actual presentation and foreground before displaying any pixels.
pub(crate) fn restore(hwnd: isize, epoch: u64) -> bool {
    if matches!(hwnd, 0 | -1) || desktop_guard::generation() != epoch {
        return false;
    }
    #[cfg(all(windows, not(test)))]
    {
        windows::restore(hwnd, epoch)
    }
    #[cfg(any(not(windows), test))]
    false
}
