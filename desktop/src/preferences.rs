//! Local appearance preferences only. Pairing, sharing and sensor data have no
//! representation here. The caller can use defaults without touching the disk.
use crate::palette::{Accent, PRESETS, Scheme};
use gpui_kit::WindowAppearance;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preferences {
    pub mode: Mode,
    pub accent: Accent,
    pub contrast: bool,
    pub still: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: Mode::System,
            accent: Accent::Preset(0),
            contrast: false,
            still: false,
        }
    }
}

fn path() -> Option<PathBuf> {
    if std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab") {
        return None;
    }
    // Linux runs synthetic observations. Only use a deliberately supplied state root.
    let key = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "XDG_STATE_HOME"
    };
    let base = PathBuf::from(std::env::var_os(key)?);
    base.is_absolute()
        .then(|| base.join("NekoStatusDesktopRust/appearance-v1"))
}

impl Preferences {
    pub fn resolve(&self, appearance: WindowAppearance) -> Scheme {
        if self.contrast {
            return Scheme::Contrast;
        }
        let dark = match self.mode {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        if dark { Scheme::Night } else { Scheme::Day }
    }

    pub fn load() -> Self {
        path()
            .and_then(|path| {
                if !path.symlink_metadata().ok()?.is_file() {
                    return None;
                }
                let mut input = String::new();
                File::open(path)
                    .ok()?
                    .take(64)
                    .read_to_string(&mut input)
                    .ok()?;
                Self::parse(&input)
            })
            .unwrap_or_default()
    }

    /// One complete line. Preserve the chosen RGB, not its contrast-corrected derivative.
    fn encode(&self) -> Option<String> {
        let mode = match self.mode {
            Mode::System => "system",
            Mode::Light => "light",
            Mode::Dark => "dark",
        };
        let color = match self.accent {
            Accent::System => "windows".into(),
            Accent::Preset(index) if index < PRESETS.len() => index.to_string(),
            Accent::Custom(rgb) if rgb <= 0xffffff => format!("#{rgb:06x}"),
            _ => return None,
        };
        Some(format!("{mode} {color} {} {}\n", self.contrast, self.still))
    }

    fn parse(input: &str) -> Option<Self> {
        let mut fields = input.split_ascii_whitespace();
        let mode = match fields.next()? {
            "system" => Mode::System,
            "light" => Mode::Light,
            "dark" => Mode::Dark,
            _ => return None,
        };
        let value = fields.next()?;
        let accent = match value.strip_prefix('#') {
            None if value == "windows" => Accent::System,
            Some(hex) => Accent::Custom(u32::from_str_radix(hex, 16).ok()?),
            None => Accent::Preset(value.parse().ok()?),
        };
        let prefs = Self {
            mode,
            accent,
            contrast: fields.next()?.parse().ok()?,
            still: fields.next()?.parse().ok()?,
        };
        // Reject partial writes, appended data, extra fields and malformed RGBs.
        (prefs.encode()? == input).then_some(prefs)
    }

    pub fn save(&self) -> bool {
        let (Some(path), Some(record)) = (path(), self.encode()) else {
            return false;
        };
        let Some(parent) = path.parent() else {
            return false;
        };
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
        let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let Ok(mut file) = File::create_new(&tmp) else {
            return false;
        };
        let result = file.write_all(record.as_bytes());
        drop(file);
        if result.and_then(|_| fs::rename(&tmp, &path)).is_err() {
            let _ = fs::remove_file(tmp);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_and_accent_round_trip_independently() {
        for mode in [Mode::System, Mode::Dark, Mode::Light] {
            for accent in [
                Accent::System,
                Accent::Preset(PRESETS.len() - 1),
                Accent::Custom(0x001aff),
            ] {
                let prefs = Preferences {
                    mode,
                    accent,
                    contrast: false,
                    still: true,
                };
                assert_eq!(Preferences::parse(&prefs.encode().unwrap()), Some(prefs));
            }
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
