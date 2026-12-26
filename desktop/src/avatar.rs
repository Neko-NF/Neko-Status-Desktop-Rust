//! The selected file is decoded once. Only a fresh circular PNG can become
//! an upload, and only after the view has obtained its exact preview.
use base64::{Engine, engine::general_purpose::STANDARD};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use std::{cell::Cell, io::Cursor, path::Path};
use zeroize::{Zeroize, Zeroizing};

#[cfg(any(windows, test))]
mod clipboard;
#[cfg(windows)]
pub(crate) use clipboard::Paste;
mod current;
const MAX_FILE: usize = 16 * 1024 * 1024;
pub(crate) use crate::local_file::selectable;
pub use current::{Current, Stamp};
#[cfg(test)]
mod tests;

pub const SIDE: u32 = 256;
const PREFIX: &str = "data:image/png;base64,";
const MAX_PNG: usize = 288 * 1024;
const MAX_PIXELS: u64 = 4096 * 4096;
const MAX_RASTER: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    File,
    TooLarge,
    Format,
    Size,
    Decode,
    Encode,
}
impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::File => "无法读取图片。请先保存到本机，再重新选择。",
            Self::TooLarge => "图片太大，请选择不超过 16 MB 的文件。",
            Self::Format => "请选择 PNG、JPG、WebP、GIF 或 BMP 图片。",
            Self::Size => "图片尺寸过大。可先把最长边缩小到 2048 像素以内。",
            Self::Decode => "无法打开这张图片。请检查文件是否完整，或另选一张。",
            Self::Encode => "无法生成头像，请重新选择图片。",
        }
    }
}

impl From<image::ImageError> for Error {
    fn from(error: image::ImageError) -> Self {
        match error {
            image::ImageError::Limits(_) => Self::Size,
            image::ImageError::Unsupported(_) => Self::Format,
            _ => Self::Decode,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    /// 100 to 320 percent of the largest square that fits.
    pub zoom: u16,
    /// Center on the oriented image. -1000 and 1000 reach the two edges.
    pub x: i16,
    pub y: i16,
    pub turns: u8,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            zoom: 100,
            x: 0,
            y: 0,
            turns: 0,
        }
    }
}

impl Crop {
    fn square(self, w: u32, h: u32) -> (u32, u32, u32) {
        let side = (w.min(h) * 100 / u32::from(self.zoom.clamp(100, 320))).max(1);
        let (x, y) = (i32::from(self.x), i32::from(self.y));
        // Work in the source coordinates. Rotate only the final 256 px square.
        let (x, y) = match self.turns % 4 {
            1 => (y, -x),
            2 => (-x, -y),
            3 => (-y, x),
            _ => (x, y),
        };
        let start = |len: u32, center: i32| {
            let weight = (center.clamp(-1000, 1000) + 1000) as u32;
            ((len - side) * weight + 1000) / 2000
        };
        (start(w, x), start(h, y), side)
    }
}

// WebP's metadata memory limit is independent of ImageReader::limits.
// Read its EXIF directly from the existing file buffer, with no length-based allocation.
fn webp_orientation(bytes: &[u8]) -> Result<Orientation, Error> {
    let mut chunks = bytes.get(12..).ok_or(Error::Decode)?;
    let mut orientation = Orientation::NoTransforms;
    while !chunks.is_empty() {
        let (header, rest) = chunks.split_at_checked(8).ok_or(Error::Decode)?;
        let len = u32::from_le_bytes(header[4..].try_into().map_err(|_| Error::Decode)?) as usize;
        let (data, tail) = rest.split_at_checked(len).ok_or(Error::Decode)?;
        chunks = tail.get(len % 2..).ok_or(Error::Decode)?;
        if &header[..4] == b"EXIF" {
            orientation = Orientation::from_exif_chunk(data).unwrap_or(Orientation::NoTransforms);
        }
    }
    Ok(orientation)
}

pub struct Source(RgbaImage);
impl Drop for Source {
    fn drop(&mut self) {
        self.0.as_mut().zeroize();
    }
}

impl Source {
    #[cfg(test)]
    pub(crate) fn sample() -> Self {
        let mut n = 7127_u32;
        Self(RgbaImage::from_fn(SIDE, SIDE, |_, _| {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            let [_, r, g, b] = n.to_le_bytes();
            image::Rgba([r, g, b, 255])
        }))
    }

