use super::{Cursor, DynamicImage, Error, Source, file::MAX_FILE};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
const CHANGED: &str = "剪贴板内容已变化，请确认后再按 Ctrl+V。";
const UNSUPPORTED: &str = "请复制图片后再粘贴，或选择本机图片。";

pub(crate) struct Paste {
    serial: u32,
    at: Instant,
}

impl Paste {
    fn current(&self, serial: u32) -> bool {
        serial != 0 && self.serial == serial && self.at.elapsed() < Duration::from_secs(3)
    }

    fn decode(dib: bool, bytes: &[u8]) -> Result<Source, &'static str> {
        if bytes.len() as u64 > MAX_FILE {
            return Err(Error::TooLarge.message());
        }
        if !dib {
            return Source::decode(bytes).map_err(Error::message);
        }
        // Only the common uncompressed BITMAPINFOHEADER has a predictable
        // layout here. In particular, do not flatten possible transparency.
        let header = bytes.first_chunk::<40>().ok_or(UNSUPPORTED)?;
        if header[..4] != 40_u32.to_le_bytes()
            || header[12..14] != 1_u16.to_le_bytes()
            || !matches!(header[14..16], [24 | 32, 0])
            || header[16..20] != [0; 4]
            || header[32..36] != [0; 4]
        {
            return Err(UNSUPPORTED);
        }
        let reader = image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes))
            .map_err(|_| UNSUPPORTED)?;
        Source::check_size(&reader).map_err(Error::message)?;
        if header[14] == 32 {
            use image::ImageDecoder;
            let (width, height) = reader.dimensions();
            let pixels = bytes
                .get(40..40 + (width * height * 4) as usize)
                .ok_or(UNSUPPORTED)?;
            let reserved = pixels[3];
            if !matches!(reserved, 0 | 255)
                || pixels.as_chunks::<4>().0.iter().any(|p| p[3] != reserved)
            {
                return Err("这张图片含有透明区域，请先保存为 PNG 再选择。");
            }
        }
        let image = DynamicImage::from_decoder(reader).map_err(|_| UNSUPPORTED)?;
        Ok(Source::resize(image))
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Error, Instant, Paste};
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;

    #[test]
    fn never_follow_a_later_clipboard_or_late_delivery() {
        let mut paste = Paste {
            serial: 123,
            at: Instant::now(),
        };
        assert!(paste.current(123));
        assert!(!paste.current(0));
        assert!(!paste.current(124));
        paste.at -= Duration::from_secs(3);
        assert!(!paste.current(123));
    }

    #[test]
    fn decode_pixels_not_clipboard_text_or_paths() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(8, 7)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert_eq!(
            Paste::decode(false, &png.into_inner())
                .unwrap()
                .0
                .dimensions(),
            (8, 7)
        );
        for raw in [
            b"C:\\hidden.png".as_slice(),
            b"file:///private.png",
            b"https://example.invalid/p.png",
            b"<svg/>",
        ] {
            assert!(Paste::decode(false, raw).is_err());
            assert!(Paste::decode(true, raw).is_err());
        }
    }

    #[test]
    fn webp_uses_the_declared_container_not_clipboard_allocation_padding() {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(8, 7)
            .write_to(&mut out, ImageFormat::WebP)
            .unwrap();
        let mut data = out.into_inner();
        data.extend_from_slice(&[1, 2]);
        assert_eq!(Paste::decode(false, &data).unwrap().0.dimensions(), (8, 7));
        for invalid in [u32::MAX, 0, 4, data.len() as u32] {
            data[4..8].copy_from_slice(&invalid.to_le_bytes());
            assert!(Paste::decode(false, &data).is_err());
        }
    }

    #[test]
    fn dib_uses_the_same_raster_limits_and_rejects_ambiguous_transparency() {
        let mut raw = vec![0u8; 48];
        raw[0] = 40;
        raw[4] = 2;
        raw[8] = 1;
        raw[12] = 1;
        raw[14] = 24;
        raw[42] = 255;
        let sample = Paste::decode(true, &raw).unwrap();
        assert_eq!(sample.0.get_pixel(0, 0).0, [255, 0, 0, 255]);
        raw[14] = 32;
        assert_eq!(Paste::decode(true, &raw).unwrap().0.dimensions(), (2, 1));
        assert!(Paste::decode(true, &raw[..47]).is_err());
        raw[47] = 255;
        assert!(Paste::decode(true, &raw).is_err());
        raw[4..8].copy_from_slice(&8193_u32.to_le_bytes());
        assert_eq!(Paste::decode(true, &raw).err(), Some(Error::Size.message()));
    }
}
