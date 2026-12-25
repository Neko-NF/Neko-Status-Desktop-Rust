use super::*;
use image::{ImageEncoder, Rgba};
use std::fs;

fn raster(format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let sample = image::RgbImage::from_fn(4, 2, |x, _| {
        if x < 2 {
            image::Rgb([255, 0, 0])
        } else {
            image::Rgb([0, 0, 255])
        }
    });
    DynamicImage::ImageRgb8(sample)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn old_picker_formats_are_decoded_by_content() {
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Gif,
        ImageFormat::Bmp,
    ] {
        let data = raster(format);
        let source = Source::decode(&data).unwrap();
        assert_eq!(source.0.dimensions(), (4, 2));
        assert!(Source::decode(&data[..10]).is_err());
    }
    for unsupported in [
        &b""[..],
        b"<svg/>",
        b"https://example.invalid/profile.png",
        b"II*\0",
    ] {
        assert_eq!(Source::decode(unsupported).err(), Some(Error::Format))
    }
}

#[test]
fn first_frame_only_for_animated_gif() {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for color in [[0, 255, 0, 255], [255, 0, 0, 255]] {
            encoder
                .encode_frame(image::Frame::new(RgbaImage::from_pixel(2, 2, Rgba(color))))
                .unwrap()
        }
    }
    let source = Source::decode(&bytes).unwrap();
    assert_eq!(source.0.get_pixel(1, 1).0, [0, 255, 0, 255]);
}