    pub fn open(path: &Path) -> Result<Self, Error> {
        let bytes = crate::local_file::read(path, MAX_FILE).map_err(|error| match error {
            crate::local_file::Error::File => Error::File,
            crate::local_file::Error::TooLarge => Error::TooLarge,
        })?;
        Self::decode(&bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        use ImageFormat::{Bmp, Gif, Jpeg, Png, WebP};
        let format = image::guess_format(bytes).map_err(|_| Error::Format)?;
        if !matches!(format, Png | Jpeg | Gif | Bmp | WebP) {
            return Err(Error::Format);
        }
        // GlobalSize may include padding beyond the RIFF container. Keep
        // the WebP decoder and the metadata reader on the same exact slice.
        let bytes = if format == WebP {
            let size = bytes.get(4..8).ok_or(Error::Decode)?;
            let len = u32::from_le_bytes(size.try_into().map_err(|_| Error::Decode)?) as usize;
            let end = len.checked_add(8).ok_or(Error::Decode)?;
            bytes
                .get(..end)
                .filter(|b| b.len() > 12)
                .ok_or(Error::Decode)?
        } else {
            bytes
        };
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(MAX_RASTER);
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        Self::check_size(&decoder)?;
        let orientation = if format == WebP {
            webp_orientation(bytes)?
        } else {
            decoder.orientation()?
        };
        let mut decoded = DynamicImage::from_decoder(decoder)?;
        decoded.apply_orientation(orientation);
        Ok(Self::resize(decoded))
    }

    fn check_size(decoder: &impl ImageDecoder) -> Result<(), Error> {
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 {
            return Err(Error::Decode);
        }
        if w > 8192
            || h > 8192
            || u64::from(w) * u64::from(h) > MAX_PIXELS
            || decoder.total_bytes() > MAX_RASTER
        {
            return Err(Error::Size);
        }
        Ok(())
    }

    fn resize(decoded: DynamicImage) -> Self {
        let mut source = Self(decoded.into_rgba8());
        // Resize premultiplied colors. Transparent pixels may contain unrelated RGB.
        for [r, g, b, a] in source.0.as_mut().as_chunks_mut::<4>().0 {
            if *a != 255 {
                for c in [r, g, b] {
                    *c = ((u16::from(*c) * u16::from(*a) + 127) / 255) as u8;
                }
            }
        }
        let (w, h) = source.0.dimensions();
        let short = w.min(h);
        if short > 1024 {
            source = Self(imageops::thumbnail(
                &source.0,
                w * 1024 / short,
                h * 1024 / short,
            ));
        }
        source
    }

    pub fn pan(&self, mut crop: Crop, by: [f32; 2], canvas: f32) -> Crop {
        if canvas <= 0. || !canvas.is_finite() {
            return crop;
        }
        let (mut w, mut h) = self.0.dimensions();
        let (_, _, size) = crop.square(w, h);
        if !crop.turns.is_multiple_of(2) {
            std::mem::swap(&mut w, &mut h);
        }
        let offset = |axis: i16, delta: f32, len: u32| {
            if len <= size || !delta.is_finite() {
                return 0;
            }
            let amount = delta * size as f32 * 2000. / (canvas * (len - size) as f32);
            (f32::from(axis) - amount).round().clamp(-1000., 1000.) as i16
        };
        crop.x = offset(crop.x, by[0], w);
        crop.y = offset(crop.y, by[1], h);
        crop
    }

    pub fn preview(&self, crop: Crop) -> Result<Preview, Error> {
        let (left, top, size) = crop.square(self.0.width(), self.0.height());
        let view = imageops::crop_imm(&self.0, left, top, size, size);
        let mut square = Self(imageops::resize(
            &*view,
            SIDE,
            SIDE,
            imageops::FilterType::Triangle,
        ));
        for (x, y, pixel) in square.0.enumerate_pixels_mut() {
            let [r, g, b, alpha] = pixel.0;
            let dx = x as f32 + 0.5 - SIDE as f32 / 2.;
            let dy = y as f32 + 0.5 - SIDE as f32 / 2.;
            let coverage = (SIDE as f32 / 2. + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.);
            let opacity = (f32::from(alpha) * coverage).round() as u8;
            if opacity == 0 {
                pixel.0 = [0; 4];
                continue;
            }
            let a = u32::from(alpha);
            let straight = |c: u8| ((u32::from(c) * 255 + a / 2) / a).min(255) as u8;
            pixel.0 = [straight(r), straight(g), straight(b), opacity];
        }
        let oriented = match crop.turns % 4 {
            1 => Self(imageops::rotate90(&square.0)),
            2 => Self(imageops::rotate180(&square.0)),
            3 => Self(imageops::rotate270(&square.0)),
            _ => square,
        };
        Preview::encode(oriented.0.as_raw())
    }
}

pub struct Preview {
    png: Zeroizing<Vec<u8>>,
    bgra: Zeroizing<Vec<u8>>,
    requested: Cell<bool>,
}

impl Preview {
    fn encode(rgba: &[u8]) -> Result<Self, Error> {
        let mut png = Zeroizing::new(vec![0; MAX_PNG]);
        let mut destination = &mut png[..];
        let mut encoder = png::Encoder::new(&mut destination, SIDE, SIDE);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|_| Error::Encode)?;
        writer.write_image_data(rgba).map_err(|_| Error::Encode)?;
        writer.finish().map_err(|_| Error::Encode)?;
        let written = MAX_PNG - destination.len();
        png.truncate(written);

        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png)
            .map_err(|_| Error::Encode)?;
        let mut bgra = Zeroizing::new(decoded.into_rgba8().into_raw());
        if bgra.as_slice() != rgba {
            return Err(Error::Encode);
        }
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2)
        }
        Ok(Self {
            png,
            bgra,
            requested: Cell::new(false),
        })
    }

    pub fn pixels_bgra(&self) -> Zeroizing<Vec<u8>> {
        self.requested.set(true);
        self.bgra.clone()
    }

    /// The view also requires a successful visible paint and a separate save action.
    pub fn confirm(self) -> Option<Approved> {
        if !self.requested.get() {
            return None;
        }
        let size = PREFIX.len() + base64::encoded_len(self.png.len(), true)?;
        let mut url = Zeroizing::new(String::with_capacity(size));
        url.push_str(PREFIX);
        STANDARD.encode_string(&*self.png, &mut url);
        Some(Approved(url))
    }
}

pub struct Approved(Zeroizing<String>);
impl Approved {
    pub fn as_data_url(&self) -> &str {
        self.0.as_str()
    }
}
