//! Keeping scope and observations separate lets an excluded
//! process short-circuit even the title length query and image generation.
mod attachment;
mod mosaic;
#[cfg(any(windows, test))]
mod native;
pub(crate) use attachment::{Attachment, Inclusion, Scope, collect};
pub(crate) use mosaic::Protected;
pub mod preview;

use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use icu_properties::{
    CodePointMapData, CodePointSetData,
    props::{DefaultIgnorableCodePoint, GeneralCategory, GeneralCategoryGroup},
};
use std::collections::HashSet;

pub const SCENES: [&str; 4] = ["编辑器", "便笺", "无标题", "未识别"];

/// Only synthetic content can reach a preview, never a report or a grant.
pub struct Preview {
    pub title: &'static str,
    pub screen: &'static str,
    pub cells: Option<[[u32; 16]; 10]>,
}

fn valid_rule(name: &str) -> bool {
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
    title: Result<&'a str, Skip>,
    screen: Result<T, Skip>,
}

fn choose<'a, T>(
    name: Option<&str>,
    rules: &[String],
    title: Option<impl FnOnce() -> Option<&'a str>>,
    screen: Option<impl FnOnce() -> Option<T>>,
) -> Choice<'a, T> {
    let (read_title, read_screen) = (title.is_some(), screen.is_some());
    let block = |reason| Choice {
        title: Err(if read_title { reason } else { Skip::Off }),
        screen: Err(if read_screen { reason } else { Skip::Off }),
    };
    let Some(name) = name.filter(|n| valid_rule(n) && valid_rules(rules)) else {
        return block(Skip::Unavailable);
    };
    let key = exclusion_key(name);
    if rules.iter().any(|rule| exclusion_key(rule) == key) {
        return block(Skip::Excluded);
    }

    let caption = match title {
        None => Err(Skip::Off),
        Some(read) => match read() {
            // An unreliable read invalidates both observations. An empty
            // but successfully read title does not revoke a separate image.
            None => return block(Skip::Unavailable),
            Some(text) if shareable_title(text) => Ok(text),
            Some(_) => Err(Skip::NoCaption),
        },
    };
    Choice {
        title: caption,
        screen: screen
            .ok_or(Skip::Off)
            .and_then(|capture| capture().ok_or(Skip::Unavailable)),
    }
}

fn evaluate(
    scene: usize,
    title: bool,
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
        title.then_some(|| Some(caption)),
        screen.then_some(|| mosaic::synthetic(scene)),
    )
}

impl From<Choice<'static, [[u32; 16]; 10]>> for Preview {
    fn from(choice: Choice<'static, [[u32; 16]; 10]>) -> Self {
        Self {
            title: choice.title.unwrap_or_else(Skip::label),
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
    evaluate(scene, title, screen, rules).into()
}

#[cfg(test)]
mod tests;
