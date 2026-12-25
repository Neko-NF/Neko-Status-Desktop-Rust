//! Persist only a family name. Paths and the installed font list never enter the profile.
use icu_properties::{CodePointSetData, props::DefaultIgnorableCodePoint};

// A GDI family name fits in 32 UTF-16 code units, including its terminator.
const MAX_BYTES: usize = 96;
const WINDOWS_NAMES: &[(&str, &str)] = &[
    ("微软雅黑", "Microsoft YaHei"),
    ("微软雅黑 UI", "Microsoft YaHei UI"),
    ("宋体", "SimSun"),
    ("黑体", "SimHei"),
    ("等线", "DengXian"),
    ("仿宋", "FangSong"),
    ("楷体", "KaiTi"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct UiFont([u8; MAX_BYTES]);

impl Default for UiFont {
    fn default() -> Self {
        Self([0; MAX_BYTES])
    }
}

impl TryFrom<String> for UiFont {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        let hidden = CodePointSetData::new::<DefaultIgnorableCodePoint>();
        if name.len() > MAX_BYTES
            || name.trim() != name
            || name.starts_with(['.', '@'])
            || name.chars().any(|c| {
                c.is_control() || hidden.contains(c) || "\\/<>:\"\u{2028}\u{2029}".contains(c)
            })
        {
            return Err("界面字体名称无效");
        }
        let mut font = Self::default();
        font.0[..name.len()].copy_from_slice(name.as_bytes());
        Ok(font)
    }
}

impl From<UiFont> for String {
    fn from(font: UiFont) -> Self {
        font.name().into()
    }
}

impl UiFont {
    // A single decoded byte can occupy six bytes as a JSON escape.
    pub const MAX_JSON_BYTES: usize = 6 * MAX_BYTES + 2;

    pub fn is_default(&self) -> bool {
        self.0[0] == 0
    }

    pub fn name(&self) -> &str {
        // Only valid UTF-8 and trailing NUL padding enter this fixed-size field.
        std::str::from_utf8(&self.0)
            .expect("UTF-8 family")
            .trim_end_matches('\0')
    }

    pub fn label(&self) -> &str {
        if self.is_default() {
            "系统默认"
        } else {
            self.name()
        }
    }

    // The same Windows family may be localized by GDI+ but not by GPUI.
    fn alternative_name(&self) -> Option<&'static str> {
        let name = self.name();
        WINDOWS_NAMES.iter().find_map(|&(cn, en)| {
            if name.eq_ignore_ascii_case(cn) {
                Some(en)
            } else {
                name.eq_ignore_ascii_case(en).then_some(cn)
            }
        })
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.label().to_lowercase().contains(&query)
            || self
                .alternative_name()
                .is_some_and(|a| a.to_lowercase().contains(&query))
    }

    pub fn installed(&self, families: &[Self]) -> Option<Self> {
        if self.is_default() || families.contains(self) {
            return Some(*self);
        }
        let alias = self.alternative_name();
        families
            .iter()
            .find(|f| {
                self.name().eq_ignore_ascii_case(f.name())
                    || alias.is_some_and(|other| other.eq_ignore_ascii_case(f.name()))
            })
            .copied()
    }
}
