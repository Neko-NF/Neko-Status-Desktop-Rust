use super::Preferences;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    Theme,
    Display,
    Window,
    Reporting,
    Screenshots,
    Notifications,
}

type Settings = (Preferences, u32);

impl Group {
    fn keep(self, (prefs, interval): &mut Settings, (local, seconds): Settings) {
        match self {
            Self::Theme => {
                prefs.mode = local.mode;
                prefs.night = local.night;
                prefs.accent = local.accent;
                prefs.swatch = local.swatch;
            }
            Self::Display => {
                prefs.font = local.font;
                prefs.scale = local.scale;
                prefs.still = local.still;
            }
            Self::Window => {
                prefs.close = local.close;
                prefs.reopen = local.reopen;
            }
            Self::Reporting => *interval = seconds,
            Self::Screenshots => prefs.screenshot = local.screenshot,
            Self::Notifications => prefs.notifications = local.notifications,
        }
    }

    pub(crate) fn differs(self, current: Settings, next: Settings) -> bool {
        let mut kept = next;
        self.keep(&mut kept, current);
        kept != next
    }
}

// Keep choices separate from the original preview. Its complete contents
// participate in the source comparison even if only one group was chosen.
#[derive(Default)]
pub(crate) struct Selection {
    omitted: Vec<Group>,
    pub approve_notifications: bool,
}

impl Selection {
    pub(crate) fn includes(&self, group: Group) -> bool {
        !self.omitted.contains(&group)
    }

    pub(crate) fn select(&mut self, group: Group, include: bool) {
        self.omitted.retain(|&item| item != group);
        if !include {
            self.omitted.push(group);
            if group == Group::Notifications {
                self.approve_notifications = false;
            }
        }
    }

    pub(crate) fn apply(&self, current: Settings, mut next: Settings) -> Settings {
        next.0.notifications = next
            .0
            .notifications
            .reviewed(current.0.notifications, self.approve_notifications);
        for &group in &self.omitted {
            group.keep(&mut next, current);
        }
        next
    }
}
