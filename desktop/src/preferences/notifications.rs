#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Notifications {
    pub enabled: bool,
    pub quiet: bool,
}

impl Notifications {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn allowed(self) -> bool {
        self.enabled && !self.quiet
    }

    // Old releases enabled notifications by default and overwrote this choice
    // when toggling Windows Focus Assist. Ask before arming even a muted switch.
    pub fn reviewed(self, current: Self, approved: bool) -> Self {
        if approved || !self.enabled {
            self
        } else {
            Self {
                enabled: current.enabled,
                quiet: current.quiet || self.quiet,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unapproved_import_and_rollback_can_only_reduce_notifications() {
        for old in 0..4 {
            let settings = |bits: u8| Notifications {
                enabled: bits & 1 != 0,
                quiet: bits & 2 != 0,
            };
            let prior = settings(old);
            for new in 0..4 {
                let candidate = settings(new);
                let applied = candidate.reviewed(prior, false);
                assert!(!applied.allowed() || prior.allowed());
                assert!(!applied.enabled || prior.enabled);
                assert!(!candidate.quiet || applied.quiet);
                assert!(!applied.enabled || candidate.enabled);
                assert_eq!(candidate.reviewed(prior, true), candidate);
            }
        }
    }
}
