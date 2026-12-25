use super::*;

fn example() -> Frame {
    let bgra = Zeroizing::new(vec![1, 2, 3, 0, 4, 5, 6, 32, 7, 8, 9, 64, 10, 11, 12, 255]);
    encode([2, 2], bgra, desktop_guard::generation(), &|| true).unwrap()
}

#[test]
fn preview_and_confirmation_share_the_exact_encoded_frame() {
    assert!(example().confirm().is_none());
    let frame = example();
    assert_eq!(frame.size(), (2, 2));
    let original = frame.png.as_ptr();
    let mut pixels = frame.preview_bgra().unwrap();
    assert_eq!(
        pixels.as_slice(),
        &[1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
    );
    pixels.fill(0);
    let approved = frame.confirm().unwrap();
    assert_eq!(approved.as_ref().as_ptr(), original);
    let mut reader = png::Decoder::new(Cursor::new(approved.as_ref()))
        .read_info()
        .unwrap();
    let mut sent = [0; 12];
    reader.next_frame(&mut sent).unwrap();
    assert_eq!(sent, [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
}

#[test]
fn invalidated_or_undecodable_frames_cannot_be_confirmed() {
    let mut frame = example();
    assert!(frame.preview_bgra().is_some());
    frame.epoch = frame.epoch.wrapping_add(1);
    assert!(frame.confirm().is_none());
    let mut broken = example();
    assert!(broken.preview_bgra().is_some());
    broken.png.truncate(20);
    assert!(broken.preview_bgra().is_none());
    assert!(broken.confirm().is_none());
    let epoch = desktop_guard::generation();
    assert_eq!(capture(&[], epoch, || false).err(), Some("已取消截图"));
    assert!(capture(&[], epoch, || true).is_err());
}

#[test]
fn scaling_preserves_both_axes_and_bounds_memory_even_on_large_displays() {
    for [w, h] in [
        [3840, 2160],
        [1080, 1920],
        [5120, 1440],
        [5120, 5120],
        [7680, 4320],
    ] {
        let [x, y] = fit([w, h]).unwrap();
        assert!(x * y <= 1_600_000 && x.max(y) <= 2048);
        assert!((w * y - h * x).abs() <= w.max(h));
        assert_eq!(fit([h, w]), Some([y, x]));
    }
    assert_eq!(fit([1366, 768]), Some([1366, 768]));
    assert_eq!(fit([1600, 1000]), Some([1600, 1000]));
    for size in [[-1, 1], [0, 1], [i32::MAX, 1]] {
        assert_eq!(fit(size), None);
    }
    for size in [[1, 1], [2, 1], [1601, 1000], [i32::MAX; 2]] {
        assert!(encode(size, Zeroizing::new(vec![0; 6]), 0, &|| true).is_none());
    }
}

#[test]
fn incompressible_rgb_fits_the_upload_limit_and_encoding_can_be_cancelled() {
    let mut bgra = Zeroizing::new(vec![0; 1600 * 1000 * 4]);
    let mut seed = 1u32;
    for value in &mut *bgra {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *value = seed as u8;
    }
    let frame = encode([1600, 1000], bgra, 0, &|| true).unwrap();
    assert!((4_000_000..=MAX_BYTES).contains(&frame.png.len()));

    let remaining = Cell::new(3u8);
    let small = Zeroizing::new(vec![0; 2 * 32 * 4]);
    assert!(
        encode([2, 32], small, 0, &|| {
            remaining.set(remaining.get() - 1);
            remaining.get() != 0
        })
        .is_none()
    );
    assert_eq!(remaining.get(), 0);
}