#[test]
fn exif_orientation_is_applied_but_metadata_never_enters_the_output() {
    let rgb = image::load_from_memory(&raster(ImageFormat::Png))
        .unwrap()
        .into_rgb8();
    // Little-endian TIFF, one IFD entry: orientation 6 (90 degrees clockwise).
    let oriented = |encoder: &mut dyn ImageEncoder| {
        encoder
            .set_exif_metadata(
                b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
            )
            .unwrap();
    };
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
    oriented(&mut encoder);
    encoder
        .write_image(&rgb, 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(Source::decode(&bytes).unwrap().0.dimensions(), (2, 4));
    bytes.clear();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
    oriented(&mut encoder);
    encoder
        .write_image(&rgb, 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(Source::decode(&bytes).unwrap().0.dimensions(), (2, 4));
    bytes.clear();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    oriented(&mut encoder);
    encoder
        .write_image(&rgb, 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    let source = Source::decode(&bytes).unwrap();
    assert_eq!(source.0.dimensions(), (2, 4));
    assert_eq!(source.0.get_pixel(1, 0).0, [255, 0, 0, 255]);
    assert_eq!(source.0.get_pixel(1, 3).0, [0, 0, 255, 255]);

    let view = source
        .preview(Crop {
            y: -1000,
            ..Default::default()
        })
        .unwrap();
    let bgra = view.pixels_bgra();
    let approved = view.confirm().unwrap();
    let bytes = STANDARD
        .decode(approved.as_data_url().strip_prefix(PREFIX).unwrap())
        .unwrap();
    let mut chunks = &bytes[8..];
    while !chunks.is_empty() {
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        assert!(matches!(&chunks[4..8], b"IHDR" | b"IDAT" | b"IEND"));
        chunks = &chunks[len + 12..];
    }
    let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
    assert_eq!(decoded.dimensions(), (SIDE, SIDE));
    assert_eq!(decoded.get_pixel(0, 0).0, [0; 4]);
    assert_eq!(decoded.get_pixel(128, 128).0, [255, 0, 0, 255]);
    assert_eq!(bgra.len(), decoded.len());
    for (expected, actual) in decoded.pixels().zip(bgra.as_chunks::<4>().0) {
        let [r, g, b, a] = expected.0;
        assert_eq!(*actual, [b, g, r, a]);
    }
}

#[test]
fn unseen_or_replaced_crops_cannot_be_confirmed() {
    let source = Source::decode(&raster(ImageFormat::Png)).unwrap();
    let old = source.preview(Crop::default()).unwrap();
    let _ = old.pixels_bgra();
    drop(old);
    let replacement = source
        .preview(Crop {
            zoom: 320,
            ..Default::default()
        })
        .unwrap();
    assert!(replacement.confirm().is_none());
}

#[test]
fn hidden_rgb_and_pixels_outside_the_selected_square_do_not_survive() {
    let picture = |secret| {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::from_fn(4, 2, |x, _| {
            Rgba(match x {
                0 => [0, 255, 0, 255],
                1 => [secret, 0, secret, 0],
                _ => [secret, 0, 255, 255],
            })
        })
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
        Source::decode(bytes.get_ref())
            .unwrap()
            .preview(Crop {
                x: -1000,
                ..Default::default()
            })
            .unwrap()
    };
    let view = picture(31);
    assert_eq!(view.png, picture(202).png);
    assert!(
        view.pixels_bgra()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[b, g, r, a]| { b == 0 && r == 0 && if a == 0 { g == 0 } else { g == 255 } })
    );
}

#[test]
fn orientation_zoom_and_panning_are_bounded() {
    let source = Source::decode(&raster(ImageFormat::Png)).unwrap();
    let view = source
        .preview(Crop {
            turns: 1,
            y: 1000,
            ..Default::default()
        })
        .unwrap();
    let image = image::load_from_memory(&view.png).unwrap().into_rgba8();
    assert_eq!(image.get_pixel(128, 128).0, [0, 0, 255, 255]);
    assert_eq!(
        Crop {
            zoom: 320,
            ..Default::default()
        }
        .square(1280, 640),
        (540, 220, 200)
    );
    for (w, h) in [(1, 1), (8192, 1), (1, 8192), (803, 501), (900, 802)] {
        for turns in 0..4 {
            for zoom in [0, 100, 320, u16::MAX] {
                let (x, y, len) = Crop {
                    x: i16::MIN,
                    y: i16::MAX,
                    zoom,
                    turns,
                }
                .square(w, h);
                assert!(len > 0 && x + len <= w && y + len <= h)
            }
        }
    }
}

#[test]
fn excessive_width_area_and_color_buffer_are_rejected_before_decoding_pixels() {
    for (w, h, depth) in [
        (8193, 1, png::BitDepth::Eight),
        (4097, 4096, png::BitDepth::Eight),
        (3072, 3072, png::BitDepth::Sixteen),
    ] {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().unwrap();
        writer.write_chunk(png::chunk::IDAT, &[0]).unwrap();
        writer.finish().unwrap();
        assert_eq!(Source::decode(&bytes).err(), Some(Error::Size));
    }
}

#[test]
fn removed_redirected_or_oversize_file_does_not_expose_its_path() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("neko-avatar-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("合成样本.png");
    fs::write(&path, raster(ImageFormat::Png)).unwrap();
    assert_eq!(Source::open(&dir).err(), Some(Error::File));
    let loaded = Source::open(&path).unwrap();
    #[cfg(unix)]
    {
        let link = dir.join("link.png");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(Source::open(&link).err(), Some(Error::File));
        fs::remove_file(link).unwrap();
    }
    fs::File::create(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(Source::open(&path).err(), Some(Error::TooLarge));
    fs::remove_file(&path).unwrap();
    let missing = Source::open(&path).err().unwrap();
    assert_eq!(missing, Error::File);
    assert!(!missing.message().contains("合成样本"));
    fs::remove_dir(dir).unwrap();
    assert!(loaded.preview(Crop::default()).is_ok());
}

#[test]
fn complex_pixels_fit_the_bounded_avatar_reply() {
    let mut color = 37u32;
    let image = RgbaImage::from_fn(SIDE, SIDE, |_, _| {
        color = color.wrapping_mul(1664525).wrapping_add(1013904223);
        Rgba(color.to_le_bytes())
    });
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    let view = Source::decode(bytes.get_ref())
        .unwrap()
        .preview(Crop::default())
        .unwrap();
    let _ = view.pixels_bgra();
    let approved = view.confirm().unwrap();
    assert!(approved.as_data_url().len() <= PREFIX.len() + MAX_PNG * 4 / 3);
}

#[test]
fn moving_avatar_tracks_rotated_crop_and_clamps_to_the_photo() {
    let source = Source::decode(&raster(ImageFormat::Png)).unwrap();
    let crop = source.pan(Crop::default(), [-128., 500.], 256.);
    assert_eq!((crop.x, crop.y), (1000, 0));
    let sideways = Crop {
        turns: 1,
        ..Default::default()
    };
    let crop = source.pan(sideways, [-256., 128.], 256.);
    assert_eq!((crop.x, crop.y), (0, -1000));
    let crop = source.pan(crop, [10., -5000.], 256.);
    assert_eq!((crop.x, crop.y), (0, 1000));
}
