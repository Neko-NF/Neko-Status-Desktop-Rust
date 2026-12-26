//! Opaque sRGB tokens. Derive these on preference changes, outside the paint loop.
//! WCAG 2.2 contrast is measured after gamut mapping and 8-bit quantization.
//! https://www.w3.org/TR/WCAG22/#dfn-relative-luminance
//! https://bottosson.github.io/posts/oklab/

/// Stable preference order. Each pair supplies separate day and night starting colors.
pub const PRESETS: [(&str, u32, u32); 7] = [
    ("雾霭蓝", 0x4869C6, 0x91AEFF),
    ("鸢尾蓝紫", 0x6658CF, 0xAEA2FF),
    ("石墨灰", 0x475569, 0xCBD5E1),
    ("薰衣草", 0x8763B8, 0xC5A7F0),
    ("暖杏", 0xB85C28, 0xF5AD79),
    ("樱花", 0xBE527A, 0xF39ABB),
    ("海洋蓝", 0x2473B5, 0x83C5FF),
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    Day,
    Night,
    Contrast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Preset(usize),
    System,
    Custom(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ink {
    pub base: u32,
    pub surface: u32,
    pub surface_elevated: u32,
    pub sidebar: u32,
    pub banner: u32,
    pub text: u32,
    pub quiet: u32,
    pub muted: u32,
    pub line: u32,
    pub divider: u32,
    /// Primary action, selected label, and first chart series.
    pub accent: u32,
    pub primary_hover: u32,
    pub primary_pressed: u32,
    pub on_accent: u32,
    pub selected: u32,
    pub memory: u32,
    pub focus: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub info: u32,
    pub disabled: u32,
}

impl Ink {
    pub fn light_background(self) -> bool {
        luminance(self.base) > luminance(self.text)
    }
}

fn linear(rgb: u32) -> [f64; 3] {
    [16, 8, 0].map(|shift| {
        let v = f64::from((rgb >> shift) & 255u32) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn luminance(rgb: u32) -> f64 {
    let [r, g, b] = linear(rgb);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn contrast(a: u32, b: u32) -> f64 {
    let a = luminance(a) + 0.05;
    let b = luminance(b) + 0.05;
    a.max(b) / a.min(b)
}

/// OKLCH stored as lightness and a chroma vector (C cos h, C sin h).
/// Multiplying both axes by the same nonnegative factor holds hue constant.
#[derive(Clone, Copy)]
struct Tone {
    l: f64,
    a: f64,
    b: f64,
}

impl Tone {
    fn from_rgb(rgb: u32) -> Self {
        let [r, g, b] = linear(rgb);
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        Self {
            l: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
            a: 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
            b: 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
        }
    }

    fn rgb(self, light: f64, chroma: f64) -> u32 {
        let mut scale = (chroma / self.a.hypot(self.b).max(1e-9)).min(1.);
        loop {
            let a = self.a * scale;
            let b = self.b * scale;
            let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
            let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
            let s = (light - 0.0894841775 * a - 1.291485548 * b).powi(3);
            let channels = [
                4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
                -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
                -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
            ];
            if channels.iter().all(|v| (-1e-6..=1.000001).contains(v)) || scale < 1e-5 {
                return channels.into_iter().fold(0, |acc, v| {
                    let channel = if v <= 0.0031308 {
                        12.92 * v
                    } else {
                        1.055 * v.powf(1. / 2.4) - 0.055
                    };
                    (acc << 8) | (channel.clamp(0., 1.) * 255.).round() as u32
                });
            }
            // Out of gamut. Drop chroma before clipping any individual channel.
            scale *= 0.9;
        }
    }
}

impl Scheme {
    pub fn ink(self, choice: Accent) -> Ink {
        // Contrast mode intentionally overrides decorative choices without erasing them.
        if self == Self::Contrast {
            return Ink {
                base: 0,
                surface: 0,
                surface_elevated: 0,
                sidebar: 0,
                banner: 0,
                text: 0xffffff,
                quiet: 0xffffff,
                muted: 0xffffff,
                line: 0xffffff,
                divider: 0xffffff,
                accent: 0x9ddcff,
                primary_hover: 0xcbeaff,
                primary_pressed: 0xffffff,
                on_accent: 0,
                selected: 0x132953,
                memory: 0xffdc49,
                focus: 0xffdf3d,
                success: 0xa4ffc7,
                warning: 0xffdf3d,
                danger: 0xffa5ab,
                info: 0x9ddcff,
                disabled: 0xbdbdbd,
            };
        }
        let night = self == Self::Night;
        let pair = |day, dark| if night { dark } else { day };
        let seed = match choice {
            Accent::System => {
                return self
                    .ink(crate::system_accent::read().map_or(Accent::Preset(0), Accent::Custom));
            }
            Accent::Preset(i) => {
                let (_, day, dark) = PRESETS.get(i).unwrap_or(&PRESETS[0]);
                pair(*day, *dark)
            }
            Accent::Custom(rgb) => rgb,
        };
        let tone = Tone::from_rgb(seed);
        let surface_elevated = pair(0xffffff, 0x2c2f38);
        let banner = pair(0xeff2f9, 0x252b39);
        let selected = tone.rgb(if night { 0.334 } else { 0.948 }, 0.028);
        // The most demanding background for each mode includes all label surfaces.
        let limit = [surface_elevated, banner, selected]
            .into_iter()
            .min_by(|a, b| {
                let order = luminance(*a).total_cmp(&luminance(*b));
                if night { order.reverse() } else { order }
            })
            .unwrap_or(banner);
        let step = if night { 0.05 } else { -0.05 };
        let mut light = if night {
            tone.l.clamp(0.73, 0.86)
        } else {
            tone.l.clamp(0.38, 0.58)
        };
        let mut accent = tone.rgb(light, 0.19);
        // Lightness starts in 0.38..0.58 or 0.73..0.86. Cap corrections
        // to keep the pressed color in gamut even after future token changes.
        for _ in 0..28 {
            if contrast(accent, limit) >= 4.5 {
                break;
            }
            light += step * 0.1;
            accent = tone.rgb(light, 0.19);
        }
        // Avoid a blue-on-blue or warm-on-warm chart. Shape and labels remain required.
        let warm = pair(0xA25124, 0xF2B382);
        let cool = pair(0x465EAD, 0xA5BAFF);
        let actual = Tone::from_rgb(accent);
        let distance = |rgb| {
            let tone = Tone::from_rgb(rgb);
            (actual.a - tone.a).hypot(actual.b - tone.b)
        };
        let memory = if distance(warm) >= distance(cool) {
            warm
        } else {
            cool
        };
        Ink {
            base: pair(0xf7f8fa, 0x17181c),
            surface: pair(0xffffff, 0x23252c),
            surface_elevated,
            sidebar: pair(0xf0f2f6, 0x1c1e24),
            banner,
            text: pair(0x20232b, 0xe8eaf0),
            quiet: pair(0x535f74, 0xb5bdce),
            muted: pair(0x5c687c, 0xa5acba),
            line: pair(0xdce1ea, 0x3c414c),
            divider: pair(0xe2e5eb, 0x353943),
            accent,
            primary_hover: tone.rgb(light + step, 0.19),
            primary_pressed: tone.rgb(light + 2. * step, 0.19),
            on_accent: pair(0xffffff, 0x101623),
            selected,
            memory,
            focus: pair(0x334bab, 0xB7C9FF),
            success: pair(0x206543, 0x8fd7b1),
            warning: pair(0x824e12, 0xf4bf77),
            danger: pair(0xa02e46, 0xff9ba9),
            info: pair(0x2c529f, 0xa0c1ff),
            disabled: pair(0x687890, 0x939dae),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_extremes_and_color_roundtrip() {
        assert_eq!(contrast(0, 0xffffff), 21.);
        for rgb in [0, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0x4869c6] {
            let tone = Tone::from_rgb(rgb);
            assert_eq!(tone.rgb(tone.l, 1.), rgb);
        }
    }

    fn check(p: Ink) {
        for bg in [
            p.base,
            p.surface,
            p.surface_elevated,
            p.sidebar,
            p.banner,
            p.selected,
        ] {
            for fg in [
                p.text, p.quiet, p.muted, p.accent, p.memory, p.focus, p.success, p.warning,
                p.danger, p.info,
            ] {
                assert!(
                    contrast(fg, bg) >= 4.5,
                    "{fg:06x} / {bg:06x}: {}",
                    contrast(fg, bg)
                );
            }
        }
        for fill in [p.accent, p.primary_hover, p.primary_pressed] {
            assert!(contrast(fill, p.on_accent) >= 4.5, "button {fill:06x}");
        }
        assert_ne!(p.accent, p.primary_hover);
        assert_ne!(p.primary_hover, p.primary_pressed);
        assert_ne!(p.accent, p.memory);
    }

    #[test]
    fn readable_schemes_and_custom_colors() {
        for scheme in [Scheme::Day, Scheme::Night, Scheme::Contrast] {
            for i in 0..PRESETS.len() {
                check(scheme.ink(Accent::Preset(i)));
            }
            assert_eq!(
                scheme.ink(Accent::Preset(usize::MAX)),
                scheme.ink(Accent::Preset(0))
            );
            for r in (0..=255).step_by(51) {
                for g in (0..=255).step_by(51) {
                    for b in (0..=255).step_by(51) {
                        check(scheme.ink(Accent::Custom((r << 16) | (g << 8) | b)));
                    }
                }
            }
        }
    }
}
