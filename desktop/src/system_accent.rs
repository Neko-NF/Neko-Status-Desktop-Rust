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
