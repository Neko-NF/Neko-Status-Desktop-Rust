//! The transform accepts only a small, tightly packed BGRA thumbnail. Production
//! capture must downsample directly into that buffer. No paths or desktop APIs.
use std::{io::Cursor, sync::OnceLock};
use zeroize::{Zeroize, Zeroizing};

const WIDTH: usize = 16;
const HEIGHT: usize = 10;
type Cells = [[u32; WIDTH]; HEIGHT];

// Private construction keeps an arbitrary PNG out of the protected image path.
pub(crate) struct Protected(Zeroizing<Vec<u8>>);
impl AsRef<[u8]> for Protected {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

pub(super) fn protect(width: usize, height: usize, bgra: &mut [u8]) -> Option<Protected> {
    let rgb = quantize(width, height, bgra);
    bgra.zeroize();
    let rgb = rgb?;
    let mut bytes = Zeroizing::new(Vec::new());
    let mut encoder = png::Encoder::new(&mut *bytes, WIDTH as u32, HEIGHT as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb[..]).ok()?;
    writer.finish().ok()?;
    Some(Protected(bytes))
}

fn quantize(
    width: usize,
    height: usize,
    bgra: &[u8],
) -> Option<Zeroizing<[u8; WIDTH * HEIGHT * 3]>> {
    if !(WIDTH..=512).contains(&width)
        || !(HEIGHT..=512).contains(&height)
        || bgra.len() != width * height * 4
    {
        return None;
    }
    let mut rgb = Zeroizing::new([0; WIDTH * HEIGHT * 3]);
    for (i, cell) in rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (col, row) = (i % WIDTH, i / WIDTH);
        let xs = (col * width / WIDTH)..((col + 1) * width / WIDTH);
        let ys = (row * height / HEIGHT)..((row + 1) * height / HEIGHT);
        let count = xs.len() * ys.len();
        let mut sum = [0usize; 3];
        for y in ys {
            for x in xs.clone() {
                let offset = (y * width + x) * 4;
                if bgra[offset + 3] < 128 {
                    return None;
                }
                for channel in 0..3 {
                    sum[channel] += usize::from(bgra[offset + 2 - channel]);
                }
            }
        }
        *cell = sum.map(|s| (s / count / 32 * 32 + 16) as u8);
    }
    Some(rgb)
}

/// Render only the encoded, quantized result. Cache these fixed examples only,
/// never any live pixels or their derivatives.
pub(super) fn synthetic(scene: usize) -> Option<Cells> {
    static EXAMPLES: [OnceLock<Option<Cells>>; 3] = [const { OnceLock::new() }; 3];
    *EXAMPLES.get(scene)?.get_or_init(|| {
        let mut bgra = sample_desktop(scene);
        let Protected(bytes) = protect(96, 60, &mut bgra)?;
        let mut decoder = png::Decoder::new(Cursor::new(&bytes[..]))
            .read_info()
            .ok()?;
        let mut rgb = [0; WIDTH * HEIGHT * 3];
        decoder.next_frame(&mut rgb).ok()?;
        Some(std::array::from_fn(|row| {
            std::array::from_fn(|col| {
                let i = (row * WIDTH + col) * 3;
                u32::from_be_bytes([0, rgb[i], rgb[i + 1], rgb[i + 2]])
            })
        }))
    })
}

pub(super) fn sample_desktop(scene: usize) -> Vec<u8> {
    // Three overlapping, fictional windows. The selected window moves on top.
    let mut pixels = [204, 153, 127, 255].repeat(96 * 60);
    let mut fill = |x: usize, y: usize, w: usize, h: usize, [r, g, b]: [u8; 3]| {
        for row in y..y + h {
            for col in x..x + w {
                let i = (row * 96 + col) * 4;
                pixels[i..i + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
    };
    let windows = [
        (11, 16, 59, 35, [238, 240, 254]),
        (53, 8, 37, 36, [251, 204, 134]),
        (5, 4, 54, 34, [182, 192, 250]),
    ];
    for n in [2, 1, 0].into_iter().filter(|&i| i != scene).chain([scene]) {
        let (x, y, w, h, paper) = windows[n];
        fill(x, y, w, h, paper);
        fill(x, y, w, 6, [58, 71, 118]);
        fill(x + 4, y + 10, w - 9, 3, [127, 134, 166]);
        fill(x + 4, y + 17, w - 17, 3, [127, 134, 166]);
    }
    fill(0, 55, 96, 5, [40, 48, 73]);
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_example_has_only_opaque_quantized_rgb_and_no_metadata() {
        let mut input = [255, 96, 0, 128].repeat(96 * 60);
        let Protected(bytes) = protect(96, 60, &mut input).unwrap();
        assert!(input.iter().all(|&x| x == 0));
        let mut chunks = &bytes[8..];
        for name in [b"IHDR", b"IDAT", b"IEND"] {
            let size = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
            assert_eq!(&chunks[4..8], name);
            chunks = &chunks[size + 12..];
        }
        assert!(chunks.is_empty());
        let mut reader = png::Decoder::new(Cursor::new(&bytes[..]))
            .read_info()
            .unwrap();
        let mut rgb = [0; 480];
        let meta = reader.next_frame(&mut rgb).unwrap();
        assert_eq!((meta.width, meta.height), (16, 10));
        assert_eq!(meta.color_type, png::ColorType::Rgb);
        assert_eq!(meta.bit_depth, png::BitDepth::Eight);
        assert_eq!(rgb.as_chunks::<3>().0, &[[16, 112, 240]; 160]);
    }

    #[test]
    fn last_pixel_counts_and_failures_still_wipe_the_thumbnail() {
        let mut input = [0, 0, 0, 255].repeat(17 * 11);
        let last = input.len() - 1;
        input[last - 1] = 255;
        // Last cell gets 2 × 2 pixels, mean red 63.75 must round down.
        let result = quantize(17, 11, &input).unwrap();
        assert_eq!(&result[477..], &[48, 16, 16]);
        input[last] = 127;
        assert!(protect(17, 11, &mut input).is_none());
        assert!(input.iter().all(|&x| x == 0));
        for (w, h) in [(15, 10), (16, 9), (16, 10), (usize::MAX, 512)] {
            input.fill(255);
            assert!(protect(w, h, &mut input).is_none());
            assert!(input.iter().all(|&x| x == 0));
        }
    }
}
