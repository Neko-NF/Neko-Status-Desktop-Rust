//! Rule sources share a filename, never a file handle. Old settings must
//! remain portable even when a drive or program is no longer present.
use super::{CodePointSetData, DefaultIgnorableCodePoint, valid_rule};

fn component(part: &str) -> bool {
    let hidden = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    if part.is_empty()
        || part.trim() != part
        || part.ends_with('.')
        || part.encode_utf16().count() > 255
        || part
            .chars()
            .any(|c| c.is_control() || hidden.contains(c) || "<>:\"|?*\u{2028}\u{2029}".contains(c))
    {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// Lexical only. Live selection also checks the drive category on Windows.
/// No canonicalization, link traversal, metadata query or executable reads.
fn split_path(path: &str) -> Option<(u8, &str)> {
    let [drive, b':', b'/' | b'\\', ..] = path.as_bytes() else {
        return None;
    };
    if !drive.is_ascii_alphabetic() || path.encode_utf16().count() > 32_767 {
        return None;
    }
    let mut parts = path[3..].rsplit(['/', '\\']);
    let name = parts.next()?;
    (valid_rule(name) && component(name) && parts.all(component)).then_some((*drive, name))
}

#[cfg(any(windows, test))]
pub(crate) fn selected(path: &str, local: impl FnOnce(u8) -> bool) -> Option<&str> {
    let (drive, name) = split_path(path)?;
    local(drive).then_some(name)
}

pub(crate) fn legacy_rule(raw: &str) -> Option<String> {
    let raw = raw.trim_matches(' ');
    let value = if raw.starts_with(['"', '\'']) {
        let quote = raw.as_bytes()[0] as char;
        raw[1..].strip_suffix(quote)?
    } else {
        raw
    };
    // Electron used the first .exe followed by a word boundary. A directory
    // or an argument could therefore change the effective rule. Never guess.
    if value.as_bytes().windows(5).any(|w| {
        w[..4].eq_ignore_ascii_case(b".exe") && !w[4].is_ascii_alphanumeric() && w[4] != b'_'
    }) || value.starts_with('\'')
        || value.ends_with('\'')
    {
        return None;
    }
    if value.contains(['/', '\\']) {
        return split_path(value).map(|(_, name)| name.to_owned());
    }
    if !component(value) {
        return None;
    }
    if valid_rule(value) {
        return Some(value.to_owned());
    }
    if !value
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    let name = format!("{value}.exe");
    valid_rule(&name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_paths_never_reach_the_drive_check() {
        for value in [
            r"\\host\share\app.exe",
            r"\\?\C:\app.exe",
            "file:///C:/app.exe",
            r"C:app.exe",
            "C:/../app.exe",
            "C://app.exe",
            r"C:\app.exe:other.exe",
            r"C:\app.exe.lnk",
            "C:/NUL.exe",
            "C:/Lpt².exe",
            "C:/Com1/foo.exe",
            "C:/bad\u{202e}/a.exe",
            "C:/a\u{200b}.exe",
            "C:/aux .exe",
            "C:/app.exe --start",
            "C:/app.exe ",
            "C:/.exe",
            "C:/app.exe/",
        ] {
            assert!(selected(value, |_| panic!("invalid path")).is_none());
        }
        for (length, accepted) in [(62, true), (63, false)] {
            let path = format!("D:/{}.exe", "🪶".repeat(length));
            assert_eq!(selected(&path, |_| true).is_some(), accepted);
        }
        assert!(selected(r"Z:\Notes.exe", |_| false).is_none());
        // This is a valid explicit choice, but not an unambiguous legacy path.
        assert_eq!(selected("C:/old.exe/new.exe", |_| true), Some("new.exe"));
        assert_eq!(legacy_rule("C:/old.exe/new.exe"), None);
    }
}
