//! Semantic roles for the whole window. Work in logical pixels.
use gpui_kit::{prelude::*, *};
use std::sync::Arc;

pub const UI_FONT: &str = if cfg!(windows) {
    "Microsoft YaHei UI"
} else {
    "Noto Sans CJK SC"
};
pub const MAX_BODY: f32 = 1840.;
const BASE_REM: f32 = 16.;

// Use rem units for app layout. Keep OS coordinates, hit tests, bitmap
// dimensions and one-pixel hairlines in logical pixels.
pub fn dp(value: f32) -> Rems {
    rems(value / BASE_REM)
}

pub fn ui_factor(window: &Window) -> f32 {
    window.rem_size().as_f32() / BASE_REM
}

pub fn scale_window(window: &mut Window, pref: crate::preferences::UiScale) {
    let viewport = window.viewport_size();
    let fit = pref.fitted(viewport.width.as_f32(), viewport.height.as_f32());
    window.set_rem_size(px(BASE_REM * f32::from(fit) / 100.));
}

// Kit exposes discrete switch sizes even when the surrounding text uses rem.
// Keep the standard hit target at smaller stops.
pub fn toggle_switch(id: &'static str, window: &Window) -> component::switch::Switch {
    use component::Sizable as _;
    let switch = component::switch::Switch::new(id);
    if ui_factor(window) >= 1.25 {
        switch.large()
    } else {
        switch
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
        .text_size(dp(size))
        .line_height(dp((size * 1.45).round()))
        .text_color(rgb(color))
        .child(value.into())
}
pub fn bold(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    text(value, size, color).font_weight(FontWeight::SEMIBOLD)
}

pub fn logo(color: u32) -> Svg {
    svg()
        .data(include_bytes!("../assets/brand/neko.svg"))
        .size(dp(34.))
        .text_color(rgb(color))
}

pub fn window_art(night: bool, split: bool) -> Arc<Image> {
    // A single editable scene. Cool the glass and foliage at dusk; keep fur warm.
    let mut source = include_str!("../assets/brand/window.svg").to_string();
    // GPUI renders SVG at 2×. Match the largest logical artwork size, including 200% DPI.
    if split {
        source = source
            .replace("0 0 500 180", "100 0 400 180")
            .replace(r#"width="600" height="216""#, r#"width="400" height="180""#)
            .replace("id=\"mist\"", "id=\"mist\" x2=\"0\" y2=\"1\"")
            .replace("offset=\".38\"", "offset=\".32\"")
            .replace(
                "x=\"0\" y=\"0\" width=\"500\" height=\"180\" rx=\"14\"",
                "x=\"100\" y=\"-20\" width=\"400\" height=\"200\" rx=\"18\"",
            );
    }
    if night {
        for (day, evening) in [
            ("C9D9F4", "1E2437"),
            ("F9E9DE", "6A7FA8"),
            ("FFF6E5", "577597"),
            ("FFDA87", "FFEBB4"),
            ("FFF8DE", "66839D"),
            ("B8C1D9", "424E72"),
            ("8F9FC5", "2E3956"),
            ("697EA5", "283050"),
            ("435B88", "1B213E"),
            ("435A78", "171F34"),
            ("7C87A4", "0C1F2A"),
            ("F2E6C8", "344C5B"),
            ("E0BF92", "273339"),
            ("F4DEB7", "40606A"),
            ("B88461", "1B2A36"),
            ("374D79", "10172F"),
            ("677AA4", "364065"),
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
    Check,
    Home,
    Shield,
    Crosshair,
    Account,
    Settings,
    Moon,
    Sun,
    Cpu,
    Memory,
    Power,
    Timer,
    Expand,
    Collapse,
    Next,
    Network,
    Back,
    Monitor,
}
impl Icon {
    // Original paths on a 24-unit grid. Bell has its own provenance and motion.
    pub fn svg(self) -> String {
        let path = match self {
            Self::Timer => "M9 2h6M12 2v3M18 7l2-2M20 13a8 8 0 1 1-16 0 8 8 0 1 1 16 0ZM12 9v4l3 2",
            Self::Check => "M4 12l5 5L20 6",
            Self::Home => "M3 10 12 3l9 7v9q0 2-2 2h-5v-7h-4v7H5q-2 0-2-2Z",
            Self::Account => {
                "M16.25 7.5a4.25 4.25 0 1 1-8.5 0 4.25 4.25 0 0 1 8.5 0ZM4 20c.4-3.6 3.1-5.8 8-5.8s7.6 2.2 8 5.8"
            }
            Self::Crosshair => {
                "M19 12a7 7 0 1 1-14 0 7 7 0 1 1 14 0ZM12 2v5m0 10v5M2 12h5m10 0h5M12 12h.01"
            }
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
            Self::Expand => "M6 9l6 6 6-6",
            Self::Collapse => "M6 15l6-6 6 6",
            Self::Network => "M9 3h6v5H9zM2 16h6v5H2zM16 16h6v5h-6zM12 8v4M5 16v-4h14v4",
            Self::Next => "M4 12h15m-6-6 6 6-6 6",
            Self::Back => "M20 12H5m6-6-6 6 6 6",
            Self::Monitor => "M4 4h16q2 0 2 2v10H2V6q0-2 2-2ZM12 16v4m-5 0h10",
        };
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24"><path d="{path}" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        )
    }

    pub fn draw(self, color: u32, side: f32) -> Svg {
        svg()
            .data(self.svg().as_bytes())
            .size(dp(side))
            .text_color(rgb(color))
            .flex_none()
    }
}
