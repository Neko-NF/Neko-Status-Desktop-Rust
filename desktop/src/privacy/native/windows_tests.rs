//! Only the memory DC created here can supply pixels to the test.
use super::*;
use std::io::Cursor;
use windows_sys::Win32::Foundation::RECT;

fn canvas() -> Thumbnail {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 2 * W,
            biHeight: -2 * H,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: NULL creates a memory DC with no window or desktop pixels.
    // Select our own color DIB in place of its default monochrome bitmap.
    // The stock brush is borrowed. The guard owns the DC and selected DIB.
    unsafe {
        let mut src = Thumbnail {
            dc: CreateCompatibleDC(null_mut()),
            ..Default::default()
        };
        assert!(valid(src.dc));
        let mut bits = null_mut();
        src.bitmap = CreateDIBSection(src.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(valid(src.bitmap) && !bits.is_null());
        src.original = SelectObject(src.dc, src.bitmap);
        assert!(valid(src.original));
        let brush = GetStockObject(DC_BRUSH);
        assert!(valid(brush));
        // COLORREF is 0x00BBGGRR. Distinct corners expose swapped channels,
        // inverted rows and copying a crop instead of scaling both axes.
        for (left, top, color) in [
            (0, 0, 0xff),
            (W, 0, 0xff00),
            (0, H, 0xff0000),
            (W, H, 0xffffff),
        ] {
            let bounds = RECT {
                left,
                top,
                right: left + W,
                bottom: top + H,
            };
            assert_ne!(SetDCBrushColor(src.dc, color), CLR_INVALID);
            assert_ne!(FillRect(src.dc, &bounds, brush), 0);
        }
        src
    }
}

#[test]
fn synthetic_memory_dc_scales_to_top_down_bgra_and_protected_png() {
    let source = canvas();
    let target = Thumbnail::new(source.dc).unwrap();
    assert!(!target.copy_from(source.dc, W - 1, H));
    assert!(target.copy_from(source.dc, 2 * W, 2 * H));
    let mut bgra = target.read().unwrap();
    assert_eq!(bgra.len(), 96 * 60 * 4);
    let protected = super::super::seal(&mut bgra).unwrap();
    assert!(bgra.iter().all(|b| *b == 0));

    let mut image = png::Decoder::new(Cursor::new(protected.as_ref()))
        .read_info()
        .unwrap();
    let mut pixels = [0; 480];
    let frame = image.next_frame(&mut pixels).unwrap();
    assert_eq!((frame.width, frame.height), (16, 10));
    // Sample inside each quadrant, away from device-specific edge filtering.
    let rgb = |x: usize, y: usize| pixels.as_chunks::<3>().0[y * 16 + x];
    assert_eq!(rgb(2, 2), [240, 16, 16]);
    assert_eq!(rgb(13, 2), [16, 240, 16]);
    assert_eq!(rgb(2, 7), [16, 16, 240]);
    assert_eq!(rgb(13, 7), [240, 240, 240]);
}

#[test]
fn clear_memory_dc_retains_aspect_and_color_in_final_preview() {
    let source = canvas();
    assert!(Thumbnail::new_sized(source.dc, [i32::MAX; 2]).is_none());
    let size = [144, 90];
    let target = Thumbnail::new_sized(source.dc, size).unwrap();
    assert!(target.copy_from(source.dc, 2 * W, 2 * H));
    let frame = manual::encode(
        size,
        target.read().unwrap(),
        crate::desktop_guard::generation(),
        &|| true,
    )
    .unwrap();
    assert_eq!(frame.size(), (144, 90));
    let pixels = frame.preview_bgra().unwrap();
    let bgra = |x: usize, y: usize| pixels.as_chunks::<4>().0[y * 144 + x];
    assert_eq!(bgra(20, 10), [0, 0, 255, 255]);
    assert_eq!(bgra(120, 10), [0, 255, 0, 255]);
    assert_eq!(bgra(20, 80), [255, 0, 0, 255]);
    assert_eq!(bgra(120, 80), [255, 255, 255, 255]);
    assert!(frame.confirm().is_some());
}
