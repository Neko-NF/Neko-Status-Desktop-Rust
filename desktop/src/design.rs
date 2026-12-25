//! Semantic roles for the whole window. Work in logical pixels.
use gpui_kit::{prelude::*, *};
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Scheme {
    #[default]
    Day,
    Night,
    Contrast,
}

#[derive(Clone, Copy)]
pub struct Ink {
    pub base: u32,
    pub surface: u32,
    pub banner: u32,
    pub text: u32,
    pub quiet: u32,
    pub line: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub selected: u32,
    pub memory: u32,
    pub focus: u32,
}

impl Scheme {
    pub fn ink(self) -> Ink {
        match self {
            Self::Day => Ink {
                base: 0xF7F9F8,
                surface: 0xFFFFFF,
                banner: 0xE5F2EB,
                text: 0x172E2D,
                quiet: 0x536967,
                line: 0xDFE7E4,
                accent: 0x086C60,
                on_accent: 0xFFFFFF,
                selected: 0xDBEEE7,
                memory: 0x7861B0,
                focus: 0x2454C0,
            },
            Self::Night => Ink {
                base: 0x10191F,
                surface: 0x17242B,
                banner: 0x1D3540,
                text: 0xEEF6F2,
                quiet: 0xABC1C5,
                line: 0x30424B,
                accent: 0x7CDECA,
                on_accent: 0x062D29,
                selected: 0x224842,
                memory: 0xBEA4FB,
                focus: 0xFFDB91,
            },
            Self::Contrast => Ink {
                base: 0,
                surface: 0,
                banner: 0,
                text: 0xffffff,
                quiet: 0xffffff,
                line: 0xffffff,
                accent: 0x52fff0,
                on_accent: 0,
                selected: 0x003346,
                memory: 0xffdc49,
                focus: 0xffdf3d,
            },
        }
    }
}

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col().min_w_0()
}
pub fn text(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.45).round()))
        .text_color(rgb(color))
        .child(value.into())
}
pub fn bold(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    text(value, size, color).font_weight(FontWeight::SEMIBOLD)
}

pub fn logo(color: u32) -> Svg {
    svg()
        .data(include_bytes!("../assets/brand/neko.svg"))
        .size(px(34.))
        .text_color(rgb(color))
}

pub fn window_art(night: bool) -> Arc<Image> {
    // A single editable scene. Cool the glass and foliage at dusk; keep fur warm.
    let mut source = include_str!("../assets/brand/window.svg").to_string();
    if night {
        for (day, evening) in [
            ("C5E4DD", "132839"),
            ("FFF2D2", "547893"),
            ("FFF7DC", "577597"),
            ("FFDA87", "FFEBB4"),
            ("FFF8DE", "66839D"),
            ("AAC8BA", "38546E"),
            ("85AC9E", "29445B"),
            ("598F81", "20394C"),
            ("387566", "142A39"),
            ("366D66", "112535"),
            ("77988A", "0C1F2A"),
            ("F2E6C8", "344C5B"),
            ("E0BF92", "273339"),
            ("F4DEB7", "40606A"),
            ("B88461", "1B2A36"),
            ("2A6655", "081E29"),
            ("5C9167", "224456"),
            ("FFF8E7", "DFE0D8"),
            ("EBD4B6", "AFA9B3"),
            ("EEAE63", "CC915C"),
            ("C5703D", "964F3F"),
        ] {
            source = source.replace(day, evening);
        }
    }
    Arc::new(Image::from_bytes(ImageFormat::Svg, source.into_bytes()))
}

#[derive(Clone, Copy)]
pub enum Icon {
    Home,
    Shield,
    Settings,
    Moon,
    Sun,
    Cpu,
    Memory,
    Power,
    Next,
    Back,
    Monitor,
}
impl Icon {
    // Original paths on a 24-unit grid. Bell has its own provenance and motion.
    pub fn draw(self, color: u32, side: f32) -> Svg {
        let path = match self {
            Self::Home => "M3 10 12 3l9 7v9q0 2-2 2h-5v-7h-4v7H5q-2 0-2-2Z",
            Self::Shield => "M12 2Q8 5 4 5v6q0 7 8 11 8-4 8-11V5q-4 0-8-3ZM8.5 12l2.5 2.5 4.8-5",
            Self::Settings => {
                "M9 4l.9-2h4.2l.9 2 2 .9 2.1-.5 2 3.6-1.5 1.8v4.4l1.5 1.8-2 3.6-2.1-.5-2 .9-.9 2H9.9L9 20l-2-.9-2.1.5-2-3.6 1.5-1.8V9.8L2.9 8l2-3.6 2.1.5Z M15.5 12a3.5 3.5 0 1 0-7 0 3.5 3.5 0 1 0 7 0"
            }
            Self::Moon => "M20.9 14A9 9 0 0 1 10 3.1 9 9 0 1 0 20.9 14Z",
            Self::Sun => {
                "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5"
            }
            Self::Cpu => {
                "M7 5h10q2 0 2 2v10q0 2-2 2H7q-2 0-2-2V7q0-2 2-2ZM9 9h6v6H9ZM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3"
            }
            Self::Memory => {
                "M4 6h16q2 0 2 2v9H2V8q0-2 2-2ZM6 10v3m4-3v3m4-3v3m4-3v3M5 17v2m4-2v2m6-2v2m4-2v2"
            }
            Self::Power => {
                "M4 6h12q2 0 2 2v8q0 2-2 2H4q-2 0-2-2V8q0-2 2-2ZM22 10v4M11 9l-3 4h4l-2 2"
            }
            Self::Next => "M4 12h15m-6-6 6 6-6 6",
            Self::Back => "M20 12H5m6-6-6 6 6 6",
            Self::Monitor => "M4 4h16q2 0 2 2v10H2V6q0-2 2-2ZM12 16v4m-5 0h10",
        };
        let data = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24"><path d="{path}" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        );
        svg()
            .data(data.as_bytes())
            .size(px(side))
            .text_color(rgb(color))
            .flex_none()
    }
}
