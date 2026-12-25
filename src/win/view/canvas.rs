//! Drawing borrows the control's DC for one WM_DRAWITEM, never the screen.
use super::*;
type Color = u32;
fn bgr(rgb: Color) -> u32 {
    rgb.swap_bytes() >> 8
}
pub struct Canvas {
    dc: HDC,
    scale: f64,
    pub w: i32,
    pub h: i32,
}

// SAFETY throughout: a private paint pass uses a valid DC synchronously. We restore
// selected objects before deletion, stock pens and brushes belong to Windows.
impl Canvas {
    pub fn paint(item: &DRAWITEMSTRUCT, dpi: u32, draw: impl FnOnce(&Self)) {
        let r = item.rcItem;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if width <= 0 || height <= 0 {
            return;
        }
        let factor = if width as i64 * height as i64 <= 1_500_000 && dpi < 160 {
            2
        } else {
            1
        };
        let (bw, bh) = (width * factor, height * factor);
        unsafe {
            let dst = item.hDC;
            let mem = CreateCompatibleDC(dst);
            let image = CreateCompatibleBitmap(dst, bw, bh);
            let old = if mem.is_null() || image.is_null() {
                null_mut()
            } else {
                SelectObject(mem, image)
            };
            let dc = if old.is_null() { dst } else { mem };
            let saved = SaveDC(dc);
            SetBkMode(dc, TRANSPARENT as i32);
            SelectObject(dc, GetStockObject(DC_PEN));
            SelectObject(dc, GetStockObject(DC_BRUSH));
            let unit = dpi as f64 / 96.;
            draw(&Self {
                dc,
                scale: unit * if old.is_null() { 1. } else { factor as f64 },
                w: (width as f64 / unit).round() as _,
                h: (height as f64 / unit).round() as _,
            });
            RestoreDC(dc, saved);
            if !old.is_null() {
                let mode = SetStretchBltMode(dst, HALFTONE);
                StretchBlt(
                    dst, r.left, r.top, width, height, mem, 0, 0, bw, bh, SRCCOPY,
                );
                SetStretchBltMode(dst, mode);
                SelectObject(mem, old);
            }
            if !image.is_null() {
                DeleteObject(image);
            }
            if !mem.is_null() {
                DeleteDC(mem);
            }
        }
    }
    fn px(&self, v: i32) -> i32 {
        (v as f64 * self.scale).round() as _
    }
    pub fn panel(&self, (x, y, w, h): Box2, radius: i32, fill: Color, border: Color) {
        unsafe {
            SetDCBrushColor(self.dc, bgr(fill));
            SetDCPenColor(self.dc, bgr(border));
            let d = self.px(2 * radius);
            RoundRect(
                self.dc,
                self.px(x),
                self.px(y),
                self.px(x + w),
                self.px(y + h),
                d,
                d,
            );
        }
    }
    pub fn dot(&self, x: i32, y: i32, r: i32, fill: Color) {
        unsafe {
            SetDCBrushColor(self.dc, bgr(fill));
            SetDCPenColor(self.dc, bgr(fill));
            Ellipse(
                self.dc,
                self.px(x - r),
                self.px(y - r),
                self.px(x + r),
                self.px(y + r),
            );
        }
    }
    pub fn path(&self, points: &[(i32, i32)], color: Color, width: i32) {
        if points.len() < 2 {
            return;
        }
        let p: Vec<_> = points
            .iter()
            .map(|&(x, y)| POINT {
                x: self.px(x),
                y: self.px(y),
            })
            .collect();
        unsafe {
            if width == 0 {
                SetDCBrushColor(self.dc, bgr(color));
                SetDCPenColor(self.dc, bgr(color));
                Polygon(self.dc, p.as_ptr(), p.len() as _);
            } else {
                let pen = CreatePen(PS_SOLID, self.px(width), bgr(color));
                if !pen.is_null() {
                    let old = SelectObject(self.dc, pen);
                    Polyline(self.dc, p.as_ptr(), p.len() as _);
                    SelectObject(self.dc, old);
                    DeleteObject(pen);
                }
            }
        }
    }
    pub fn text(
        &self,
        (x, y, w, h): Box2,
        label: &str,
        size: i32,
        bold: bool,
        color: Color,
        align: u32,
    ) {
        let mut rect = RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        };
        let face = if label.is_ascii() {
            w!("Segoe UI")
        } else {
            w!("Microsoft YaHei UI")
        };
        let s = wide(label);
        unsafe {
            let f = CreateFontW(
                -self.px(size),
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                ANTIALIASED_QUALITY as _,
                0,
                face,
            );
            let prev = SelectObject(self.dc, f);
            SetTextColor(self.dc, bgr(color));
            DrawTextW(
                self.dc,
                s.as_ptr(),
                -1,
                &mut rect,
                align | DT_NOPREFIX | DT_VCENTER | DT_SINGLELINE,
            );
            if !f.is_null() {
                SelectObject(self.dc, prev);
                DeleteObject(f);
            }
        }
    }
}

pub struct Colors {
    pub bg: u32,
    pub text: u32,
    pub muted: u32,
    pub card: u32,
    pub rule: u32,
    pub tint: u32,
    pub cpu: u32,
    pub memory: u32,
    pub action: u32,
    pub on_action: u32,
    pub hc: bool,
}
impl Colors {
    pub fn get(dark: bool) -> Self {
        use windows_sys::Win32::UI::Accessibility::*;
        let mut hc = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as _,
            ..Default::default()
        };
        // SAFETY: fixed-size system output, read system palette in forced colors.
        unsafe {
            if SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&raw mut hc).cast(), 0) != 0
                && hc.dwFlags & HCF_HIGHCONTRASTON != 0
            {
                let text = bgr(GetSysColor(COLOR_WINDOWTEXT));
                let bg = bgr(GetSysColor(COLOR_WINDOW));
                return Self {
                    bg,
                    text,
                    muted: text,
                    card: bg,
                    rule: text,
                    tint: bg,
                    cpu: text,
                    memory: text,
                    action: bgr(GetSysColor(COLOR_HIGHLIGHT)),
                    on_action: bgr(GetSysColor(COLOR_HIGHLIGHTTEXT)),
                    hc: true,
                };
            }
        }
        if dark {
            Self {
                bg: 0x131e28,
                text: 0xf0f5f9,
                muted: 0xa6bac9,
                card: 0x1c2b38,
                rule: 0x3a4b58,
                tint: 0x203943,
                cpu: 0x50d4bc,
                memory: 0xa1b2ff,
                action: 0x79e3ce,
                on_action: 0x103430,
                hc: false,
            }
        } else {
            Self {
                bg: 0xf4f7f9,
                text: 0x172b3d,
                muted: 0x536976,
                card: 0xffffff,
                rule: 0xd5e0e7,
                tint: 0xdff3ed,
                cpu: 0x007c68,
                memory: 0x535db9,
                action: 0x076955,
                on_action: 0xffffff,
                hc: false,
            }
        }
    }
}

pub fn mix(a: u32, b: u32, n: u32) -> u32 {
    [0, 8, 16]
        .iter()
        .map(|&s| ((((a >> s) & 255u32) * (100 - n) + ((b >> s) & 255) * n) / 100) << s)
        .sum()
}
