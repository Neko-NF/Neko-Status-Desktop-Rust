//! App zoom is a preference, independent of monitor DPI and window placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(try_from = "u8")]
pub struct UiScale(u8);

// Keep the exact stops offered by the v1 settings control.
const STOPS: [u8; 8] = [75, 90, 100, 110, 125, 150, 175, 200];

impl TryFrom<u8> for UiScale {
    type Error = &'static str;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        STOPS
            .contains(&value)
            .then_some(Self(value))
            .ok_or("界面缩放比例无效")
    }
}

impl Default for UiScale {
    fn default() -> Self {
        Self(100)
    }
}

impl UiScale {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn percent(self) -> u8 {
        self.0
    }

    pub fn step(self, larger: bool) -> Option<Self> {
        let next = if larger {
            STOPS.iter().find(|&&v| v > self.0)
        } else {
            STOPS.iter().rfind(|&&v| v < self.0)
        };
        next.copied().map(Self)
    }

    // Leave at least one usable column and keyboard-accessible actions when
    // snapped. Keep the user's chosen stop for the next resize or monitor.
    pub fn fitted(self, width: f32, height: f32) -> u8 {
        let limit = (width / 320.).min(height / 300.) * 100.;
        self.0.min((limit as u8).max(STOPS[0]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_stops_are_reversible_and_never_wrap() {
        let small = UiScale::try_from(75).unwrap();
        assert_eq!(small.step(false), None);
        let mut value = small;
        for &stop in &STOPS[1..] {
            let next = value.step(true).unwrap();
            assert_eq!(next.step(false), Some(value));
            assert_eq!(next.percent(), stop);
            value = next;
        }
        assert_eq!(value.step(true), None);
        assert_eq!(value.fitted(960., 640.), 200);
        assert_eq!(value.fitted(344., 401.), 107);
        assert_eq!(value.fitted(320., 360.), 100);
        assert_eq!(value.fitted(1120., 720.), 200);
        assert_eq!(value.percent(), 200);
    }
}
