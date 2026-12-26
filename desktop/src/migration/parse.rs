//! Borrow raw fields from the zeroizing input, only deserializing the public
//! preferences. Unknown fields in a v1 file can include plaintext secrets.
use super::{Mode, Portable, READ, RULES, Result, merge, valid_rules};
use crate::preferences::{
    CloseAction, Night, REPORT_SECONDS, Reopen, SCREENSHOT_SECONDS, ScreenshotTiming,
};
use serde_json::{from_str, value::RawValue};
use std::collections::{HashMap, HashSet};

type Object<'a> = HashMap<String, &'a RawValue>;
const FORMAT: &str = "旧配置格式不受支持。请核对原文件。";
const AMBIGUOUS: &str = "旧配置存在重复字段或结构过于复杂，未导入。";

pub(super) struct Settings {
    pub portable: Portable,
    pub interval: Option<u32>,
    pub ignored: Vec<&'static str>,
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

fn theme(row: &Object<'_>, v2: bool) -> Option<Mode> {
    let name = value(row, if v2 { "theme" } else { "themeMode" })?;
    match from_str::<String>(name).ok()?.as_str() {
        "dark" => Some(Mode::Dark),
        "light" => Some(Mode::Light),
        "system" => Some(Mode::System),
        "auto" if !v2 => Some(Mode::Scheduled),
        _ => None,
    }
}

fn schedule(row: &Object<'_>) -> Option<Night> {
    let start = from_str::<String>(value(row, "darkModeStart").unwrap_or(r#""18:00""#)).ok()?;
    let end = from_str::<String>(value(row, "darkModeEnd").unwrap_or(r#""07:00""#)).ok()?;
    Night::parse(&start, &end)
}

fn color(raw: &str) -> Option<u32> {
    let s = from_str::<String>(raw).ok()?;
    let s = s.trim();
    let s = s
        .strip_prefix('#')
        .or_else(|| s.strip_prefix("0x"))
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        3 => Some(s.bytes().fold(0, |n, b| {
            n * 256 + (b as char).to_digit(16).unwrap_or_default() * 17
        })),
        6 => u32::from_str_radix(s, 16).ok(),
        _ => None,
    }
}

fn interval(row: &Object<'_>, name: &str) -> Option<u32> {
    let seconds = from_str::<f64>(value(row, name)?).ok()?;
    let whole = seconds as u32;
    (seconds == f64::from(whole) && REPORT_SECONDS.contains(&whole)).then_some(whole)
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
        portable: Portable {
            theme: Some(theme(&prefs, true).ok_or(FORMAT)?),
            reduced: Some(prefs["reduced"].get() == "true"),
            ..Default::default()
        },
        interval: Some(
            interval(&prefs, "interval")
                .filter(|s| matches!(s, 5 | 10 | 15 | 30 | 60 | 120 | 300))
                .ok_or(FORMAT)?,
        ),
        ignored: vec![],
        rules,
    })
}

/// The old manual button left the sync flag unchanged. Never infer
/// automatic sharing from that stale bit or from enableScreenshot.
fn timing(row: &Object<'_>) -> Option<ScreenshotTiming> {
    let mode = match value(row, "screenshotMode") {
        None => None,
        Some("\"interval\"") => Some(true),
        Some("\"auto\"") => Some(false),
        _ => return None,
    };
    let timed = match value(row, "syncScreenshotInterval") {
        None => mode?,
        Some("true") => false,
        Some("false") => true,
        _ => return None,
    };
    if mode.is_some_and(|m| m != timed) {
        return None;
    }
    let seconds = match value(row, "screenshotInterval") {
        Some(raw) => from_str::<u32>(raw)
            .ok()
            .filter(|s| SCREENSHOT_SECONDS.contains(s))?,
        None => ScreenshotTiming::default().seconds,
    };
    Some(ScreenshotTiming { timed, seconds })
}

fn v1(row: &Object<'_>) -> Result<Option<Settings>> {
    let seed = value(row, "seedColor").or_else(|| value(row, "themeColor"));
    let swatch = value(row, "customSeedColor").filter(|s| *s != "\"\"");
    let mode = theme(row, false);
    let has_schedule = mode == Some(Mode::Scheduled)
        || row.contains_key("darkModeStart")
        || row.contains_key("darkModeEnd");
    let night = if has_schedule { schedule(row) } else { None };
    let close =
        value(row, "closeAction").and_then(|s| match from_str::<String>(s).ok()?.as_str() {
            "ask" => Some(CloseAction::Ask),
            "minimize" => Some(CloseAction::Tray),
            "exit" => Some(CloseAction::Exit),
            _ => None,
        });
    let screenshot = timing(row);
    // Some v1 releases recorded lastPage even while restoration was disabled.
    // It must not turn this preference on by itself.
    let (reopen, skipped) = match value(row, "restoreLastState") {
        Some("false") => (Some(Reopen::Off), false),
        Some("true") => match value(row, "lastPage")
            .filter(|raw| raw.len() <= 128)
            .and_then(|raw| from_str::<String>(raw).ok())
            .as_deref()
        {
            Some("page-device-status") => (Some(Reopen::System), false),
            Some("mainDashboardArea") => (Some(Reopen::Overview), false),
            _ => (Some(Reopen::Overview), row.contains_key("lastPage")),
        },
        _ => (None, false),
    };
    let portable = Portable {
        reopen,
        notifications: value(row, "enableNotification").and_then(|s| from_str(s).ok()),
        quiet: value(row, "doNotDisturb").and_then(|s| from_str(s).ok()),
        font: value(row, "uiFont")
            .filter(|s| s.len() <= crate::preferences::UiFont::MAX_JSON_BYTES)
            .and_then(|s| from_str(s).ok()),
        scale: value(row, "uiScale").and_then(|s| from_str(s).ok()),
        screenshot,
        close,
        theme: mode.filter(|mode| *mode != Mode::Scheduled || night.is_some()),
        night,
        seed: seed.and_then(color),
        swatch: swatch.and_then(color),
        reduced: None,
    };
    let interval = interval(row, "reportInterval");
    let ignored = [
        (
            row.contains_key("enableNotification") && portable.notifications.is_none(),
            "系统推送通知",
        ),
        (
            row.contains_key("doNotDisturb") && portable.quiet.is_none(),
            "勿扰模式",
        ),
        (
            row.contains_key("restoreLastState") && reopen.is_none(),
            "启动时恢复上次页面",
        ),
        (skipped, "旧版页面（改为概览）"),
        (
            value(row, "dashboardLayout").is_some_and(|v| v != "null" && v != "[]"),
            "旧版卡片排列",
        ),
        (
            screenshot.is_none()
                && [
                    "screenshotMode",
                    "syncScreenshotInterval",
                    "screenshotInterval",
                ]
                .iter()
                .any(|key| row.contains_key(*key)),
            if value(row, "screenshotMode") == Some("\"manual\"") {
                "手动截图（需单独操作）"
            } else {
                "截图间隔"
            },
        ),
        (
            row.contains_key("closeAction") && close.is_none(),
            "关闭方式",
        ),
        (
            row.contains_key("uiFont") && portable.font.is_none(),
            "界面字体",
        ),
        (
            row.contains_key("uiScale") && portable.scale.is_none(),
            "界面缩放",
        ),
        (has_schedule && night.is_none(), "深色时间段"),
        (
            row.contains_key("themeMode") && portable.theme.is_none(),
            "主题模式",
        ),
        (seed.is_some() && portable.seed.is_none(), "主题色"),
        (swatch.is_some() && portable.swatch.is_none(), "自定义色"),
        (
            row.contains_key("reportInterval") && interval.is_none(),
            "上报间隔",
        ),
    ]
    .into_iter()
    .filter_map(|(bad, label)| bad.then_some(label))
    .collect();
    let incoming = value(row, "privacyRules").unwrap_or("[]");
    let raw = zeroize::Zeroizing::new(from_str::<Vec<String>>(incoming).map_err(|_| RULES)?);
    let names = raw
        .iter()
        .map(|s| crate::privacy::program::legacy_rule(s))
        .collect::<Option<Vec<_>>>()
        .ok_or(
            "无法识别旧名单中的程序名或路径，未导入。请核对旧名单，或用「选择程序」重新添加。",
        )?;
    let rules = merge(&[], &names)?;
    if portable == Portable::default() && interval.is_none() && rules.is_empty() {
        // A recognized config with no portable values is authoritative. Do
        // not revive older exclusions or preferences from a different copy.
        return Err("旧配置没有可导入的偏好或排除项。");
    }
    Ok(Some(Settings {
        portable,
        ignored,
        interval,
        rules,
    }))
}

pub(super) fn settings(bytes: &[u8], is_v2: bool) -> Result<Option<Settings>> {
    let text = std::str::from_utf8(bytes).map_err(|_| READ)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    check_structure(text)?;
    let root = match from_str::<&RawValue>(text) {
        Ok(root) => root,
        Err(error) if error.is_eof() => return Ok(None),
        Err(_) => return Err(FORMAT),
    };
    if !root.get().starts_with('{') {
        return Err(FORMAT);
    }
    let row = from_str::<Object>(root.get()).map_err(|_| FORMAT)?;
    if is_v2 { v2(&row).map(Some) } else { v1(&row) }
}
