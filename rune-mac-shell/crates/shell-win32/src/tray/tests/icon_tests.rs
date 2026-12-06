use super::*;

#[test]
fn wic_png_encode_and_decode_icon_snapshot_roundtrip() {
    // 2x2 RGBA test icon: opaque coral, 50% translucent sky-blue, opaque green, transparent
    let straight_rgba: [u8; 16] = [
        240, 80, 40, 255, //
        40, 140, 255, 128, //
        50, 215, 75, 255, //
        0, 0, 0, 0,
    ];

    let png_bytes =
        encode_rgba_png_wic(2, 2, &straight_rgba).expect("WIC PNG encode should succeed");
    assert!(png_bytes.starts_with(PNG_MAGIC));

    let decoded =
        decode_png_bytes_wic(&png_bytes).expect("WIC PNG IconSnapshot decode should succeed");
    assert_eq!(decoded.width, 2);
    assert_eq!(decoded.height, 2);
    assert_eq!(decoded.pixels.len(), 16);

    // Pixel 0: opaque (240, 80, 40, 255)
    assert_eq!(&decoded.pixels[0..4], &[240, 80, 40, 255]);
    // Pixel 1: premultiplied ~50% alpha -> r~20, g~70, b~128, a=128
    assert!((decoded.pixels[4] as i16 - 20).abs() <= 1);
    assert!((decoded.pixels[5] as i16 - 70).abs() <= 1);
    assert!((decoded.pixels[6] as i16 - 128).abs() <= 1);
    assert_eq!(decoded.pixels[7], 128);
    // Pixel 2: opaque green
    assert_eq!(&decoded.pixels[8..12], &[50, 215, 75, 255]);
    // Pixel 3: transparent
    assert_eq!(&decoded.pixels[12..16], &[0, 0, 0, 0]);

    // Unpremultiplying for Rune's `Pixels::set` recovers straight RGBA without dark fringes
    let roundtrip_straight = decoded.to_straight_rgba();
    assert_eq!(&roundtrip_straight[0..4], &[240, 80, 40, 255]);
    assert!((roundtrip_straight[4] as i16 - 40).abs() <= 2);
    assert!((roundtrip_straight[5] as i16 - 140).abs() <= 2);
    assert!((roundtrip_straight[6] as i16 - 255).abs() <= 2);
    assert_eq!(roundtrip_straight[7], 128);
    assert_eq!(&roundtrip_straight[12..16], &[0, 0, 0, 0]);

    // Non-PNG bytes cleanly error
    assert!(decode_png_bytes_wic(b"not-a-png").is_err());
}

#[test]
fn tray_icon_dpi_sizing_and_downscale_helper() {
    assert_eq!(tray_icon_target_px_for_dpi(1.0), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.25), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.5), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.75), 48);
    assert_eq!(tray_icon_target_px_for_dpi(2.0), 48);

    let big = IconRgba {
        width: 64,
        height: 64,
        pixels: vec![200u8; 64 * 64 * 4],
    };
    let small = downscale_icon_rgba(big, 32);
    assert_eq!(small.width, 32);
    assert_eq!(small.height, 32);
    assert_eq!(small.pixels.len(), 32 * 32 * 4);
    assert_eq!(&small.pixels[0..4], &[200, 200, 200, 200]);
}

#[test]
fn tray_icon_tiered_dpi_size_and_downscale_bounds() {
    assert_eq!(tray_icon_target_px_for_dpi(1.0), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.25), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.5), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.75), 48);
    assert_eq!(tray_icon_target_px_for_dpi(2.0), 48);

    let large = IconRgba {
        width: 128,
        height: 128,
        pixels: vec![0x80; 128 * 128 * 4],
    };
    let scaled = downscale_icon_rgba(large, 48);
    assert_eq!((scaled.width, scaled.height), (48, 48));
    assert_eq!(scaled.pixels.len(), 48 * 48 * 4);

    let already_small = IconRgba {
        width: 32,
        height: 32,
        pixels: vec![0x40; 32 * 32 * 4],
    };
    let untouched = downscale_icon_rgba(already_small.clone(), 48);
    assert_eq!(untouched, already_small);

    let zero_limit = downscale_icon_rgba(already_small.clone(), 0);
    assert_eq!(zero_limit, already_small);
}
