//! Rule sources share a filename, never a file handle. Old settings must
//! remain portable even when a drive or program is no longer present.
use super::{CodePointSetData, DefaultIgnorableCodePoint, exclusion_key, valid_rule};
use zeroize::Zeroizing;

// v1 could store Notes.exe for Notes.exe.helper.exe. Its word boundary
// was ASCII and did not apply before a digit, letter or underscore.
fn legacy_prefix(value: &str) -> Option<&str> {
    let at = value.as_bytes().get(1..)?.windows(5).position(|w| {
        w[..4].eq_ignore_ascii_case(b".exe") && !w[4].is_ascii_alphanumeric() && w[4] != b'_'
    })?;
    value.get(..at + 5)
}

pub(super) struct Exclusions(Vec<Zeroizing<String>>);

impl Exclusions {
    pub(super) fn new(names: &[String]) -> Self {
        Self(
            names
                .iter()
                .map(|name| Zeroizing::new(exclusion_key(name)))
                .collect(),
        )
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.matched(name).is_some()
    }

    pub(super) fn matched(&self, name: &str) -> Option<usize> {
        if self.0.is_empty() {
            return None;
        }
        let listed = |s: &str| {
            let key = Zeroizing::new(exclusion_key(s));
            self.0.iter().position(|rule| rule == &key)
        };
        let legacy = name.trim_start_matches('\'');
        listed(name)
            .or_else(|| if legacy == name { None } else { listed(legacy) })
            .or_else(|| legacy_prefix(legacy).and_then(listed))
    }

    #[cfg(any(windows, test))]
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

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
    if legacy_prefix(value).is_some() || value.starts_with('\'') || value.ends_with('\'') {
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
    fn actual_names_keep_the_v1_boundary_without_losing_the_full_name() {
        let rules = Exclusions::new(&[
            "notes.exe".into(),
            "笔记.exe.copy.exe".into(),
            ".exe.demo.exe".into(),
        ]);
        for name in [
            "NOTES.EXE",
            "'Notes.exe",
            "''Notes.eXe.2.exe",
            "Notes.eXe.2.exe",
            "Notes.exe-随记.exe",
            "笔记.EXE.COPY.exe",
            ".exe.demo.EXE.helper.exe",
        ] {
            assert!(rules.contains(name), "{name}");
        }
        for name in [
            "Notes.exeA.exe",
            "Notes.exe1.exe",
            "Notes.exe_.exe",
            "MyNotes.exe",
            "My'Notes.exe",
            "笔记.exe",
        ] {
            assert!(!rules.contains(name), "{name}");
        }
    }

    #[test]
    fn real_apostrophes_remain_available_to_exact_rules_only() {
        let rules = Exclusions::new(&["'Notes.exe".into()]);
        assert!(rules.contains("'Notes.exe"));
        assert!(!rules.contains("Notes.exe"));
        assert!(legacy_rule("'Notes.exe").is_none());
    }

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
