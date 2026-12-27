//! Keeping scope and observations separate lets an excluded
//! process short-circuit even the title length query and image generation.
mod attachment;
pub(crate) mod manual;
mod mosaic;
#[cfg(any(windows, test))]
mod native;
pub(crate) mod program;
pub(crate) use attachment::{AppMode, Attachment, Inclusion, Scope, Withdrawal, collect};
pub(crate) use mosaic::Protected;
#[cfg(all(windows, not(test)))]
pub(crate) use native::picker::point;
pub mod preview;

use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use icu_properties::{
    CodePointMapData, CodePointSetData,
    props::{DefaultIgnorableCodePoint, GeneralCategory, GeneralCategoryGroup},
};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) struct RunningApps {
    pub names: Vec<String>,
    pub limited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerError {
    Cancelled,
    Unavailable,
}

/// One explicit request from the rule editor. No live discovery in previews,
/// tests, or while the form has lost the foreground.
pub(crate) fn running_apps(
    window: crate::desktop_guard::Foreground,
    epoch: u64,
    stop: &AtomicBool,
) -> Result<RunningApps, PickerError> {
    if epoch != crate::desktop_guard::generation() || stop.load(Ordering::Acquire) {
        return Err(PickerError::Cancelled);
    }
    #[cfg(all(windows, not(test)))]
    if std::env::var_os("NEKO_NEXT_HOME").is_none()
        && !std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab")
        && crate::desktop_guard::monitor_ready()
    {
        return native::picker::list(window, epoch, stop);
    }
    let _ = window;
    Err(PickerError::Unavailable)
}

pub const SCENES: [&str; 4] = ["编辑器", "便笺", "无标题", "未识别"];

/// Only synthetic content can reach a preview, never a report or a grant.
pub struct Preview {
    pub app: &'static str,
    pub screen: &'static str,
    pub cells: Option<[[u32; 16]; 10]>,
}

pub(crate) fn valid_rule(name: &str) -> bool {
    let hidden = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    name.len() > 4
        && name.encode_utf16().count() <= 128
        && name.trim() == name
        && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".exe")
        && !name.chars().any(|c| {
            c.is_control() || hidden.contains(c) || "\\/<>:\"|?*\u{2028}\u{2029}".contains(c)
        })
}

/// Storage preserves the first spelling. Exclusion is intentionally broader
/// than the lowercase duplicate check in the Electron profile.
pub fn valid_rules(rules: &[String]) -> bool {
    let mut names = HashSet::new();
    rules.len() <= 64
        && rules
            .iter()
            .all(|name| valid_rule(name) && names.insert(name.to_lowercase()))
}

pub(crate) fn matched_rule<'a>(name: &str, rules: &'a [String]) -> Option<&'a str> {
    let index = program::Exclusions::new(rules).matched(name)?;
    rules.get(index).map(String::as_str)
}

pub(super) fn exclusion_key(name: &str) -> String {
    let nfc = ComposingNormalizer::new_nfc();
    let folded = nfc.normalize(name).to_lowercase().to_uppercase();
    nfc.normalize(&folded).into_owned()
}

fn shareable_title(title: &str) -> bool {
    if title.encode_utf16().count() > 191 || title.chars().any(char::is_control) {
        return false;
    }
    // Avoid colliding with either the server's switch metadata or anonymous
    // status even through compatibility characters, accents or invisibles.
    let hidden = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    let categories = CodePointMapData::<GeneralCategory>::new();
    let key: String = DecomposingNormalizer::new_nfkd()
        .normalize_iter(title.chars())
        .filter(|&c| !hidden.contains(c) && !GeneralCategoryGroup::Mark.contains(categories.get(c)))
        .collect();
    !matches!(
        key.trim().to_lowercase().as_str(),
        "" | "__neko_meta__" | "隐身模式"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Skip {
    Off,
    Excluded,
    Unavailable,
    NoCaption,
}

impl Skip {
    fn label(self) -> &'static str {
        match self {
            Self::Off => "未开启",
            Self::Excluded => "已排除",
            Self::Unavailable => "无法识别",
            Self::NoCaption => "无有效标题",
        }
    }
}

struct Choice<'a, T> {
    app: Result<&'a str, Skip>,
    screen: Result<T, Skip>,
}

fn choose<'a, T>(
    name: Option<&'a str>,
    rules: &[String],
    app: AppMode,
    title: impl FnOnce() -> Option<&'a str>,
    screen: Option<impl FnOnce() -> Option<T>>,
) -> Choice<'a, T> {
    let block = |reason| Choice {
        app: Err(if app != AppMode::Off {
            reason
        } else {
            Skip::Off
        }),
        screen: Err(if screen.is_some() { reason } else { Skip::Off }),
    };
    let Some(name) = name.filter(|n| valid_rule(n) && valid_rules(rules)) else {
        return block(Skip::Unavailable);
    };
    if program::Exclusions::new(rules).contains(name) {
        return block(Skip::Excluded);
    }

    let app = match app {
        AppMode::Off => Err(Skip::Off),
        AppMode::Name => Ok(name),
        AppMode::WithTitle => match title() {
            // An unreliable read invalidates both observations. An empty
            // but successfully read title does not revoke a separate image.
            None => return block(Skip::Unavailable),
            Some(text) if shareable_title(text) => Ok(text),
            Some(_) => Err(Skip::NoCaption),
        },
    };
    Choice {
        app,
        screen: screen
            .ok_or(Skip::Off)
            .and_then(|capture| capture().ok_or(Skip::Unavailable)),
    }
}

fn evaluate(
    scene: usize,
    app: AppMode,
    screen: bool,
    rules: &[String],
) -> Choice<'static, [[u32; 16]; 10]> {
    let (name, caption) = match scene {
        0 => (Some("Editor.exe"), "夜航计划.txt · 编辑器"),
        1 => (Some("Notes.exe"), "周末清单 · 便笺"),
        2 => (Some("Reader.exe"), ""),
        _ => (None, ""),
    };
    choose(
        name,
        rules,
        app,
        || Some(caption),
        screen.then_some(|| mosaic::synthetic(scene)),
    )
}

impl From<Choice<'static, [[u32; 16]; 10]>> for Preview {
    fn from(choice: Choice<'static, [[u32; 16]; 10]>) -> Self {
        Self {
            app: choice.app.unwrap_or_else(Skip::label),
            screen: choice
                .screen
                .map(|_| "16 × 10 色块")
                .unwrap_or_else(Skip::label),
            cells: choice.screen.ok(),
        }
    }
}

// Keep the former independent-switch API for the original classifier tests.
#[cfg(test)]
fn trial(scene: usize, title: bool, screen: bool, rules: &[String]) -> Preview {
    evaluate(
        scene,
        if title {
            AppMode::WithTitle
        } else {
            AppMode::Off
        },
        screen,
        rules,
    )
    .into()
}

#[cfg(test)]
mod tests;
