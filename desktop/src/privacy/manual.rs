//! A single clear frame has no conversion to a scheduled report's Protected.
//! Decoding is necessary for confirmation. The view must also require actual
//! presentation, a new click, the original grant, destination and deadline.
use crate::desktop_guard;
use std::{cell::Cell, io::Cursor};
use zeroize::Zeroizing;

pub(crate) mod trigger;

pub(crate) struct Frame {
    png: Zeroizing<Vec<u8>>,
    size: (u32, u32),
    epoch: u64,
    previewed: Cell<bool>,
}

pub(crate) struct ApprovedPng(Zeroizing<Vec<u8>>);

impl AsRef<[u8]> for ApprovedPng {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(any(windows, test))]
pub(crate) fn capture(
    rules: &[String],
    epoch: u64,
    current: impl Fn() -> bool,
) -> Result<Frame, &'static str> {
    let live = || current() && epoch == desktop_guard::generation();
    if !live() {
        return Err("已取消截图");
    }
    #[cfg(all(windows, not(test)))]
    if std::env::var_os("NEKO_NEXT_HOME").is_none()
        && !std::env::args_os().any(|arg| arg == "--demo" || arg == "--pair-lab")
        && desktop_guard::monitor_ready()
    {
        return super::native::manual(rules, epoch, || live() && !desktop_guard::closing());
    }
    let _ = rules;
    Err("当前无法截图")
}

impl Frame {
    pub(crate) fn size(&self) -> (u32, u32) {
        self.size
    }

    pub(crate) fn preview_bgra(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.previewed.set(false);
        if self.epoch != desktop_guard::generation() {
            return None;
        }
        let mut reader = png::Decoder::new(Cursor::new(&self.png[..]))
            .read_info()
            .ok()?;
        let (w, h) = self.size;
        let count = (w * h) as usize;
        if reader.info().size() != self.size
            || reader.output_color_type() != (png::ColorType::Rgb, png::BitDepth::Eight)
            || reader.output_buffer_size()? != count * 3
        {
            return None;
        }
        // Expand top-down RGB in place, backwards to avoid overwriting a
        // not-yet-converted pixel. No second full-sized preview allocation.
        let mut pixels = Zeroizing::new(vec![0; count * 4]);
        let info = reader.next_frame(&mut pixels[..count * 3]).ok()?;
        reader.finish().ok()?;
        if info.buffer_size() != count * 3 {
            return None;
        }
        for i in (0..count).rev() {
            let [r, g, b] = pixels[i * 3..].first_chunk::<3>().copied()?;
            pixels[i * 4..][..4].copy_from_slice(&[b, g, r, 255]);
        }
        if self.epoch != desktop_guard::generation() {
            return None;
        }
        self.previewed.set(true);
        Some(pixels)
    }

    pub(crate) fn confirm(self) -> Option<ApprovedPng> {
        (self.previewed.get() && self.epoch == desktop_guard::generation())
            .then_some(ApprovedPng(self.png))
    }
}

#[cfg(any(windows, test))]
const MAX_BYTES: usize = 5 * 1024 * 1024;

#[cfg(any(windows, test))]
pub(super) fn fit([w, h]: [i32; 2]) -> Option<[i32; 2]> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let scale = (1_600_000.0 / (w * h))
        .sqrt()
        .min(2048.0 / w.max(h))
        .min(1.0);
    let size = [(w * scale) as i32, (h * scale) as i32];
    (size[0] > 0 && size[1] > 0).then_some(size)
}

#[cfg(any(windows, test))]
pub(super) fn encode(
    size: [i32; 2],
    bgra: Zeroizing<Vec<u8>>,
    epoch: u64,
    current: &dyn Fn() -> bool,
) -> Option<Frame> {
    use std::io::Write;
    if !current() || fit(size)? != size {
        return None;
    }
    let [w, h] = size.map(|n| n as usize);
    if bgra.len() != w * h * 4 {
        return None;
    }

    // A fixed-capacity destination cannot grow beyond the endpoint's limit
    // or leave sensitive bytes behind during a Vec reallocation.
    let mut png = Zeroizing::new(vec![0; MAX_BYTES]);
    let mut destination = &mut png[..];
    let mut encoder = png::Encoder::new(&mut destination, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_deflate_compression(png::DeflateCompression::Level(1));
    encoder.set_filter(png::Filter::Sub);
    let mut writer = encoder.write_header().ok()?;
    let mut stream = writer.stream_writer().ok()?;
    let mut row = Zeroizing::new(vec![0u8; w * 3]);
    for (y, pixels) in bgra.chunks_exact(w * 4).enumerate() {
        if y % 16 == 0 && !current() {
            return None;
        }
        for (rgb, &[b, g, r, _]) in row
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(pixels.as_chunks::<4>().0)
        {
            *rgb = [r, g, b];
        }
        stream.write_all(&row).ok()?;
    }
    stream.finish().ok()?;
    writer.finish().ok()?;
    let used = MAX_BYTES - destination.len();
    png.truncate(used);

    current().then_some(Frame {
        png,
        size: (w as u32, h as u32),
        epoch,
        previewed: Cell::new(false),
    })
}

#[cfg(test)]
pub(crate) fn fixture() -> Frame {
    let mut bgra = Zeroizing::new(Vec::new());
    for y in 0..180u32 {
        for x in 0..320u32 {
            bgra.extend_from_slice(&[x as u8, y as u8, ((x ^ y) * 3) as u8, 255]);
        }
    }
    encode([320, 180], bgra, desktop_guard::generation(), &|| true).unwrap()
}

#[cfg(test)]
mod tests;
