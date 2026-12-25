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
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as _,
                    biWidth: bw,
                    biHeight: -bh,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let image = CreateDIBSection(dst, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let len = bw as usize * bh as usize;
            if !image.is_null() && !bits.is_null() {
                // 32-bit top-down DIB rows have no padding. Initialize reserved bytes too.
                bits.cast::<u32>().write_bytes(0, len);
            }
            let old = if mem.is_null() || image.is_null() || bits.is_null() {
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
                // Synchronize GDI before switching to CPU access. Some drivers use
                // nearest-neighbor even for HALFTONE, losing one-pixel edges.
                GdiFlush();
                if factor == 2 {
                    let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), len);
                    downsample(pixels, bw as usize);
                }
                info.bmiHeader.biWidth = width;
                info.bmiHeader.biHeight = -height;
                SetDIBitsToDevice(
                    dst,
                    r.left,
                    r.top,
                    width as _,
                    height as _,
                    0,
                    0,
                    0,
                    height as _,
                    bits,
                    &info,
                    DIB_RGB_COLORS,
                );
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
            if fill != border && w > 2 && h > 2 {
                self.panel((x, y, w, h), radius, border, border);
                self.panel(
                    (x + 1, y + 1, w - 2, h - 2),
                    (radius - 1).max(0),
                    fill,
                    fill,
                );
                return;
            }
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
        // The standalone fallback mirrors the Neko Blue tokens in desktop/src/palette.rs.
        // It never reads the main window's preferences or overrides Windows forced colors.
        if dark {
            Self {
                bg: 0x17181c,
                text: 0xe8eaf0,
                muted: 0xb5bdce,
                card: 0x23252c,
                rule: 0x3c414c,
                tint: 0x252b39,
                cpu: 0x91aeff,
                memory: 0xf2b382,
                action: 0x91aeff,
                on_action: 0x101623,
                hc: false,
            }
        } else {
            Self {
                bg: 0xf7f8fa,
                text: 0x20232b,
                muted: 0x535f74,
                card: 0xffffff,
                rule: 0xdce1ea,
                tint: 0xeff2f9,
                cpu: 0x4767c4,
                memory: 0xa25124,
                action: 0x4767c4,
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

// Write each 2×2 average ahead of the unread rows. Only used below 1.5 MP.
fn downsample(pixels: &mut [u32], stride: usize) {
    let mut out = 0;
    for row in (0..pixels.len()).step_by(stride * 2) {
        for i in (row..row + stride).step_by(2) {
            let group = [
                pixels[i],
                pixels[i + 1],
                pixels[i + stride],
                pixels[i + stride + 1],
            ];
            let mean = |mask: u32| (group.iter().map(|v| v & mask).sum::<u32>() >> 2) & mask;
            pixels[out] = mean(0xff00ff) | mean(0xff00);
            out += 1;
        }
    }
}
