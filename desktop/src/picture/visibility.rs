//! A clipped image cannot earn viewing time. Once the complete preview has
//! been shown, the user may scroll to the controls without losing that fact.
use gpui_kit::gpui::{Bounds, Pixels, px};
use std::time::{Duration, Instant};

const DWELL: Duration = Duration::from_millis(850);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Visibility {
    #[default]
    Waiting,
    Clipped,
    Obscured,
    ScreenUnavailable,
    Timing {
        since: Instant,
        checked: Instant,
    },
    Reviewed,
    Failed,
}

impl Visibility {
    pub(super) fn paint(self, full: bool) -> Self {
        match self {
            Self::Failed | Self::Reviewed => self,
            _ if !full => Self::Clipped,
            Self::Clipped => Self::Waiting,
            _ => self,
        }
    }

    pub(super) fn observe(self, unobstructed: bool, now: Instant) -> Self {
        let since = match self {
            Self::Failed | Self::Reviewed | Self::Clipped => return self,
            _ if !unobstructed => return Self::Obscured,
            // A stalled event loop is not evidence that the image stayed visible.
            Self::Timing { since, checked }
                if now.saturating_duration_since(checked) <= Duration::from_millis(400) =>
            {
                since
            }
            _ => now,
        };
        if now.saturating_duration_since(since) >= DWELL {
            Self::Reviewed
        } else {
            Self::Timing {
                since,
                checked: now,
            }
        }
    }
}

pub(crate) fn action_visible(action: Bounds<Pixels>, viewport: Bounds<Pixels>) -> bool {
    action.size.width > px(0.)
        && action.size.height > px(0.)
        && action.left() >= viewport.left()
        && action.top() >= viewport.top()
        && action.right() <= viewport.right()
        && action.bottom() <= viewport.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_click_requires_the_whole_button_in_the_viewport() {
        use gpui_kit::gpui::{point, size};
        let viewport = Bounds::new(point(px(0.), px(50.)), size(px(344.), px(351.)));
        let action = |y| Bounds::new(point(px(30.), px(y)), size(px(112.), px(36.)));
        assert!(action_visible(action(365.), viewport));
        for y in [49., 366., 470.] {
            assert!(!action_visible(action(y), viewport));
        }
        assert!(!action_visible(Bounds::default(), viewport));
    }

    #[test]
    fn require_the_whole_preview_throughout_the_wait() {
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        let timed = |v: Visibility, base: u64| {
            [0, 300, 600, 849]
                .into_iter()
                .fold(v, |v, ms| v.observe(true, later(base + ms)))
        };
        let first = timed(Visibility::Waiting.paint(true), 0);
        assert_ne!(first, Visibility::Reviewed);
        assert_eq!(first.observe(true, later(850)), Visibility::Reviewed);
        let clipped = first.paint(false);
        assert_eq!(clipped.observe(true, later(1000)), Visibility::Clipped);
        let blocked = first.observe(false, later(850));
        assert_eq!(blocked, Visibility::Obscured);
        for initial in [
            clipped.paint(true),
            blocked,
            Visibility::ScreenUnavailable,
            first,
        ] {
            // Also restart after a large gap without an observation.
            let next = timed(initial, 5000);
            assert_ne!(next, Visibility::Reviewed);
            assert_eq!(next.observe(true, later(5850)), Visibility::Reviewed);
        }
    }

    #[test]
    fn scrolling_after_review_is_allowed_but_paint_errors_are_terminal() {
        for initial in [Visibility::Reviewed, Visibility::Failed] {
            for full in [true, false] {
                assert_eq!(initial.paint(full).observe(full, Instant::now()), initial);
            }
        }
    }
}
