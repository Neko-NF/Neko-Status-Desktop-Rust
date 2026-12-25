//! Borrow raw fields from the zeroizing input, only deserializing the public
//! preferences. Unknown fields in a v1 file can include plaintext secrets.
use super::{Mode, READ, RULES, Result, merge, valid_rules};
use serde_json::{from_str, value::RawValue};
use std::collections::{HashMap, HashSet};

type Object<'a> = HashMap<String, &'a RawValue>;
const FORMAT: &str = "旧配置格式不受支持。请核对原文件。";
const AMBIGUOUS: &str = "旧配置存在重复字段或结构过于复杂，未读取备份。";

pub(super) struct Settings {
    pub theme: Option<Mode>,
    pub interval: Option<u32>,
    pub rules: Vec<String>,
}

/// Catch duplicate decoded names in *every* object, including ignored v1
/// settings. Count containers and separators outside strings. serde_json
/// remains the syntax validator and the only decoder of string escapes.
fn check_structure(text: &str) -> Result<()> {
    let mut scopes: Vec<Option<HashSet<String>>> = Vec::new();
    let mut count = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        i += 1;
        match b {
            b'{' | b'[' | b',' => {
                count += 1;
                if count > 65_536 {
                    return Err(AMBIGUOUS);
                }
                if b != b',' {
                    if scopes.len() >= 128 {
                        return Err(AMBIGUOUS);
                    }
                    scopes.push((b == b'{').then(HashSet::new));
                }
            }
            b'}' | b']' => {
                scopes.pop();
            }
            b'"' => {
                let start = i - 1;
                while let Some(&c) = bytes.get(i) {
                    i += 1;
                    if c == b'\\' {
                        i += 1;
                    } else if c == b'"' {
                        break;
                    }
                }
                let end = i;
                while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                    i += 1;
                }
                if bytes.get(i) == Some(&b':')
                    && let Some(Some(names)) = scopes.last_mut()
                {
                    let key = from_str(&text[start..end]).map_err(|_| AMBIGUOUS)?;
                    if !names.insert(key) {
                        return Err(AMBIGUOUS);
                    }
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn value<'a>(row: &'a Object<'_>, field: &str) -> Option<&'a str> {
    row.get(field).map(|v| v.get())
}

fn theme(data: Option<&str>, v2: bool) -> Option<Mode> {
    match from_str::<String>(data?).ok()?.as_str() {
        "dark" => Some(Mode::Dark),
        "light" => Some(Mode::Light),
        "system" => Some(Mode::System),
        "auto" if !v2 => Some(Mode::System),
        _ => None,
    }
}

fn interval(data: Option<&str>) -> Option<u32> {
    let seconds = from_str::<f64>(data?).ok()?;
    [5, 10, 15, 30, 60, 120, 300]
        .into_iter()
        .find(|&v| f64::from(v) == seconds)
}

fn shape(row: &Object<'_>, fields: &[&str]) -> bool {
    row.len() == fields.len() && fields.iter().all(|&k| row.contains_key(k))
}

fn v2(row: &Object<'_>) -> Result<Settings> {
    if !shape(
        row,
        &[
            "version",
            "prefs",
            "excluded",
            "endpoint",
            "protectedKey",
            "migration",
        ],
    ) || value(row, "version") != Some("1")
        || !row["endpoint"].get().starts_with('"')
        || !(row["protectedKey"].get() == "null" || row["protectedKey"].get().starts_with('"'))
        || !matches!(
            row["migration"].get(),
            "null" | "\"imported\"" | "\"dismissed\""
        )
    {
        return Err(FORMAT);
    }
    let prefs = from_str::<Object>(row["prefs"].get()).map_err(|_| FORMAT)?;
    if !shape(&prefs, &["theme", "reduced", "channel", "interval"])
        || !matches!(prefs["reduced"].get(), "true" | "false")
        || !matches!(
            prefs["channel"].get(),
            "\"stable\"" | "\"beta\"" | "\"nightly\""
        )
    {
        return Err(FORMAT);
    }
    let rules = from_str::<Vec<String>>(row["excluded"].get()).map_err(|_| RULES)?;
    if !valid_rules(&rules) {
        return Err(RULES);
    }
    Ok(Settings {
        theme: Some(theme(value(&prefs, "theme"), true).ok_or(FORMAT)?),
        interval: Some(interval(value(&prefs, "interval")).ok_or(FORMAT)?),
        rules,
    })
}

fn v1(row: &Object<'_>) -> Result<Option<Settings>> {
    let theme = theme(value(row, "themeMode"), false);
    let interval = interval(value(row, "reportInterval"));
    let incoming = value(row, "privacyRules").unwrap_or("[]");
    let rules = merge(&[], &from_str::<Vec<String>>(incoming).map_err(|_| RULES)?)?;
    if theme.is_none() && interval.is_none() && rules.is_empty() {
        // A recognized config with no portable values is authoritative. Do
        // not revive older exclusions or preferences from a different copy.
        if [
            "themeMode",
            "reportInterval",
            "privacyRules",
            "deviceKey",
            "_secure",
            "serverMode",
            "serverUrlLocal",
            "serverUrlProd",
            "enableActivityFeature",
            "enableActivityPublishing",
            "enableActivitySnapshots",
            "enableActivityBackground",
            "enableScreenshot",
            "enableExperimentalStreamEntry",
            "streamConfig",
            "diagnosticsImprovementEnabled",
            "enableExperimentalUiLabEntry",
            "enableExperimentalCurveLoaders",
            "uiAppearanceProfile",
            "enableAutoStart",
            "enableAutoServiceStart",
        ]
        .iter()
        .any(|&key| row.contains_key(key))
        {
            return Err("旧配置没有可导入的主题、间隔或排除项。");
        }
        return Ok(None);
    }
    Ok(Some(Settings {
        theme,
        interval,
        rules,
    }))
}

pub(super) fn settings(bytes: &[u8], is_v2: bool) -> Result<Option<Settings>> {
    let text = std::str::from_utf8(bytes).map_err(|_| READ)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    check_structure(text)?;
    // Only readable truncation or an unrecognized legacy format permits fallback.
    let root = match from_str::<&RawValue>(text) {
        Ok(root) => root,
        Err(error) if !is_v2 || error.is_eof() => return Ok(None),
        Err(_) => return Err(FORMAT),
    };
    if !root.get().starts_with('{') {
        return if is_v2 { Err(FORMAT) } else { Ok(None) };
    }
    let row = from_str::<Object>(root.get()).map_err(|_| FORMAT)?;
    if is_v2 { v2(&row).map(Some) } else { v1(&row) }
}
