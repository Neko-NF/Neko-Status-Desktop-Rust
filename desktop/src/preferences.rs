//! Local preferences only. No identity, grants or sensor data.
use crate::palette::{Accent, PRESETS, Scheme};
use gpui_kit::WindowAppearance;
use std::path::PathBuf;
mod font;
mod notifications;
mod profile;
pub use font::UiFont;
pub use notifications::Notifications;
mod scale;
pub(crate) use profile::{
    Backup, Backups, FileCheck, FileProof, FileStatus, Recovered, Saving, SettingsSource,
};
pub use profile::{Profile, Revisions};
pub use scale::UiScale;

pub const REPORT_SECONDS: std::ops::RangeInclusive<u32> = 5..=3600;
pub const SCREENSHOT_SECONDS: std::ops::RangeInclusive<u32> = 10..=u32::MAX;

/// Frequency alone grants no access to the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotTiming {
    pub timed: bool,
    pub seconds: u32,
}

impl Default for ScreenshotTiming {
    fn default() -> Self {
        Self {
            timed: false,
            seconds: 60,
        }
    }
}

impl ScreenshotTiming {
    pub fn interval(self) -> Option<u32> {
        self.timed.then_some(self.seconds)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Night {
    pub start: u16,
    pub end: u16,
}

impl Default for Night {
    fn default() -> Self {
        Self {
            start: 18 * 60,
            end: 7 * 60,
        }
    }
}

impl Night {
    pub fn parse(start: &str, end: &str) -> Option<Self> {
        let minutes = |s: &str| {
            let (h, m) = s.split_once(':')?;
            if h.len() != 2
                || m.len() != 2
                || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        Some(Self {
            start: minutes(start)?,
            end: minutes(end)?,
        })
    }

    pub fn label(self) -> String {
        format!(
            "{:02}:{:02}–{:02}:{:02}",
            self.start / 60,
            self.start % 60,
            self.end / 60,
            self.end % 60
        )
    }

    fn active(self, minute: u16) -> bool {
        if self.start <= self.end {
            (self.start..self.end).contains(&minute)
        } else {
            minute >= self.start || minute < self.end
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    System,
    Light,
    Dark,
    Scheduled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAction {
    Ask,
    #[default]
    Tray,
    Exit,
}

impl CloseAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "每次询问",
            Self::Tray => "最小化到托盘",
            Self::Exit => "退出程序",
        }
    }

    fn is_tray(&self) -> bool {
        *self == Self::Tray
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Split,
    Workbench,
    Sidebar,
}

impl Layout {
    fn is_split(&self) -> bool {
        *self == Self::Split
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Split => "分栏",
            Self::Workbench => "工作台",
            Self::Sidebar => "侧边栏",
        }
    }
}

// Intentionally separate from Page. Adding a destination must never make
// its credentials, form contents or online requests restorable by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reopen {
    #[default]
    Off,
    Overview,
    System,
}

impl Reopen {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Overview => "开启 · 概览",
            Self::System => "开启 · 网络与系统信息",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preferences {
    pub layout: Layout,
    pub reopen: Reopen,
    pub notifications: Notifications,
    pub font: UiFont,
    pub scale: UiScale,
    pub close: CloseAction,
    pub screenshot: ScreenshotTiming,
    pub mode: Mode,
    pub night: Night,
    pub accent: Accent,
    // The last editable swatch may differ from the currently applied accent.
    pub swatch: Option<u32>,
    pub contrast: bool,
    pub still: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            layout: Layout::default(),
            reopen: Reopen::default(),
            notifications: Notifications::default(),
            font: UiFont::default(),
            scale: UiScale::default(),
            close: CloseAction::default(),
            screenshot: ScreenshotTiming::default(),
            mode: Mode::System,
            night: Night::default(),
            accent: Accent::Preset(0),
            swatch: None,
            contrast: false,
            still: false,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cleanup {
    pub ordinary: bool,
    pub history: bool,
    pub updates: bool,
    pub notices: bool,
}

impl Cleanup {
    pub(crate) fn apply(self, mut prefs: Preferences) -> Preferences {
        if self.ordinary {
            let defaults = Preferences::default();
            prefs.layout = defaults.layout;
            prefs.reopen = defaults.reopen;
            prefs.close = CloseAction::Ask;
            prefs.font = defaults.font;
            prefs.scale = defaults.scale;
            prefs.mode = defaults.mode;
            prefs.night = defaults.night;
            prefs.accent = defaults.accent;
            prefs.swatch = None;
        }
        if self.notices {
            prefs.notifications.enabled = false;
        }
        prefs
    }
}

fn directory() -> Option<PathBuf> {
    if std::env::var_os("NEKO_NEXT_HOME").is_some()
        || std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab")
    {
        return None;
    }
    // Linux runs synthetic observations. Only use a deliberately supplied state root.
    let key = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "XDG_STATE_HOME"
    };
    let base = PathBuf::from(std::env::var_os(key)?);
    if !base.is_absolute()
        || base
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(base.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            return None;
        }
    }
    Some(base.join("NekoStatusDesktopRust"))
}

impl Preferences {
    pub fn select_accent(&mut self, next: Accent) {
        if matches!(next, Accent::Custom(_)) {
            self.swatch = None;
        } else if let Accent::Custom(seed) = self.accent {
            self.swatch.get_or_insert(seed);
        }
        self.accent = next;
    }

    pub fn color_input(&self) -> String {
        let seed = self.swatch.or(match self.accent {
            Accent::Custom(rgb) => Some(rgb),
            _ => None,
        });
        seed.map_or_else(String::new, |rgb| format!("#{rgb:06X}"))
    }

    pub fn resolve(&self, appearance: WindowAppearance) -> Scheme {
        if self.contrast {
            return Scheme::Contrast;
        }
        let dark = match self.mode {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::Scheduled => time::OffsetDateTime::now_local()
                .map(|now| {
                    self.night
                        .active(u16::from(now.hour()) * 60 + u16::from(now.minute()))
                })
                .unwrap_or_else(|_| {
                    matches!(
                        appearance,
                        WindowAppearance::Dark | WindowAppearance::VibrantDark
                    )
                }),
            Mode::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        if dark { Scheme::Night } else { Scheme::Day }
    }

    /// One complete line. Preserve the chosen RGB, not its contrast-corrected derivative.
    fn encode(&self) -> Option<String> {
        let mut mode = match self.mode {
            Mode::System => "system",
            Mode::Light => "light",
            Mode::Dark => "dark",
            Mode::Scheduled => "scheduled",
        }
        .to_owned();
        if self.night.start >= 1440 || self.night.end >= 1440 {
            return None;
        }
        if self.night != Night::default() {
            mode.push('@');
            mode.push_str(&self.night.label());
        }
        let color = match self.accent {
            Accent::System => "windows".into(),
            Accent::Preset(index) if index < PRESETS.len() => index.to_string(),
            Accent::Custom(rgb) if rgb <= 0xffffff => format!("#{rgb:06x}"),
            _ => return None,
        };
        let slot = match self.swatch {
            None => String::new(),
            Some(rgb) if rgb <= 0xffffff => format!(" #{rgb:06x}"),
            _ => return None,
        };
        Some(format!(
            "{mode} {color} {} {}{slot}\n",
            self.contrast, self.still
        ))
    }

    fn parse(input: &str) -> Option<Self> {
        let mut fields = input.split_ascii_whitespace();
        let token = fields.next()?;
        let (key, night) = match token.split_once('@') {
            Some((key, label)) => {
                let (start, end) = label.split_once('–')?;
                (key, Night::parse(start, end)?)
            }
            None => (token, Night::default()),
        };
        let mode = match key {
            "system" => Mode::System,
            "light" => Mode::Light,
            "dark" => Mode::Dark,
            "scheduled" => Mode::Scheduled,
            _ => return None,
        };
        let value = fields.next()?;
        let accent = match value.strip_prefix('#') {
            None if value == "windows" => Accent::System,
            Some(hex) => Accent::Custom(u32::from_str_radix(hex, 16).ok()?),
            None => Accent::Preset(value.parse().ok()?),
        };
        let prefs = Self {
            layout: Layout::default(),
            reopen: Reopen::default(),
            notifications: Notifications::default(),
            font: UiFont::default(),
            scale: UiScale::default(),
            close: CloseAction::default(),
            screenshot: ScreenshotTiming::default(),
            mode,
            night,
            accent,
            contrast: fields.next()?.parse().ok()?,
            still: fields.next()?.parse().ok()?,
            swatch: match fields.next() {
                None => None,
                Some(slot) => Some(u32::from_str_radix(slot.strip_prefix('#')?, 16).ok()?),
            },
        };
        // Reject partial writes, appended data, extra fields and malformed RGBs.
        (prefs.encode()? == input).then_some(prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_presets_preserves_the_last_custom_or_imported_swatch() {
        let mut prefs = Preferences {
            accent: Accent::Custom(0x102030),
            swatch: Some(0xaabbcc),
            ..Preferences::default()
        };
        prefs.select_accent(Accent::System);
        let mut prefs = Preferences::parse(&prefs.encode().unwrap()).unwrap();
        assert_eq!(prefs.color_input(), "#AABBCC");
        prefs.select_accent(Accent::Custom(0x45cafe));
        prefs.select_accent(Accent::Preset(0));
        assert_eq!(
            Preferences::parse(&prefs.encode().unwrap())
                .unwrap()
                .color_input(),
            "#45CAFE"
        );
    }

    #[test]
    fn appearance_and_accent_round_trip_independently() {
        for mode in [Mode::System, Mode::Dark, Mode::Light, Mode::Scheduled] {
            for accent in [
                Accent::System,
                Accent::Preset(PRESETS.len() - 1),
                Accent::Custom(0x001aff),
            ] {
                let prefs = Preferences {
                    layout: Layout::default(),
                    reopen: Reopen::default(),
                    notifications: Notifications::default(),
                    font: UiFont::default(),
                    scale: UiScale::default(),
                    close: CloseAction::default(),
                    screenshot: ScreenshotTiming::default(),
                    mode,
                    night: Night::parse("21:11", "07:03").unwrap(),
                    accent,
                    swatch: None,
                    contrast: false,
                    still: true,
                };
                assert_eq!(Preferences::parse(&prefs.encode().unwrap()), Some(prefs));
            }
        }
    }

    #[test]
    fn local_theme_schedule_uses_inclusive_start_and_exclusive_end() {
        let night = Night::parse("19:30", "06:05").unwrap();
        assert!(night.active(19 * 60 + 30));
        assert!(night.active(0));
        assert!(!night.active(6 * 60 + 5));
        assert!(!night.active(19 * 60 + 29));
        assert!(!Night::parse("07:00", "07:00").unwrap().active(420));
        assert!(Night::parse("08:00", "09:00").unwrap().active(510));
        for bad in ["24:00", "8:1", "12:60", "16:0x", "20:00\n"] {
            assert!(Night::parse(bad, "06:00").is_none());
        }
    }

    #[test]
    fn malformed_or_truncated_preferences_are_discarded() {
        for record in [
            "system #abcdef true fals",
            "dark 1 false true\nextra",
            "dark #001 true false\n",
            "light 999 false false\n",
            "light #ffffff00 true true\n",
            "other 0 false false\n",
        ] {
            assert!(Preferences::parse(record).is_none());
        }
    }

    #[test]
    fn contrast_does_not_erase_mode() {
        let mut prefs = Preferences::default();
        assert!(matches!(
            prefs.resolve(WindowAppearance::VibrantDark),
            Scheme::Night
        ));
        assert!(matches!(
            prefs.resolve(WindowAppearance::Light),
            Scheme::Day
        ));
        prefs.mode = Mode::Light;
        prefs.contrast = true;
        assert!(matches!(
            prefs.resolve(WindowAppearance::Dark),
            Scheme::Contrast
        ));
        prefs.contrast = false;
        assert!(matches!(prefs.resolve(WindowAppearance::Dark), Scheme::Day));
    }
}
