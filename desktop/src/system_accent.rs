//! Windows accent snapshots for the opt-in system palette. Keep the user's
//! preference separate from the sampled RGB so future changes can be applied.

/// Call on GPUI's initialized UI thread when selecting or refreshing the theme.
/// Returns opaque sRGB as 0xRRGGBB. On failure, use the default Neko palette.
#[cfg(windows)]
pub fn read() -> Option<u32> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};

    let settings = UISettings::new().ok()?;
    let color = settings.GetColorValue(UIColorType::Accent).ok()?;
    Some(u32::from_be_bytes([0, color.R, color.G, color.B]))
}

#[cfg(not(windows))]
pub fn read() -> Option<u32> {
    None
}

/// Respect the OS accessibility preference even if the local switch is off.
#[cfg(windows)]
pub fn reduce_motion() -> bool {
    windows::UI::ViewManagement::UISettings::new()
        .and_then(|settings| settings.AnimationsEnabled())
        .is_ok_and(|enabled| !enabled)
}

#[cfg(not(windows))]
pub fn reduce_motion() -> bool {
    false
}

/// Retain the last known system palette through a transient desktop switch.
#[cfg(windows)]
pub fn contrast(previous: Option<crate::palette::Ink>) -> Option<crate::palette::Ink> {
    use crate::palette::{Ink, contrast as ratio};
    use windows_sys::Win32::{
        Graphics::Gdi::{
            COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
            COLOR_WINDOWTEXT, GetSysColor,
        },
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
        },
    };

    let mut high = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: Windows fills this local structure. No scheme string is requested.
    if unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, high.cbSize, (&raw mut high).cast(), 0) }
        == 0
    {
        return previous;
    }
    if high.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }

    let color = |index| {
        // SAFETY: the indices below are predefined system colors. COLORREF is BGR.
        let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
        u32::from_be_bytes([0, r, g, b])
    };
    let base = color(COLOR_WINDOW);
    let text = color(COLOR_WINDOWTEXT);
    let highlight = color(COLOR_HIGHLIGHT);
    let highlight_text = color(COLOR_HIGHLIGHTTEXT);
    let readable = |candidate| {
        if ratio(candidate, base) >= 4.5 {
            candidate
        } else {
            text
        }
    };
    // An accent is also used for text and outlines on the normal surface.
    let (accent, on_accent) =
        if ratio(highlight, base) >= 4.5 && ratio(highlight, highlight_text) >= 4.5 {
            (highlight, highlight_text)
        } else {
            (text, base)
        };
    let link = readable(color(COLOR_HOTLIGHT));
    Some(Ink {
        base,
        surface: base,
        surface_elevated: base,
        sidebar: base,
        banner: base,
        text,
        quiet: text,
        muted: text,
        line: text,
        divider: text,
        accent,
        primary_hover: accent,
        primary_pressed: accent,
        on_accent,
        selected: base,
        memory: link,
        focus: text,
        success: text,
        warning: text,
        danger: text,
        info: link,
        disabled: readable(color(COLOR_GRAYTEXT)),
    })
}

#[cfg(not(windows))]
pub fn contrast(_: Option<crate::palette::Ink>) -> Option<crate::palette::Ink> {
    None
}
