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
    Timing(Instant),
    Reviewed,
    Failed,
}

impl Visibility {
    pub(super) fn paint(self, full: bool, now: Instant) -> Self {
        match self {
            Self::Failed | Self::Reviewed => self,
            _ if !full => Self::Clipped,
            Self::Waiting | Self::Clipped => Self::Timing(now),
            Self::Timing(_) => self,
        }
    }

    pub(super) fn elapsed(self, now: Instant) -> bool {
        matches!(self, Self::Timing(since) if now.saturating_duration_since(since) >= DWELL)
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
    fn a_clipped_frame_restarts_the_entire_wait() {
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        let first = Visibility::Waiting.paint(true, t).paint(true, later(600));
        assert!(!first.elapsed(later(849)));
        assert!(first.elapsed(later(850)));
        let clipped = first.paint(false, later(849));
        assert!(!clipped.elapsed(later(5000)));
        let again = clipped.paint(true, later(5001));
        assert!(!again.elapsed(later(5850)));
        assert!(again.elapsed(later(5851)));
    }

    #[test]
    fn scrolling_after_review_is_allowed_but_paint_errors_are_terminal() {
        let t = Instant::now();
        assert_eq!(Visibility::Reviewed.paint(false, t), Visibility::Reviewed);
        for full in [true, false] {
            assert_eq!(Visibility::Failed.paint(full, t), Visibility::Failed);
            assert!(!Visibility::Failed.elapsed(t));
        }
    }
}
